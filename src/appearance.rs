use rune::ColorScheme;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

pub const MIN_TEXT_SIZE: u16 = 14;
pub const MAX_TEXT_SIZE: u16 = 24;
pub const DEFAULT_TEXT_SIZE: u16 = 16;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemePreference {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::System => "theme-system",
            Self::Light => "theme-light",
            Self::Dark => "theme-dark",
        }
    }

    pub fn color_scheme(self) -> ColorScheme {
        match self {
            Self::System => ColorScheme::System,
            Self::Light => ColorScheme::Light,
            Self::Dark => ColorScheme::Dark,
        }
    }
}

fn default_text_size() -> u16 {
    DEFAULT_TEXT_SIZE
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AppearanceSettings {
    #[serde(default)]
    pub theme: ThemePreference,
    #[serde(default = "default_text_size")]
    pub text_size: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reduced_motion: Option<bool>,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            theme: ThemePreference::System,
            text_size: DEFAULT_TEXT_SIZE,
            reduced_motion: None,
        }
    }
}

impl AppearanceSettings {
    pub fn validate(&self) -> io::Result<()> {
        if !(MIN_TEXT_SIZE..=MAX_TEXT_SIZE).contains(&self.text_size) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "text_size {} must be between {} and {}",
                    self.text_size, MIN_TEXT_SIZE, MAX_TEXT_SIZE
                ),
            ));
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct AppearancePreference {
    path: Option<PathBuf>,
    saved: AppearanceSettings,
    error: Option<String>,
}

impl AppearancePreference {
    pub fn from_config_dir(dir: &Path) -> Self {
        Self::read(dir.join("appearance.json"))
    }

    pub fn read(path: PathBuf) -> Self {
        let (saved, error) = match read_settings(&path) {
            Ok(settings) => (settings, None),
            Err(error) => (
                AppearanceSettings::default(),
                Some(format!(
                    "Could not read appearance.json ({error}). Using defaults."
                )),
            ),
        };
        Self {
            path: Some(path),
            saved,
            error,
        }
    }

    pub fn saved(&self) -> AppearanceSettings {
        self.saved
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn save(&mut self, settings: AppearanceSettings) {
        if let Err(error) = settings.validate() {
            self.error = Some(format!("Invalid appearance settings ({error})."));
            return;
        }
        let result = self
            .path
            .as_deref()
            .ok_or_else(|| io::Error::other("no user config directory"))
            .and_then(|path| write_settings(path, &settings));
        match result {
            Ok(()) => {
                self.saved = settings;
                self.error = None;
            }
            Err(error) => {
                self.error = Some(format!("Could not save appearance.json ({error})."));
            }
        }
    }
}

fn read_settings(path: &Path) -> io::Result<AppearanceSettings> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(AppearanceSettings::default());
        }
        Err(error) => return Err(error),
    };
    let settings: AppearanceSettings = serde_json::from_slice(&bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    settings.validate()?;
    Ok(settings)
}

fn write_settings(path: &Path, settings: &AppearanceSettings) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Missing parent directory"))?;
    fs::create_dir_all(parent)?;
    let mut file = NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(file.as_file_mut(), settings)?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_uses_defaults_without_error_and_saves_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let mut pref = AppearancePreference::from_config_dir(dir.path());
        assert_eq!(pref.saved(), AppearanceSettings::default());
        assert!(pref.error().is_none());
        assert!(!dir.path().join("appearance.json").exists());

        let updated = AppearanceSettings {
            theme: ThemePreference::Dark,
            text_size: 20,
            reduced_motion: Some(true),
        };
        pref.save(updated);
        assert!(pref.error().is_none());
        assert_eq!(pref.saved(), updated);

        let reloaded = AppearancePreference::from_config_dir(dir.path());
        assert!(reloaded.error().is_none());
        assert_eq!(reloaded.saved(), updated);
    }

    #[test]
    fn malformed_or_out_of_range_file_falls_back_safely_with_notice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("appearance.json");
        fs::write(&path, "{not valid json").unwrap();
        let pref = AppearancePreference::from_config_dir(dir.path());
        assert_eq!(pref.saved(), AppearanceSettings::default());
        assert!(pref.error().is_some());

        fs::write(&path, r#"{"theme":"dark","text_size":99}"#).unwrap();
        let pref = AppearancePreference::from_config_dir(dir.path());
        assert_eq!(pref.saved(), AppearanceSettings::default());
        assert!(
            pref.error()
                .is_some_and(|e| e.contains("between 14 and 24"))
        );

        fs::write(&path, r#"{"theme":"neon","text_size":16}"#).unwrap();
        let pref = AppearancePreference::from_config_dir(dir.path());
        assert_eq!(pref.saved(), AppearanceSettings::default());
        assert!(pref.error().is_some());
    }

    #[test]
    fn partial_json_fills_missing_fields_with_defaults() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("appearance.json"), r#"{"theme":"light"}"#).unwrap();
        let pref = AppearancePreference::from_config_dir(dir.path());
        assert!(pref.error().is_none());
        assert_eq!(
            pref.saved(),
            AppearanceSettings {
                theme: ThemePreference::Light,
                text_size: DEFAULT_TEXT_SIZE,
                reduced_motion: None,
            }
        );
    }
}
