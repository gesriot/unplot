use std::{
    fs::File,
    io::BufReader,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

pub(crate) const FAMILIES: [&str; 6] = ["smooth", "step", "noisy", "spiky", "monotone", "polyline"];
pub(crate) type Point = [f64; 2];

#[derive(Deserialize)]
pub(crate) struct Truth {
    format: u32,
    pub(crate) image: PathBuf,
    pub(crate) size: [u32; 2],
    pub(crate) family: String,
    pub(crate) tags: Vec<String>,
    pub(crate) line: LineStyle,
    calibration: Calibration,
    pub(crate) area: [Point; 4],
    pub(crate) curve: Vec<Vec<Point>>,
    pub(crate) tolerance: f64,
}

#[derive(Deserialize)]
pub(crate) struct LineStyle {
    pub(crate) color: [u8; 3],
    width: f64,
}

#[derive(Deserialize)]
struct Mark {
    px: Point,
    x: Option<f64>,
    y: Option<f64>,
}

#[derive(Deserialize)]
struct Axis {
    scale: String,
    format: String,
}

#[derive(Deserialize)]
struct Calibration {
    origin: Mark,
    x_max: Mark,
    y_max: Mark,
    x_axis: Axis,
    y_axis: Axis,
}

impl Truth {
    pub(crate) fn frame(&self) -> Result<unplot::Frame> {
        let c = &self.calibration;
        Ok(unplot::Frame::new(c.origin.px, c.x_max.px, c.y_max.px)?)
    }

    pub(crate) fn read(path: &Path) -> Result<Self> {
        let file = File::open(path).context("Не удалось открыть эталон")?;
        let truth: Self =
            serde_json::from_reader(BufReader::new(file)).context("Неверный JSON эталона")?;
        truth.validate()?;
        Ok(truth)
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.format == 1,
            "Неизвестная версия эталона: {}",
            self.format
        );
        ensure!(
            !self.image.as_os_str().is_empty() && self.image.is_relative(),
            "Нужен относительный путь к изображению"
        );
        ensure!(!self.size.contains(&0), "Нулевой размер изображения");
        ensure!(
            FAMILIES.contains(&self.family.as_str()),
            "Неизвестное семейство: {}",
            self.family
        );
        ensure!(
            self.line.width > 0. && self.tolerance >= 0.,
            "Неверная толщина линии или допуск"
        );
        let c = &self.calibration;
        ensure!(
            c.origin.x.is_some()
                && c.origin.y.is_some()
                && c.x_max.x.is_some()
                && c.y_max.y.is_some()
                && c.origin.px != c.x_max.px
                && c.origin.px != c.y_max.px,
            "Неверные точки калибровки"
        );
        ensure!(
            [&c.x_axis, &c.y_axis]
                .iter()
                .all(|a| matches!(a.scale.as_str(), "linear" | "log"))
                && matches!(c.x_axis.format.as_str(), "number" | "time" | "datetime")
                && c.y_axis.format == "number",
            "Неизвестный тип оси"
        );
        ensure!(
            !self.curve.is_empty() && self.curve.iter().all(|part| !part.is_empty()),
            "Пустая часть эталонной кривой"
        );
        ensure!(
            self.curve.iter().flatten().all(|p| p
                .iter()
                .zip(self.size)
                .all(|(&v, s)| (0.0..=f64::from(s)).contains(&v))),
            "Кривая выходит за границы изображения"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_version_one() -> Result<()> {
        let json = r#"{
            "format":1,"image":"../graph.png","size":[20,10],"family":"step","tags":["legend"],
            "line":{"color":[1,2,3],"width":1.5},"tolerance":0.5,
            "calibration":{"origin":{"px":[1,8],"x":10,"y":1},"x_max":{"px":[15,8],"x":20},
            "y_max":{"px":[1,1],"y":10},"x_axis":{"scale":"linear","format":"time"},
            "y_axis":{"scale":"log","format":"number"}},
            "area":[[0,0],[20,0],[20,10],[0,10]],"curve":[[[1,2],[3,4]]]
        }"#;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("graph.json");
        std::fs::write(&path, json)?;
        let truth = Truth::read(&path)?;
        assert_eq!(truth.image, Path::new("../graph.png"));
        assert_eq!(truth.curve[0][1], [3., 4.]);
        assert_eq!(truth.tolerance, 0.5);
        Ok(())
    }
}
