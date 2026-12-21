#![forbid(unsafe_code)]

mod playback;

use std::io::{self, BufRead, BufWriter, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use playback::{Playback, Result};
use serde_json::{Value, json};

const USAGE: &str = "Usage: rustoco-simulator [--database PATH] [--case ID]";
const TICK: Duration = Duration::from_millis(25);

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error)
            if error
                .downcast_ref::<io::Error>()
                .is_some_and(|error| error.kind() == io::ErrorKind::BrokenPipe) =>
        {
            ExitCode::SUCCESS
        }
        Err(error) => {
            let _ = publish(
                &mut io::stdout().lock(),
                &json!({"error": error.to_string()}),
            );
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let mut database = PathBuf::from(".data/demo-v2.sqlite");
    let mut case = "commands".to_owned();
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--help" | "-h") => {
                println!("{USAGE}");
                return Ok(());
            }
            Some("--database") => database = args.next().ok_or("Missing database path")?.into(),
            Some("--case") => {
                case = args
                    .next()
                    .ok_or("Missing pattern ID")?
                    .into_string()
                    .map_err(|_| "Pattern ID must be valid UTF-8")?;
            }
            _ => return Err(format!("Unknown option. {USAGE}").into()),
        }
    }

    let mut playback = Playback::open(&database, &case)?;
    let mut out = BufWriter::new(io::stdout().lock());
    publish(&mut out, &playback.snapshot(None))?;

    // The playback loop owns the database and all mutable state. A blocking
    // reader lets it wake for input or a clock tick without a platform-specific poll.
    let (send, input) = mpsc::sync_channel(16);
    thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            let stop = line.is_err();
            if send.send(line).is_err() || stop {
                break;
            }
        }
    });

    loop {
        let timeout = if playback.preparing() {
            Duration::ZERO
        } else {
            TICK
        };
        let line = match input.recv_timeout(timeout) {
            Ok(line) => Some(line?),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        };
        let mut changed = playback.advance()?;
        if let Some(line) = line {
            match serde_json::from_str::<Value>(&line) {
                Ok(message) if message.get("details").is_some() => {
                    let reply = playback.detail(&message);
                    publish(&mut out, &reply)?;
                }
                Ok(message) if message.is_object() => {
                    let command_id = message.get("command_id");
                    match playback.command(&message) {
                        Ok(updated) => changed |= updated,
                        Err(error) => {
                            publish(&mut out, &json!({"error": error.to_string()}))?;
                        }
                    }
                    if command_id.is_some() {
                        publish(&mut out, &playback.snapshot(command_id))?;
                        changed = false;
                    }
                }
                _ => publish(
                    &mut out,
                    &json!({"error": "Expected a JSON command object"}),
                )?,
            }
        }
        changed |= playback.prepare_next()?;
        if changed {
            publish(&mut out, &playback.snapshot(None))?;
        }
    }
}

fn publish(out: &mut impl Write, value: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut *out, value)?;
    out.write_all(b"\n")?;
    out.flush()
}
