#![forbid(unsafe_code)]

mod acp;
mod appearance;
mod composer_suggest;
mod icons;
mod live;
mod platform;
mod project_index;
mod prompt;
mod rendering;
mod session;
#[cfg(feature = "simulation")]
mod simulation;
mod storage;
mod workspace;

enum Mode {
    Normal,
    #[cfg(feature = "simulation")]
    Simulation(simulation::Config),
}

fn parse(args: &[String]) -> Result<Mode, String> {
    match args.first().map(String::as_str) {
        None => Ok(Mode::Normal),
        #[cfg(feature = "simulation")]
        Some("--simulation") => simulation::Config::parse(&args[1..]).map(Mode::Simulation),
        #[cfg(not(feature = "simulation"))]
        Some("--simulation") => {
            Err("rebuild with --features simulation to use --simulation".into())
        }
        Some(arg) => Err(format!("unexpected argument {arg}")),
    }
}

fn main() -> std::process::ExitCode {
    rune::tooling::Args::parse();
    match parse(rune::tooling::extra_args()) {
        Ok(Mode::Normal) => live::run(),
        #[cfg(feature = "simulation")]
        Ok(Mode::Simulation(config)) => simulation::run(config),
        Err(error) => {
            eprintln!("rustoco: {error}");
            return std::process::ExitCode::from(2);
        }
    }
    std::process::ExitCode::SUCCESS
}

#[test]
fn playback_requires_explicit_opt_in() {
    assert!(matches!(parse(&[]), Ok(Mode::Normal)));
    assert!(parse(&["--database".into(), "private.sqlite".into()]).is_err());
    assert_eq!(
        parse(&[
            "--simulation".into(),
            "--database".into(),
            "example.sqlite".into()
        ])
        .is_ok(),
        cfg!(feature = "simulation")
    );
}
