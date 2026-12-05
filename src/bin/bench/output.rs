use super::{
    Case, display,
    metrics::quantile,
    truth::{Point, Truth},
};
use anyhow::{Context, Result, bail, ensure};
use rstar::{RTree, primitives::Line};
use unplot::{DEFAULT_TOLERANCE, Frame, Level, OutputMode};

pub(super) fn parse(s: &str) -> Result<OutputMode> {
    Ok(match s {
        "envelope" => OutputMode::Envelope,
        "columns" => OutputMode::Columns,
        "steps" => OutputMode::Steps,
        "auto" => OutputMode::Auto,
        "simplified" => OutputMode::Simplified(DEFAULT_TOLERANCE),
        _ if s.starts_with("simplified=") => {
            let v: f64 = s["simplified=".len()..]
                .parse()
                .context("Некорректный допуск упрощения")?;
            ensure!(
                v.is_finite() && v >= 0.,
                "Допуск должен быть конечным и неотрицательным"
            );
            OutputMode::Simplified(v)
        }
        _ => bail!("Неизвестный вид результата: {s}"),
    })
}

pub(super) fn name(mode: OutputMode) -> &'static str {
    match mode {
        OutputMode::Envelope => "Огибающая",
        OutputMode::Columns => "Столбцы",
        OutputMode::Steps => "Ступени",
        OutputMode::Simplified(_) => "Упрощение",
        OutputMode::Auto => "Авто",
        _ => "Другой вид",
    }
}

#[derive(Default)]
pub(super) struct LevelStats {
    pub reference: usize,
    pub distinct: usize,
    pub matched: usize,
    pub found: usize,
    pub wrong: usize,
    values: Vec<f64>,
    columns: Vec<f64>,
}

// Consecutive horizontal pieces on the same reference plateau form one level.
fn plateaus(truth: &Truth, frame: &Frame) -> Vec<[f64; 3]> {
    let mut refs = Vec::new();
    for part in &truth.curve {
        let mut span: Option<[f64; 3]> = None;
        for w in part.windows(2) {
            let [a, b] = [w[0], w[1]].map(|q| frame.to_axes(q));
            if (a[1] - b[1]).abs() < 0.01 {
                if (a[0] - b[0]).abs() < 1e-9 {
                    continue;
                }
                span.get_or_insert([a[0], b[0], a[1]])[1] = b[0];
            } else if span.is_some()
                && (a[0] - b[0]).abs() < 1e-9
                && (a[1] - b[1]).abs() <= 2. * truth.tolerance
            {
                // The reference cannot separate plateaus closer than its own tolerance.
                continue;
            } else if let Some(p) = span.take() {
                refs.push(p);
            }
        }
        refs.extend(span);
    }
    for r in &mut refs {
        if r[0] > r[1] {
            r.swap(0, 1);
        }
    }
    refs.sort_by(|a, b| a[0].total_cmp(&b[0]));
    refs
}

pub(super) fn levels(
    truth: &Truth,
    exact: &Frame,
    frame: &Frame,
    levels: &[Level],
    raw: &[Vec<Point>],
    filled: &[[Point; 2]],
) -> LevelStats {
    let refs = plateaus(truth, exact);
    let width = truth.line.width;
    // Two pen widths and an interior column leave a distinguishable plateau.
    let distinct = |r: &[f64; 3]| r[1] - r[0] >= 2. * width + 1.;
    let mut stats = LevelStats {
        reference: refs.len(),
        distinct: refs.iter().filter(|r| distinct(r)).count(),
        found: levels.len(),
        ..Default::default()
    };
    let tol = 1. + truth.tolerance;
    let mut pairs = Vec::new();
    for (i, l) in levels.iter().enumerate() {
        let [a, b] = [l.start, l.end].map(|s| exact.to_axes(frame.to_pixel([s, l.value]))[0]);
        let first = refs.partition_point(|r| r[0] < a - tol);
        for (j, r) in refs
            .iter()
            .enumerate()
            .skip(first)
            .take_while(|(_, r)| r[0] <= a + tol)
        {
            let d = (b - r[1]).abs().max((a - r[0]).abs());
            if d <= tol {
                pairs.push((d, i, j));
            }
        }
    }
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut used, mut seen) = (vec![false; levels.len()], vec![false; refs.len()]);
    let fills = RTree::bulk_load(filled.iter().map(|&[a, b]| Line::new(a, b)).collect());
    let axes: Vec<Vec<_>> = raw
        .iter()
        .map(|p| p.iter().map(|&q| frame.to_axes(q)).collect())
        .collect();
    for (_, i, j) in pairs {
        if used[i] || seen[j] {
            continue;
        }
        used[i] = true;
        seen[j] = true;
        if !distinct(&refs[j]) {
            continue;
        }
        stats.matched += 1;
        let l = levels[i];
        let y = refs[j][2];
        let col = &axes[l.part];
        let mut s = (l.start + width).ceil();
        let stop = l.end - width;
        for w in col.windows(2) {
            if s > stop {
                break;
            }
            if w[1][0] < s || w[1][0] <= w[0][0] {
                continue;
            }
            s = s.max(w[0][0].ceil());
            while s <= stop && s <= w[1][0] {
                let v = w[0][1] + (s - w[0][0]) * (w[1][1] - w[0][1]) / (w[1][0] - w[0][0]);
                let p = frame.to_pixel([s, v]);
                if fills.locate_within_distance(p, 1e-12).next().is_none() {
                    stats.columns.push((exact.to_axes(p)[1] - y).abs());
                    stats
                        .values
                        .push((exact.to_axes(frame.to_pixel([s, l.value]))[1] - y).abs());
                }
                s += 1.;
            }
        }
    }
    stats.wrong = used.iter().filter(|v| !**v).count();
    stats
}

fn errors(mut v: Vec<f64>) -> [Option<f64>; 2] {
    v.sort_unstable_by(f64::total_cmp);
    [quantile(&v, 0.5), quantile(&v, 0.95)]
}
pub(super) const HEADERS: [&str; 19] = [
    "Вид результата",
    "Исходных точек",
    "Точек результата",
    "Покрытие маски, %",
    "Попадание, %",
    "Заполнений",
    "Сомнительный",
    "Длина пути, px",
    "Ширина пера, px",
    "Эталонных уровней",
    "Различимых уровней",
    "Совпало различимых уровней",
    "Найдено уровней",
    "Ложных уровней",
    "Медиана ошибки уровней, px",
    "p95 ошибки уровней, px",
    "Медиана ошибки столбцов, px",
    "p95 ошибки столбцов, px",
    "p95 по длине, px",
];
pub(super) fn csv(c: &Case) -> Vec<String> {
    let mut row = vec![
        name(c.mode).into(),
        c.raw_points.to_string(),
        c.points.to_string(),
    ];
    if let Some(q) = c.quality {
        row.extend([
            (q.coverage * 100.).to_string(),
            (q.hit * 100.).to_string(),
            q.fills.to_string(),
            u8::from(q.doubtful()).to_string(),
        ]);
    } else {
        row.extend([const { String::new() }; 4]);
    }
    row.extend([c.length.to_string(), c.pen.to_string()]);
    let l = &c.levels;
    row.extend([l.reference, l.distinct, l.matched, l.found, l.wrong].map(|v| v.to_string()));
    row.extend(
        errors(l.values.clone())
            .into_iter()
            .chain(errors(l.columns.clone()))
            .map(|v| v.map_or_else(String::new, |v| v.to_string())),
    );
    row.push(errors(c.metrics.along_path.clone())[1].map_or_else(String::new, |v| v.to_string()));
    row
}

pub(super) fn tables(cases: &[Case], requested: OutputMode) {
    let groups = [("Все", false), ("Реальные", true)];
    println!(
        "\nВид результата\n| Набор | Картинок | Точек пути | Точек результата | p95 по длине, px |\n|---|---:|---:|---:|---:|"
    );
    for (name, real) in groups {
        let cs: Vec<_> = cases.iter().filter(|c| c.real == real).collect();
        if cs.is_empty() {
            continue;
        }
        let ds = cs
            .iter()
            .flat_map(|c| c.metrics.along_path.iter().copied())
            .collect();
        println!(
            "| {name} | {} | {} | {} | {} |",
            cs.len(),
            cs.iter().map(|c| c.raw_points).sum::<usize>(),
            cs.iter().map(|c| c.points).sum::<usize>(),
            display(errors(ds)[1])
        );
    }
    if requested == OutputMode::Auto {
        println!(
            "\nАвтовыбор\n| Набор | Семейство | Картинок | Выбраны ступени |\n|---|---|---:|---:|"
        );
        for (name, real) in groups {
            for f in super::truth::FAMILIES {
                let sub: Vec<_> = cases
                    .iter()
                    .filter(|c| c.real == real && c.family == f)
                    .collect();
                if !sub.is_empty() {
                    println!(
                        "| {name} | {f} | {} | {} |",
                        sub.len(),
                        sub.iter().filter(|c| c.mode == OutputMode::Steps).count()
                    );
                }
            }
        }
    }
    if matches!(requested, OutputMode::Steps | OutputMode::Auto) {
        println!(
            "\nУровни\n| Группа | Эталонных | Различимых | Совпало различимых | Найдено | Ложных | Ошибка уровня, медиана / p95, px | Ошибка столбцов, медиана / p95, px |\n|---|---:|---:|---:|---:|---:|---|---|"
        );
        let row = |name: &str, cs: Vec<&Case>| {
            if cs.is_empty() {
                return;
            }
            let mut counts = [0; 5];
            let (mut v, mut b) = (Vec::new(), Vec::new());
            for c in cs {
                let l = &c.levels;
                for (s, i) in
                    counts
                        .iter_mut()
                        .zip([l.reference, l.distinct, l.matched, l.found, l.wrong])
                {
                    *s += i;
                }
                v.extend_from_slice(&l.values);
                b.extend_from_slice(&l.columns);
            }
            print!("| {name} |");
            for n in counts {
                print!(" {n} |");
            }
            for list in [v, b] {
                let [m, p] = errors(list);
                print!(" {} / {} |", display(m), display(p));
            }
            println!();
        };
        for (name, real) in groups {
            row(
                name,
                cases
                    .iter()
                    .filter(|c| c.real == real && (real || c.family == "step"))
                    .collect(),
            );
        }
        for c in cases.iter().filter(|c| c.real) {
            row(
                &c.path.file_stem().unwrap_or_default().to_string_lossy(),
                vec![c],
            );
        }
    }
    println!(
        "\nСомнительные результаты\n| Набор | Плохих | Отмечено плохих | Хороших | Отмечено хороших |\n|---|---:|---:|---:|---:|"
    );
    for (name, real) in groups {
        let mut counts = [0; 4];
        for c in cases.iter().filter(|c| c.real == real) {
            let Some(q) = c.quality else {
                continue;
            };
            let m = &c.metrics;
            let bad =
                m.covered * 100 < m.samples * 95 || m.false_samples * 100 > m.found_samples * 5;
            let i = if bad { 0 } else { 2 };
            counts[i] += 1;
            counts[i + 1] += usize::from(q.doubtful());
        }
        if counts[0] + counts[2] > 0 {
            println!(
                "| {name} | {} | {} | {} | {} |",
                counts[0], counts[1], counts[2], counts[3]
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use unplot::build_output;

    #[test]
    fn explicit_tolerance_and_invalid_output_names() -> Result<()> {
        assert_eq!(parse("simplified=0.25")?, OutputMode::Simplified(0.25));
        for invalid in ["line", "simplified=-1", "simplified=NaN", "simplified=inf"] {
            assert!(parse(invalid).is_err());
        }
        Ok(())
    }

    #[test]
    fn level_matches_both_ends_once_and_compares_the_same_columns() -> Result<()> {
        let frame = Frame::new([0., 0.], [1., 0.], [0., 1.])?;
        let raw = vec![
            vec![[0., 5.1], [4., 4.9], [8., 5.1]],
            vec![[0., 5.1], [8., 5.1]],
            vec![[18., 7.], [20., 7.]],
            vec![[30., 8.], [36., 8.]],
        ];
        let axis = json!({"scale":"linear", "format":"number"});
        let t: Truth = serde_json::from_value(json!({
            "format":1, "image":"plot.png", "size":[40,20], "tags":[], "family":"step",
            "line":{"width":1,"color":[0,0,0]}, "tolerance":0,
            "calibration":{"origin":{"px":[0,0]}, "x_max":{"px":[1,0]}, "y_max":{"px":[0,1]},
                "x_axis":axis, "y_axis":axis},
            "area":[[0,0],[40,0],[40,20],[0,20]],
            "curve":[[[0,5],[4,5],[8,5]], [[18,7],[20,7]], [[30,8],[39,8]]]
        }))?;
        let out = build_output(&raw, &[], 1., &frame, OutputMode::Steps)?;
        let m = levels(&t, &frame, &frame, &out.levels, &raw, &[]);
        assert_eq!(
            (m.reference, m.distinct, m.matched, m.found, m.wrong),
            (3, 2, 1, 4, 2)
        );
        assert_eq!(m.columns.len(), 7);
        assert_eq!(m.values.len(), m.columns.len());
        assert!(m.values.iter().all(|v| *v < 0.02));
        Ok(())
    }
}
