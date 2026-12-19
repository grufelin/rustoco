use rune::CpuFirst;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum RenderMode {
    #[default]
    Automatic,
    PreferCpu,
    Gpu,
}

impl RenderMode {
    pub(crate) const ALL: [Self; 3] = [Self::Automatic, Self::PreferCpu, Self::Gpu];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Automatic => "Automatic",
            Self::PreferCpu => "Prefer CPU",
            Self::Gpu => "GPU",
        }
    }

    pub(crate) fn cpu_first(self) -> CpuFirst {
        match self {
            Self::Automatic => CpuFirst::Auto,
            Self::PreferCpu => CpuFirst::Only,
            Self::Gpu => CpuFirst::Off,
        }
    }

    fn file_value(self) -> &'static str {
        match self {
            Self::Automatic => "auto",
            Self::PreferCpu => "cpu",
            Self::Gpu => "gpu",
        }
    }
}

#[derive(Default)]
pub(crate) struct RenderPreference {
    path: Option<PathBuf>,
    saved: RenderMode,
    error: Option<String>,
}

impl RenderPreference {
    pub(crate) fn load() -> Self {
        crate::platform::config_home()
            .map(|dir| Self::from_config_home(&dir))
            .unwrap_or_default()
    }

    pub(crate) fn from_config_home(dir: &Path) -> Self {
        let path = dir.join("rustoco/rendering");
        if matches!(path.try_exists(), Ok(false)) {
            let mut preference = Self::read(dir.join("runestone-conversation-demo/rendering"));
            preference.path = Some(path);
            return preference;
        }
        Self::read(path)
    }

    pub(crate) fn read(path: PathBuf) -> Self {
        let (mode, error) = match read_mode(&path) {
            Ok(mode) => (mode, None),
            Err(error) => (
                RenderMode::Automatic,
                Some(format!("Could not read the rendering setting ({error}).")),
            ),
        };
        Self {
            path: Some(path),
            saved: mode,
            error,
        }
    }

    pub(crate) fn saved(&self) -> RenderMode {
        self.saved
    }

    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(crate) fn save(&mut self, mode: RenderMode) {
        if self.saved == mode && self.error.is_none() {
            return;
        }
        let result = self
            .path
            .as_deref()
            .ok_or_else(|| io::Error::other("no user config directory"))
            .and_then(|path| write_mode(path, mode));
        match result {
            Ok(()) => {
                self.saved = mode;
                self.error = None;
            }
            Err(error) => {
                self.error = Some(format!("Could not save the rendering setting ({error})."));
            }
        }
    }
}

fn read_mode(path: &Path) -> io::Result<RenderMode> {
    let value = match fs::read_to_string(path) {
        Ok(value) => value,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(RenderMode::default()),
        Err(error) => return Err(error),
    };
    RenderMode::ALL
        .into_iter()
        .find(|mode| mode.file_value() == value.trim())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "expected auto, cpu, or gpu"))
}

fn write_mode(path: &Path, mode: RenderMode) -> io::Result<()> {
    let dir = path
        .parent()
        .expect("rendering file has a parent directory");
    fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    writeln!(file, "{}", mode.file_value())?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}
