use replot::{Chart, ChartError, Table, TimeMode, parse_range, render_png};
use serde::Deserialize;
use std::sync::Arc;
use unplot::ValueFormat;

#[derive(Deserialize)]
pub(crate) struct Edit {
    pub document: u64,
    pub revision: u64,
    pub chart: Chart,
    pub x_bounds: Option<[String; 2]>,
    pub y_bounds: Option<[String; 2]>,
    pub field: String,
}

pub(crate) struct Job {
    pub table: Arc<Table>,
    pub edit: Edit,
}

pub(crate) struct Preview {
    pub url: String,
    pub bytes: Vec<u8>,
    pub chart: Chart,
}

impl Job {
    pub fn render(self) -> Result<Preview, (String, ChartError)> {
        let Edit {
            document,
            revision,
            mut chart,
            x_bounds,
            y_bounds,
            field,
        } = self.edit;
        let bounds = self.table.bounds();
        let xf = if chart.time_x == TimeMode::Clock {
            self.table.x_format
        } else {
            ValueFormat::Number
        };
        let range = |pair: [String; 2], axis, format, data| {
            parse_range([&pair[0], &pair[1]], format, data).map_err(|error| {
                let id = match error {
                    ChartError::RangeBound { index: 0, .. } => format!("{axis}_from"),
                    ChartError::RangeBound { .. } => format!("{axis}_to"),
                    _ => format!("{axis}-range"),
                };
                (id, error)
            })
        };
        if let Some(pair) = x_bounds {
            chart.x_range = Some(range(pair, "x", xf, bounds[0])?);
        }
        if let Some(pair) = y_bounds {
            chart.y_range = Some(range(pair, "y", self.table.y_format, bounds[1])?);
        }
        let bytes = render_png(&self.table, &chart).map_err(|e| (field, e))?;
        Ok(Preview {
            url: format!("/plot/{document}-{revision}.png"),
            bytes,
            chart,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    #[test]
    fn preview_with_text_bounds_matches_export() -> Result<()> {
        let table = Arc::new(replot::read_table(
            "Значение X;Значение Y\n23:59;0,0008\n00:02;0,0016",
        )?);
        let mut chart = Chart {
            multiplier_in_label: true,
            ..Chart::small_report()
        };
        let job = Job {
            table: table.clone(),
            edit: Edit {
                document: 2,
                revision: 7,
                chart: chart.clone(),
                field: "x-range".into(),
                x_bounds: Some(["00:00".into(), "00:01".into()]),
                y_bounds: None,
            },
        };
        let p = job.render().map_err(|(_, e)| e)?;
        chart.x_range = Some([86400., 86460.]);
        assert!(p.bytes == render_png(&table, &chart)?);
        assert_eq!(p.url, "/plot/2-7.png");
        Ok(())
    }
}
