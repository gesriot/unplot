use std::{
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[cfg(target_os = "macos")]
pub(crate) fn decimal_separator() -> Option<String> {
    Some(
        objc2_foundation::NSLocale::currentLocale()
            .decimalSeparator()
            .to_string(),
    )
}

#[cfg(windows)]
pub(crate) fn decimal_separator() -> Option<String> {
    use windows_sys::Win32::Globalization::{GetLocaleInfoEx, LOCALE_SDECIMAL};
    let mut buf = [0u16; 16];
    // A null locale selects the user's number format, including their overrides.
    let size = unsafe {
        GetLocaleInfoEx(
            std::ptr::null(),
            LOCALE_SDECIMAL,
            buf.as_mut_ptr(),
            buf.len() as i32,
        )
    };
    if size <= 1 {
        return None;
    }
    String::from_utf16(&buf[..size as usize - 1]).ok()
}

#[cfg(not(any(target_os = "macos", windows)))]
pub(crate) fn decimal_separator() -> Option<String> {
    None
}

pub(crate) fn path() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let base = std::env::home_dir().map(|p| p.join("Library/Application Support"));
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(any(target_os = "macos", windows)))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|p| p.join(".config")));
    Some(base?.join("Unplot/settings.json"))
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum View {
    Result,
    Mask,
    Missed,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
enum Format {
    #[serde(rename = "unplot-window")]
    Window,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Preferences {
    format: Format,
    comma: Option<bool>,
    levels: bool,
    show_trace: bool,
    view: View,
    brush_size: u16,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            format: Format::Window,
            comma: None,
            levels: false,
            show_trace: true,
            view: View::Result,
            brush_size: 24,
        }
    }
}

impl Preferences {
    pub(crate) fn decimal_comma(&self, separator: Option<&str>) -> bool {
        self.comma
            .unwrap_or(matches!(separator, None | Some("" | ",")))
    }

    fn valid(&self) -> bool {
        (1..=512).contains(&self.brush_size)
    }

    pub(crate) fn load(path: &Path) -> Self {
        match fs::read(path) {
            Ok(data) => serde_json::from_slice(&data)
                .ok()
                .filter(Self::valid)
                .unwrap_or_default(),
            Err(e) => {
                if e.kind() != io::ErrorKind::NotFound {
                    eprintln!("Не удалось прочитать настройки окна: {e}");
                }
                Self::default()
            }
        }
    }

    pub(crate) fn save(&self, path: &Path) -> Result<()> {
        ensure!(self.valid(), "Диаметр кисти должен быть от 1 до 512");
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        unplot::save_text(path, &serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_survive_replacement() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("Unplot/settings.json");
        assert_eq!(Preferences::load(&path), Preferences::default());
        let mut prefs = Preferences {
            levels: true,
            show_trace: false,
            view: View::Missed,
            brush_size: 76,
            ..Default::default()
        };
        prefs.save(&path)?;
        assert_eq!(Preferences::load(&path), prefs);
        prefs.comma = Some(false);
        prefs.save(&path)?;
        assert_eq!(Preferences::load(&path), prefs);
        Ok(())
    }

    #[test]
    fn damaged_or_unrelated_settings_use_defaults() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.json");
        for contents in [
            "{",
            r#"{"format":1,"image":"graph.png"}"#,
            r#"{"format":"other","levels":true,"showTrace":false,"view":"mask","brushSize":8}"#,
            r#"{"format":"unplot-window","levels":true,"showTrace":false,"view":"unknown","brushSize":8}"#,
            r#"{"format":"unplot-window","levels":true,"showTrace":false,"view":"mask","brushSize":513}"#,
        ] {
            fs::write(&path, contents)?;
            assert_eq!(Preferences::load(&path), Preferences::default());
        }
        Ok(())
    }

    #[test]
    fn only_an_explicit_choice_overrides_the_system() {
        for (separator, expected) in [
            (Some("."), false),
            (Some(","), true),
            (None, true),
            (Some(""), true),
        ] {
            let mut prefs = Preferences::default();
            assert_eq!(prefs.decimal_comma(separator), expected);
            for choice in [false, true] {
                prefs.comma = Some(choice);
                assert_eq!(prefs.decimal_comma(separator), choice);
            }
        }
    }
}
