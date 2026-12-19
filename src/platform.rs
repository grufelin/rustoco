//! Linux conventions for private application files and executable discovery.
use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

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
