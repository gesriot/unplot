use crate::{Calibration, Error, Output, OutputMode, ValueFormat};
use std::path::Path;

#[derive(Clone, Copy, Default)]
pub struct ExportOptions {
    pub tsv: bool,
    pub decimal_comma: bool,
    pub steps_table: bool,
}

/// Atomically save UTF-8 text beside the destination before replacing it.
pub fn save_text(path: &Path, text: &str) -> Result<(), Error> {
    use std::io::Write;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(Error::Write)?;
    tmp.write_all(text.as_bytes()).map_err(Error::Write)?;
    tmp.persist(path).map_err(|e| Error::Write(e.error))?;
    Ok(())
}

pub fn export_table(
    out: &Output,
    c: &Calibration,
    options: ExportOptions,
) -> Result<String, Error> {
    let mut table = String::new();
    if !options.tsv {
        // Excel opens a CSV file without a byte order mark in a legacy code page
        // and garbles the Cyrillic header. The clipboard TSV is already Unicode.
        table.push('\u{FEFF}');
    }
    let separator = match (options.tsv, options.decimal_comma) {
        (true, _) => "\t",
        (_, true) => ";",
        _ => ",",
    };
    let mut row = |fields: &[String]| {
        let mut line = fields.join(separator);
        if options.decimal_comma {
            line = line.replace('.', ",");
        }
        table.push_str(&line);
        table.push('\n');
    };
    if options.steps_table {
        if out.mode != OutputMode::Steps {
            return Err(Error::Values(
                "Таблица уровней доступна только для ступеней",
            ));
        }
        row(&["Начало", "Конец", "Длительность", "Значение"].map(String::from));
        for (i, level) in out.levels.iter().enumerate() {
            if i > 0 && out.levels[i - 1].part != level.part {
                row(&[]);
            }
            let a = c.x.value(level.start);
            let b = c.x.value(level.end);
            row(&[
                c.x.text(a)?,
                c.x.text(b)?,
                ValueFormat::Number
                    .text((b - a).abs(), c.x.resolution(a).min(c.x.resolution(b)))?,
                c.y.text(c.y.value(level.value))?,
            ]);
        }
    } else {
        let band = out.mode == OutputMode::Envelope;
        if band {
            row(&["Значение X", "Минимум Y", "Максимум Y"].map(String::from));
        } else {
            row(&["Значение X", "Значение Y"].map(String::from));
        }
        for (i, part) in out.parts.chunks(if band { 2 } else { 1 }).enumerate() {
            if i > 0 {
                row(&[]);
            }
            if band && part.get(1).is_none_or(|p| p.len() != part[0].len()) {
                return Err(Error::Values("У огибающей неполная пара границ"));
            }
            for (j, &p) in part[0].iter().enumerate() {
                let [x, y] = c.values(p);
                if band {
                    let q = part[1][j];
                    let mid = c.values([p[0].midpoint(q[0]), p[1].midpoint(q[1])])[0];
                    let other = c.values(q)[1];
                    row(&[
                        c.x.text(mid)?,
                        c.y.text(y.min(other))?,
                        c.y.text(y.max(other))?,
                    ]);
                } else {
                    row(&[c.x.text(x)?, c.y.text(y)?]);
                }
            }
        }
    }
    Ok(table)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AxisInput, Scale, build_output};
    use anyhow::Result;
    #[test]
    fn separators_parts_levels_and_decreasing_envelope() -> Result<()> {
        let axis = |a: &str, b: &str| AxisInput {
            values: [a.into(), b.into()],
            scale: Scale::Linear,
        };
        let c = Calibration::new(
            [[0., 0.], [100., 0.], [0., 100.]],
            &axis("2024-03-01 23:59:59", "2024-03-02 00:00:01"),
            &axis("20", "10"),
        )?;
        let p = vec![vec![[25., 15.], [75., 15.]], vec![[85., 40.], [95., 40.]]];
        let mut out = build_output(&p, &[], 1., &c.frame, OutputMode::Columns)?;
        let table = |out: &Output, o| export_table(out, &c, o);
        for tsv in [false, true] {
            for comma in [false, true] {
                let text = table(
                    &out,
                    ExportOptions {
                        tsv,
                        decimal_comma: comma,
                        steps_table: false,
                    },
                )?;
                let sep = if tsv {
                    "\t"
                } else if comma {
                    ";"
                } else {
                    ","
                };
                let d = if comma { "," } else { "." };
                assert!(text.contains(&format!("2024-03-01 23:59:59{d}5{sep}18{d}5")));
                assert_eq!(text.starts_with('\u{FEFF}'), !tsv);
                assert!(text.contains("\n\n"));
            }
        }
        let steps = build_output(&p, &[], 1., &c.frame, OutputMode::Steps)?;
        let text = table(
            &steps,
            ExportOptions {
                steps_table: true,
                ..Default::default()
            },
        )?;
        assert!(text.contains("2024-03-01 23:59:59.5,2024-03-02 00:00:00.5,1,18.5"));
        out.mode = OutputMode::Envelope;
        out.parts = vec![vec![[40., 15.]], vec![[42., 40.]]];
        assert!(table(&out, Default::default())?.contains("23:59:59.82,16,18.5"));
        Ok(())
    }
}
