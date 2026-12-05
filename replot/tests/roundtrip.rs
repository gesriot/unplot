use anyhow::{Context, Result};
use replot::{Kind, Row, read_table};
use std::{fs, path::Path};
use unplot::{
    Axis, AxisInput, Calibration, ExportOptions, Output, OutputMode, ValueFormat, build_output,
    export_table,
};

fn axis(a: &str, b: &str) -> AxisInput {
    AxisInput {
        values: [a.into(), b.into()],
        scale: Default::default(),
    }
}

// Compare every coordinate in axis pixels to the original, before export rounding.
fn near(axis: Axis, read: f64, original: f64) -> Result<()> {
    assert!(
        (axis.position(read)? - axis.position(original)?).abs() <= 0.01,
        "{read} vs {original}"
    );
    if axis.format == ValueFormat::Time {
        assert!(
            (read - original).abs() < 1.,
            "wrong day: {read} vs {original}"
        );
    }
    Ok(())
}

fn roundtrip(out: &Output, c: &Calibration, kind: Kind) -> Result<()> {
    for tsv in [false, true] {
        for comma in [false, true] {
            let text = export_table(
                out,
                c,
                ExportOptions {
                    tsv,
                    decimal_comma: comma,
                    steps_table: kind == Kind::Levels,
                },
            )?;
            let table = read_table(&text)?;
            assert_eq!(
                (table.kind, table.x_format, table.y_format),
                (kind, c.x.format, c.y.format)
            );
            assert_eq!(
                table.separator,
                if tsv {
                    '\t'
                } else if comma {
                    ';'
                } else {
                    ','
                }
            );
            if !tsv || text.contains('.') || text.contains(',') {
                assert_eq!(table.decimal, Some(if comma { ',' } else { '.' }));
            }
            assert!(!table.parts.is_empty());
            match kind {
                Kind::Points => {
                    assert_eq!(table.parts.len(), out.parts.len());
                    for (rows, part) in table.parts.iter().zip(&out.parts) {
                        assert_eq!(rows.len(), part.len());
                        for (row, pixel) in rows.iter().zip(part) {
                            let Row::Point { x, y } = *row else {
                                panic!("expected point")
                            };
                            let [a, b] = c.values(*pixel);
                            near(c.x, x, a)?;
                            near(c.y, y, b)?;
                        }
                    }
                }
                Kind::Envelope => {
                    assert_eq!(table.parts.len() * 2, out.parts.len());
                    for (rows, pair) in table.parts.iter().zip(out.parts.as_chunks::<2>().0) {
                        assert_eq!(rows.len(), pair[0].len());
                        for ((row, p), q) in rows.iter().zip(&pair[0]).zip(&pair[1]) {
                            let Row::Envelope { x, min, max } = *row else {
                                panic!("expected envelope")
                            };
                            let a = c.values(*p)[1];
                            let b = c.values(*q)[1];
                            near(
                                c.x,
                                x,
                                c.values([p[0].midpoint(q[0]), p[1].midpoint(q[1])])[0],
                            )?;
                            near(c.y, min, a.min(b))?;
                            near(c.y, max, a.max(b))?;
                        }
                    }
                }
                Kind::Levels => {
                    let groups: Vec<_> = out.levels.chunk_by(|a, b| a.part == b.part).collect();
                    assert_eq!(table.parts.len(), groups.len());
                    for (rows, levels) in table.parts.iter().zip(groups) {
                        assert_eq!(rows.len(), levels.len());
                        for (row, level) in rows.iter().zip(levels) {
                            let Row::Level { start, end, value } = *row else {
                                panic!("expected level")
                            };
                            near(c.x, start, c.x.value(level.start))?;
                            near(c.x, end, c.x.value(level.end))?;
                            near(c.y, value, c.y.value(level.value))?;
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

#[test]
fn calibrated_axes_and_midnight() -> Result<()> {
    let parts = vec![vec![[10.2, 20.], [55.4, 20.]], vec![[70., 80.], [85., 80.]]];
    let mut log = axis("1e-8", "1000");
    log.scale = unplot::Scale::Log;
    for (x, y) in [
        (log, axis("5", "10")),
        (axis("25", "-5"), axis("23:59:59", "00:00:01")),
        (
            axis("23:59:59", "00:00:01"),
            axis("2024-02-29 23:59:59", "2024-03-01 00:00:01"),
        ),
        (
            axis("2024-02-29 23:59:59", "2024-03-01 00:00:01"),
            axis("10", "1"),
        ),
    ] {
        let c = Calibration::new([[0., 0.], [100., 0.], [0., 100.]], &x, &y)?;
        let out = build_output(&parts, &[], 1., &c.frame, OutputMode::Steps)?;
        roundtrip(&out, &c, Kind::Points)?;
        roundtrip(&out, &c, Kind::Levels)?;
    }
    Ok(())
}

#[test]
fn levels_at_coarse_precision_and_across_a_full_day() -> Result<()> {
    let marks = [[0., 0.], [100., 0.], [0., 100.]];
    let y = axis("0", "1");
    // At this scale the exporter rounds small coordinates and durations to zero.
    let c = Calibration::new(marks, &axis("0", "9900000"), &y)?;
    let parts = vec![vec![[0.0049, 20.], [1.038, 20.]]];
    let out = build_output(&parts, &[], 1., &c.frame, OutputMode::Steps)?;
    roundtrip(&out, &c, Kind::Levels)?;

    let c = Calibration::new(marks, &axis("00:00", "12:00"), &y)?;
    let parts = vec![vec![[2., 20.], [202., 20.]]];
    let out = build_output(&parts, &[], 1., &c.frame, OutputMode::Steps)?;
    roundtrip(&out, &c, Kind::Levels)
}

#[test]
fn five_real_traces() -> Result<()> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bench/real");
    let mut count = 0;
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let truth: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
        let marks = &truth["calibration"];
        let coord = |mark: &str| serde_json::from_value(marks[mark]["px"].clone());
        let labels = |end: &str, key: &str, format: ValueFormat| -> Result<AxisInput> {
            let value = |mark: &str| marks[mark][key].as_f64().context("Нет значения отметки");
            Ok(axis(
                &format.text(value("origin")?, 0.)?,
                &format.text(value(end)?, 0.)?,
            ))
        };
        let c = Calibration::new(
            [coord("origin")?, coord("x_max")?, coord("y_max")?],
            &labels("x_max", "x", ValueFormat::Time)?,
            &labels("y_max", "y", ValueFormat::Number)?,
        )?;
        let image = unplot::load(
            &path.with_file_name(truth["image"].as_str().context("Нет имени изображения")?),
        )?;
        let area = serde_json::from_value(truth["area"].clone())?;
        let mut settings = unplot::Settings::default();
        settings.params.line_color = Some(serde_json::from_value(truth["line"]["color"].clone())?);
        let trace = settings.trace(&image, &c.frame, &area)?;
        for mode in [
            OutputMode::Columns,
            OutputMode::Simplified(unplot::DEFAULT_TOLERANCE),
            OutputMode::Envelope,
            OutputMode::Steps,
            OutputMode::Auto,
        ] {
            settings.output = mode;
            let out = settings.output(&trace, &c.frame)?;
            if out.mode == OutputMode::Steps {
                roundtrip(&out, &c, Kind::Levels)?;
            }
            let kind = if out.mode == OutputMode::Envelope {
                Kind::Envelope
            } else {
                Kind::Points
            };
            roundtrip(&out, &c, kind).with_context(|| format!("{} {mode:?}", path.display()))?;
        }
        count += 1;
    }
    assert_eq!(count, 5);
    Ok(())
}
