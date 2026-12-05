use crate::region::{Quad, convex};
use crate::{AxisInput, Calibration, Error, OutputMode, Preset, Settings};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Serialize, Deserialize)]
pub struct Project {
    pub format: u32,
    pub image: PathBuf,
    /// Pixel marks in O, Xmax, Ymax order.
    pub points: [[f64; 2]; 3],
    pub x: AxisInput,
    pub y: AxisInput,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<[[f64; 2]; 4]>,
    #[serde(default)]
    pub preset: Preset,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub erase: Vec<crate::EraseStroke>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub settings: Map<String, Value>,
}

impl Project {
    fn validated(&self) -> Result<(Calibration, Settings), Error> {
        if self.format != 1 {
            return Err(Error::Values("Неподдерживаемая версия проекта"));
        }
        use std::path::Component::{CurDir, Normal, ParentDir};
        if self.image.file_name().is_none()
            || !matches!(
                self.image.components().next(),
                Some(Normal(_) | CurDir | ParentDir)
            )
        {
            return Err(Error::Values(
                "Нужен относительный путь к файлу изображения",
            ));
        }
        for stroke in &self.erase {
            stroke.validate()?;
        }
        let c = Calibration::new(self.points, &self.x, &self.y)?;
        if self.area.is_some_and(|q| !convex(&q)) {
            return Err(Error::InvalidArea);
        }
        let mut v = serde_json::to_value(self.preset.settings())?;
        for (key, value) in &self.settings {
            v[key] = value.clone();
        }
        let s: Settings = serde_json::from_value(v).map_err(Error::SettingType)?;
        s.check_path(f64::MAX)?;
        crate::output::validate_window(s.smooth_window)?;
        if matches!(s.output, OutputMode::Simplified(t) if !t.is_finite() || t < 0.) {
            return Err(Error::InvalidOutputTolerance);
        }
        Ok((c, s))
    }

    /// Validate stored inputs and resolve preset overrides. Without a stored area the search
    /// area follows the plot frame on the original image, before any erasures.
    pub fn resolve(&self, image: &crate::RgbImage) -> Result<(Calibration, Quad, Settings), Error> {
        let (c, s) = self.validated()?;
        let area = self.area.map_or_else(|| c.frame_area(image), Ok)?;
        Ok((c, area, s))
    }
    pub fn read(path: &Path) -> Result<Self, Error> {
        let project: Self = serde_json::from_slice(&fs::read(path)?)?;
        project.validated()?;
        Ok(project)
    }
    pub fn save(&self, path: &Path) -> Result<(), Error> {
        self.validated()?;
        crate::save_text(path, &serde_json::to_string_pretty(self)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use serde_json::json;
    #[test]
    fn read_save_relative_path_overrides_and_future_fields() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("chart.json");
        let src = json!({"format":1,"image":"images/test.png","points":[[0,0],[100,0],[2,40]],"x":{"values":["11:49","11:50"]},"y":{"values":["1","10"],"scale":"log"},"preset":"smooth","settings":{"smooth_window":9,"color_tolerance":52,"line_width":2.5},"guides":[]});
        fs::write(&file, serde_json::to_vec(&src)?)?;
        let p = Project::read(&file)?;
        // Blank paper has no frame, so the area reaches the image edges.
        let blank = crate::RgbImage::from_pixel(100, 40, image::Rgb([255; 3]));
        let (_, q, s) = p.resolve(&blank)?;
        assert_eq!(
            (s.smooth_window, s.params.color_tolerance, s.line_width),
            (9, 52., Some(2.5))
        );
        assert_eq!(q, [[0., 0.], [100., 0.], [100., 40.], [0., 40.]]);
        assert_eq!(
            file.with_file_name(&p.image),
            dir.path().join("images/test.png")
        );
        p.save(&file)?;
        let again = Project::read(&file)?;
        assert_eq!(again.x.values[0], "11:49");
        assert_eq!(again.resolve(&blank)?.2, s);
        for (key, bad) in [
            ("format", json!(2)),
            ("image", json!("")),
            ("area", json!([[0, 0], [0, 0], [0, 0], [0, 0]])),
        ] {
            let mut broken = src.clone();
            broken[key] = bad;
            fs::write(&file, serde_json::to_vec(&broken)?)?;
            assert!(Project::read(&file).is_err());
        }
        for settings in [
            json!({"smooth_window":4}),
            json!({"weak_threshold":0.9}),
            json!({"line_width":-1}),
            json!({"output":{"simplified":-1}}),
        ] {
            let mut broken = src.clone();
            broken["settings"] = settings;
            fs::write(&file, serde_json::to_vec(&broken)?)?;
            assert!(Project::read(&file).is_err());
        }
        Ok(())
    }
}
