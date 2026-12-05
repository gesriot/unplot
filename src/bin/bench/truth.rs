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
    pub(crate) dash: Option<Dash>,
    pub(crate) tolerance: f64,
}

#[derive(Deserialize)]
pub(crate) struct Dash {
    pub(crate) lengths: Vec<f64>,
    pub(crate) scale: [f64; 2],
}

#[derive(Deserialize)]
pub(crate) struct LineStyle {
    pub(crate) color: [u8; 3],
    pub(crate) width: f64,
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

// Stable across directories and runs, including the phase of each guide click.
pub(super) fn uniform(name: &Path) -> Result<impl FnMut() -> f64> {
    let mut state = name
        .file_name()
        .context("У эталона нет имени файла")?
        .as_encoded_bytes()
        .iter()
        .fold(0xcbf29ce484222325_u64, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
        });
    Ok(move || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 11) as f64 / (1_u64 << 53) as f64
    })
}

impl Truth {
    fn marks(&self) -> [Point; 3] {
        let c = &self.calibration;
        [c.origin.px, c.x_max.px, c.y_max.px]
    }
    pub(super) fn shifted_marks(&self, name: &Path, jitter: f64) -> Result<[Point; 3]> {
        let mut random = uniform(name)?;
        let mut shift = |p: Point| p.map(|v| v + jitter * (2. * random() - 1.));
        Ok(self.marks().map(&mut shift))
    }
    pub(super) fn project(&self) -> Result<(unplot::Project, [f64; 4])> {
        use unplot::{AxisInput, Scale, ValueFormat};
        let c = &self.calibration;
        let values = [c.origin.x, c.origin.y, c.x_max.x, c.y_max.y]
            .map(|v| v.expect("validated marks have axis values"));
        let axis = |axis: &Axis, a: f64, b: f64| -> Result<AxisInput> {
            let format = match axis.format.as_str() {
                "number" => ValueFormat::Number,
                "time" => ValueFormat::Time,
                "datetime" => ValueFormat::DateTime,
                _ => anyhow::bail!("Неизвестный формат оси"),
            };
            Ok(AxisInput {
                values: [format.text(a, 0.)?, format.text(b, 0.)?],
                scale: if axis.scale == "log" {
                    Scale::Log
                } else {
                    Scale::Linear
                },
            })
        };
        Ok((
            unplot::Project {
                format: 1,
                image: self.image.clone(),
                points: self.marks(),
                x: axis(&c.x_axis, values[0], values[2])?,
                y: axis(&c.y_axis, values[1], values[3])?,
                area: Some(self.area),
                preset: Default::default(),
                erase: Vec::new(),
                settings: Default::default(),
            },
            values,
        ))
    }
    /// Axes from the marks shifted by up to `jitter` px, and the search area the
    /// window would build from those marks: the same rectangle in axis units.
    pub(crate) fn placement(
        &self,
        name: &Path,
        jitter: f64,
        grow: f64,
    ) -> Result<(unplot::Frame, [Point; 4])> {
        let marks = self.marks();
        let moved = self.shifted_marks(name, jitter)?;
        let frame = unplot::Frame::new(moved[0], moved[1], moved[2])?;
        if jitter == 0. && grow == 0. {
            return Ok((frame, self.area));
        }
        let exact = unplot::Frame::new(marks[0], marks[1], marks[2])?;
        let spans = |f: &unplot::Frame, m: [Point; 3]| [f.to_axes(m[1])[0], f.to_axes(m[2])[1]];
        let [sx, sy] = spans(&exact, marks);
        let [mx, my] = spans(&frame, moved);
        let projected = self.area.map(|p| exact.to_axes(p));
        let center: Point =
            std::array::from_fn(|i| projected.iter().map(|p| p[i]).sum::<f64>() / 4.);
        let area = projected.map(|[s, t]| {
            frame.to_pixel([
                s * mx / sx + (s - center[0]).signum() * grow,
                t * my / sy + (t - center[1]).signum() * grow,
            ])
        });
        Ok((frame, area))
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
        if let Some(dash) = &self.dash {
            ensure!(
                !dash.lengths.is_empty()
                    && dash.lengths.len().is_multiple_of(2)
                    && dash
                        .lengths
                        .iter()
                        .chain(&dash.scale)
                        .all(|&v| v.is_finite() && v >= 0.001),
                "Неверный шаг или масштаб пунктира"
            );
        }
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
        let (frame, area) = truth.placement(&path, 1., 0.)?;
        let shifted = frame.to_pixel([0., 0.]);
        assert_eq!(
            shifted,
            truth
                .placement(Path::new("another/graph.json"), 1., 0.)?
                .0
                .to_pixel([0., 0.])
        );
        let (exact, exact_area) = truth.placement(&path, 0., 0.)?;
        let original = exact.to_pixel([0., 0.]);
        assert_eq!(exact_area, truth.area);
        assert_ne!(shifted, original);
        assert!(
            shifted
                .into_iter()
                .zip(original)
                .all(|(a, b)| (a - b).abs() <= 1.)
        );
        let (_, expanded) = truth.placement(&path, 1., 3.)?;
        for (a, b) in area.iter().zip(expanded) {
            for (before, after) in frame.to_axes(*a).into_iter().zip(frame.to_axes(b)) {
                assert!(((before - after).abs() - 3.).abs() < 1e-9);
            }
        }
        // The area stays a rectangle along the shifted axes and moves with the marks.
        let corners = area.map(|p| frame.to_axes(p));
        assert!((corners[0][1] - corners[1][1]).abs() < 1e-9);
        assert!((corners[1][0] - corners[2][0]).abs() < 1e-9);
        assert!(
            area.iter()
                .zip(truth.area)
                .all(|(a, b)| { a.iter().zip(b).all(|(x, y)| (x - y).abs() <= 4.) })
        );
        Ok(())
    }
}
