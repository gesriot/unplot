use anyhow::{Context, Result};
use replot::{Chart, Family, Table, TimeMode};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize)]
struct Style {
    width: u32,
    height: u32,
    dpi: f32,
    font: Family,
    font_pt: f32,
    line_pt: f32,
    color: [u8; 3],
    grid: bool,
    frame: bool,
    decimal_comma: bool,
    y_multiplier: bool,
    multiplier_in_label: bool,
    time_x: TimeMode,
}

impl From<&Chart> for Style {
    fn from(c: &Chart) -> Self {
        Self {
            width: c.width,
            height: c.height,
            dpi: c.dpi,
            font: c.font,
            font_pt: c.font_pt,
            line_pt: c.line_pt,
            color: c.color,
            grid: c.grid,
            frame: c.frame,
            decimal_comma: c.decimal_comma,
            y_multiplier: c.y_multiplier,
            multiplier_in_label: c.multiplier_in_label,
            time_x: c.time_x,
        }
    }
}

impl From<Style> for Chart {
    fn from(s: Style) -> Self {
        Self {
            width: s.width,
            height: s.height,
            dpi: s.dpi,
            font: s.font,
            font_pt: s.font_pt,
            line_pt: s.line_pt,
            color: s.color,
            grid: s.grid,
            frame: s.frame,
            decimal_comma: s.decimal_comma,
            y_multiplier: s.y_multiplier,
            multiplier_in_label: s.multiplier_in_label,
            time_x: s.time_x,
            ..Self::default()
        }
    }
}

pub(crate) fn path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("REPLOT_CONFIG_DIR") {
        return Some(PathBuf::from(dir).join("settings.json"));
    }
    #[cfg(target_os = "macos")]
    let base = std::env::home_dir().map(|p| p.join("Library/Application Support"));
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(any(target_os = "macos", windows)))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|p| p.join(".config")));
    Some(base?.join("Replot/settings.json"))
}

pub(crate) fn load(path: Option<&Path>, table: &Table) -> Chart {
    path.and_then(|p| fs::read(p).ok())
        .and_then(|b| serde_json::from_slice::<Style>(&b).ok())
        .map(Chart::from)
        .map(|mut chart| {
            if table.x_format == unplot::ValueFormat::Number {
                chart.time_x = TimeMode::Clock;
            }
            chart
        })
        .filter(|c| c.validate_for(table).is_ok())
        .unwrap_or_default()
}

pub(crate) fn save(path: Option<&Path>, c: &Chart) -> Result<()> {
    let path = path.context("Не найдена папка настроек Replot")?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).context("Не удалось создать папку настроек")?;
    }
    unplot::save_text(path, &serde_json::to_string_pretty(&Style::from(c))?)
        .context("Не удалось сохранить стиль")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn style_round_trip_only_transfers_appearance() -> Result<()> {
        let table = replot::read_table("Значение X;Значение Y\n23:58;0\n23:59;1")?;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("Replot/settings.json");
        let chart = Chart {
            title: "Опыт".into(),
            x_label: Some("X".into()),
            y_label: "Ток".into(),
            x_range: Some([1., 3.]),
            y_range: Some([2., 5.]),
            log_x: true,
            log_y: true,
            grid: true,
            frame: true,
            decimal_comma: false,
            multiplier_in_label: true,
            time_x: TimeMode::Minutes,
            font: Family::Serif,
            color: [1, 2, 3],
            ..Chart::slide()
        };
        save(Some(&path), &chart)?;
        let stored: Value = serde_json::from_slice(&fs::read(&path)?)?;
        let loaded = serde_json::to_value(load(Some(&path), &table))?;
        let initial = serde_json::to_value(Chart::default())?;
        let original = serde_json::to_value(&chart)?;
        let serialized: Value = serde_json::from_str(&serde_json::to_string(&chart)?)?;
        for (key, v) in original.as_object().expect("chart serializes as an object") {
            if [
                "title", "x_label", "y_label", "x_range", "y_range", "log_x", "log_y",
            ]
            .contains(&key.as_str())
            {
                assert!(stored.get(key).is_none());
                assert_eq!(loaded[key], initial[key]);
            } else {
                assert_eq!(stored[key], serialized[key]);
                assert_eq!(&loaded[key], v);
            }
        }
        let mut invalid = stored;
        invalid["width"] = 1.into();
        fs::write(&path, serde_json::to_vec(&invalid)?)?;
        assert_eq!(serde_json::to_value(load(Some(&path), &table))?, initial);
        for bad in [b"{".as_slice(), br#"{"width":0}"#] {
            fs::write(&path, bad)?;
            assert_eq!(serde_json::to_value(load(Some(&path), &table))?, initial);
        }
        Ok(())
    }
}
