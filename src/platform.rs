//! Linux conventions for private application files and executable discovery.
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
use std::{
    env,
    path::{Path, PathBuf},
    process::{Child, Command},
};

/// Each agent owns a process group so launchers and their helpers share a lifetime.
pub fn agent_command(program: &str) -> Command {
    let mut command = Command::new(program);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command
}

// Keep the leader waitable until group teardown, so its PID cannot be reused.
pub fn wait_for_agent_exit(pid: u32, blocking: bool) -> bool {
    let mut options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
    if !blocking {
        options |= WaitIdOptions::NOHANG;
    }
    let id = WaitId::Pid(Pid::from_raw(pid as i32).unwrap());
    loop {
        match waitid(id.clone(), options) {
            Err(rustix::io::Errno::INTR) => continue,
            result => return matches!(result, Ok(Some(_))),
        }
    }
}

pub fn reap_agent(child: &mut Child) -> std::io::Result<std::process::ExitStatus> {
    if kill_process_group(Pid::from_child(child), Signal::KILL).is_err() {
        let _ = child.kill();
    }
    child.wait()
}

pub fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

pub fn config_home() -> Option<PathBuf> {
    let absolute = |key| {
        env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    absolute("XDG_CONFIG_HOME").or_else(|| home_dir().map(|p| p.join(".config")))
}

pub fn executable(name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    env::split_paths(&env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|path| {
            path.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

/// Launch a native Linux folder picker if available (`zenity` or `kdialog`).
/// Returns `Ok(None)` when the user cancels the dialog.
pub fn pick_directory(initial: Option<&Path>) -> Result<Option<PathBuf>, String> {
    let start = initial
        .filter(|p| p.is_dir())
        .map(Path::to_path_buf)
        .or_else(home_dir);

    if let Some(zenity) = executable("zenity") {
        let mut cmd = Command::new(zenity);
        cmd.args([
            "--file-selection",
            "--directory",
            "--title=Choose project folder",
        ]);
        if let Some(dir) = &start {
            let mut arg = dir.as_os_str().to_os_string();
            arg.push("/");
            cmd.arg("--filename").arg(arg);
        }
        let output = cmd
            .output()
            .map_err(|e| format!("Could not launch folder picker: {e}"))?;
        if output.status.success() {
            let chosen = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            return Ok((!chosen.is_empty()).then(|| PathBuf::from(chosen)));
        }
        if output.status.code() == Some(1) {
            return Ok(None);
        }
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            "Folder picker exited unexpectedly".into()
        } else {
            stderr
        });
    }

    if let Some(kdialog) = executable("kdialog") {
        let mut cmd = Command::new(kdialog);
        cmd.arg("--getexistingdirectory");
        if let Some(dir) = &start {
            cmd.arg(dir);
        } else {
            cmd.arg(".");
        }
        cmd.args(["--title", "Choose project folder"]);
        let output = cmd
            .output()
            .map_err(|e| format!("Could not launch folder picker: {e}"))?;
        if output.status.success() {
            let chosen = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            return Ok((!chosen.is_empty()).then(|| PathBuf::from(chosen)));
        }
        if output.status.code() == Some(1) {
            return Ok(None);
        }
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            "Folder picker exited unexpectedly".into()
        } else {
            stderr
        });
    }

    Err("No folder picker found (install zenity or kdialog), or enter a path directly.".into())
}

/// Launch a native Linux multi-file picker if available (`zenity` or `kdialog`).
/// Returns `Ok(Vec::new())` when the user cancels the dialog.
pub fn pick_files(initial: Option<&Path>) -> Result<Vec<PathBuf>, String> {
    let start = initial
        .filter(|p| p.is_dir())
        .map(Path::to_path_buf)
        .or_else(home_dir);

    if let Some(zenity) = executable("zenity") {
        let mut cmd = Command::new(zenity);
        cmd.args([
            "--file-selection",
            "--multiple",
            "--separator=\n",
            "--title=Attach files",
        ]);
        if let Some(dir) = &start {
            let mut arg = dir.as_os_str().to_os_string();
            arg.push("/");
            cmd.arg("--filename").arg(arg);
        }
        let output = cmd
            .output()
            .map_err(|e| format!("Could not launch file picker: {e}"))?;
        if output.status.success() {
            let paths = String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .collect();
            return Ok(paths);
        }
        if output.status.code() == Some(1) {
            return Ok(Vec::new());
        }
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            "File picker exited unexpectedly".into()
        } else {
            stderr
        });
    }

    if let Some(kdialog) = executable("kdialog") {
        let mut cmd = Command::new(kdialog);
        cmd.arg("--getopenfilename");
        if let Some(dir) = &start {
            cmd.arg(dir);
        } else {
            cmd.arg(".");
        }
        cmd.args(["--multiple", "--separate-output", "--title", "Attach files"]);
        let output = cmd
            .output()
            .map_err(|e| format!("Could not launch file picker: {e}"))?;
        if output.status.success() {
            let paths = String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .collect();
            return Ok(paths);
        }
        if output.status.code() == Some(1) {
            return Ok(Vec::new());
        }
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            "File picker exited unexpectedly".into()
        } else {
            stderr
        });
    }

    Err("No file picker found (install zenity or kdialog), or enter a file path below.".into())
}

#[cfg(test)]
pub fn assert_process_dead(pid: &str) {
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(2);
    while let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        // Orphaned grandchildren can remain zombies until init collects them.
        if stat
            .rsplit_once(") ")
            .is_some_and(|(_, fields)| fields.starts_with("Z "))
        {
            return;
        }
        assert!(Instant::now() < deadline, "process {pid} still alive");
        std::thread::sleep(Duration::from_millis(5));
    }
}
