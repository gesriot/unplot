use serde::{Deserialize, Serialize};
use thiserror::Error;
use unplot::ValueFormat;

use crate::{Row, Table};

#[derive(Debug, Error)]
pub enum ChartError {
    #[error("{0}")]
    Settings(&'static str),
    #[error("В шрифте отсутствует символ «{0}»")]
    Glyph(char),
    #[error("{source}")]
    RangeBound { index: usize, source: unplot::Error },
    #[error(transparent)]
    Value(#[from] unplot::Error),
    #[error("Не удалось записать PNG")]
    Png(#[from] png::EncodingError),
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Family {
    #[default]
    Sans,
    Serif,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TimeMode {
    #[default]
    Clock,
    Seconds,
    Minutes,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Chart {
    pub width: u32,
    pub height: u32,
    pub dpi: f32,
    pub font: Family,
    pub font_pt: f32,
    pub title: String,
    pub x_label: Option<String>,
    pub y_label: String,
    pub x_range: Option<[f64; 2]>,
    pub y_range: Option<[f64; 2]>,
    pub log_x: bool,
    pub log_y: bool,
    pub decimal_comma: bool,
    pub time_x: TimeMode,
    pub y_multiplier: bool,
    pub multiplier_in_label: bool,
    pub grid: bool,
    pub frame: bool,
    pub line_pt: f32,
    pub color: [u8; 3],
}

impl Default for Chart {
    fn default() -> Self {
        Self {
            width: 1890,
            height: 1181,
            dpi: 300.,
            font: Family::Sans,
            font_pt: 10.,
            title: String::new(),
            x_label: None,
            y_label: "Y".into(),
            x_range: None,
            y_range: None,
            log_x: false,
            log_y: false,
            decimal_comma: true,
            time_x: TimeMode::Clock,
            y_multiplier: true,
            multiplier_in_label: false,
            grid: false,
            frame: false,
            line_pt: 0.8,
            color: [33, 45, 55],
        }
    }
}

impl Chart {
    pub fn small_report() -> Self {
        Self {
            width: 945,
            height: 709,
            font_pt: 8.,
            ..Self::default()
        }
    }

    pub fn slide() -> Self {
        Self {
            width: 1920,
            height: 1080,
            dpi: 96.,
            font_pt: 21.,
            line_pt: 1.6,
            ..Self::default()
        }
    }

    pub fn validate_for(&self, table: &Table) -> Result<(), ChartError> {
        crate::layout::layout(table, self).map(|_| ())
    }

    pub(crate) fn validate(&self) -> Result<(), ChartError> {
        if self.width == 0
            || self.height == 0
            || u64::from(self.width) * u64::from(self.height) > 64_000_000
        {
            return Err(ChartError::Settings(
                "Нужен ненулевой размер до 64 миллионов пикселей",
            ));
        }
        if ![self.dpi, self.font_pt, self.line_pt]
            .iter()
            .all(|v| v.is_finite() && *v > 0.)
            || !(0.5..=4096.).contains(&(self.font_pt * self.dpi / 72.))
            || !(0.0..=4096.).contains(&(self.line_pt * self.dpi / 72.))
        {
            return Err(ChartError::Settings(
                "Недопустимые dpi, размер шрифта или толщина линии",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(crate) struct XValues {
    pub(crate) format: ValueFormat,
    pub(crate) label: &'static str,
    origin: f64,
    unit: f64,
}

impl XValues {
    pub(crate) fn new(table: &Table, mode: TimeMode) -> Result<Self, ChartError> {
        let temporal = matches!(table.x_format, ValueFormat::Time | ValueFormat::DateTime);
        if mode == TimeMode::Clock {
            return Ok(Self {
                format: table.x_format,
                origin: 0.,
                unit: 1.,
                label: if temporal { "Время" } else { "X" },
            });
        }
        if !temporal {
            return Err(ChartError::Settings(
                "Для отсчёта времени от начала нужна временная ось X",
            ));
        }
        let first = table
            .parts
            .iter()
            .flatten()
            .next()
            .ok_or(ChartError::Settings("Пустая таблица"))?;
        let origin = match *first {
            Row::Point { x, .. } | Row::Envelope { x, .. } => x,
            Row::Level { start, .. } => start,
        };
        let (unit, label) = if mode == TimeMode::Minutes {
            (60., "t, мин")
        } else {
            (1., "t, с")
        };
        Ok(Self {
            format: ValueFormat::Number,
            origin,
            unit,
            label,
        })
    }
    pub(crate) fn value(self, x: f64) -> f64 {
        (x - self.origin) / self.unit
    }
}
