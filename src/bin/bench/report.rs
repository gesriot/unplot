use std::{collections::BTreeSet, fs, path::Path};

use anyhow::{Context, Result};
use image::Rgb;
use unplot::RgbImage;

use super::{
    Case,
    truth::{Point, Truth},
};

fn line(image: &mut RgbImage, a: Point, b: Point, color: [u8; 3]) {
    let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
    // The search quadrilateral may extend outside the raster.
    let (mut first, mut last) = (0.0_f64, 1.0_f64);
    for (origin, delta, limit) in [(a[0], dx, image.width()), (a[1], dy, image.height())] {
        if delta == 0. {
            if origin < 0. || origin >= f64::from(limit) {
                return;
            }
        } else {
            let lo = -origin / delta;
            let hi = (f64::from(limit) - origin) / delta;
            first = first.max(lo.min(hi));
            last = last.min(lo.max(hi));
        }
    }
    if first > last {
        return;
    }
    let steps = ((last - first) * dx.abs().max(dy.abs())).ceil().max(1.) as usize;
    for i in 0..=steps {
        let t = first + (last - first) * i as f64 / steps as f64;
        pixel(
            image,
            (a[0] + t * dx).floor() as i64,
            (a[1] + t * dy).floor() as i64,
            color,
        );
    }
}

fn pixel(image: &mut RgbImage, x: i64, y: i64, color: [u8; 3]) {
    if x >= 0 && y >= 0 && x < i64::from(image.width()) && y < i64::from(image.height()) {
        image.put_pixel(x as u32, y as u32, Rgb(color));
    }
}

fn overlay(case: &Case, out: &Path) -> Result<()> {
    let truth = Truth::read(&case.path)?;
    let mut image = unplot::load(&case.path.with_file_name(&truth.image))?;
    for i in 0..4 {
        line(
            &mut image,
            case.area[i],
            case.area[(i + 1) % 4],
            [0, 150, 255],
        );
    }
    if let Some(g) = &case.guide {
        for pair in g.polyline()?.windows(2) {
            line(&mut image, pair[0], pair[1], [195, 137, 25]);
        }
        for &[x, y] in &g.points {
            for d in -3..=3 {
                pixel(
                    &mut image,
                    x.floor() as i64 + d,
                    y.floor() as i64,
                    [125, 74, 0],
                );
                pixel(
                    &mut image,
                    x.floor() as i64,
                    y.floor() as i64 + d,
                    [125, 74, 0],
                );
            }
        }
    }
    let upper = if case.mode == unplot::OutputMode::Envelope {
        [0, 125, 195]
    } else {
        [220, 0, 200]
    };
    for (parts, colors) in [
        (&truth.curve, [[0, 190, 0]; 2]),
        (&case.overlay_parts, [[220, 0, 200], upper]),
    ] {
        for (part, color) in parts.iter().zip(colors.into_iter().cycle()) {
            for pair in part.windows(2) {
                line(&mut image, pair[0], pair[1], color);
            }
            if let [point] = part.as_slice() {
                line(&mut image, *point, *point, color);
            }
        }
    }
    // A contrasting pixel beside each vertex leaves the stroke itself visible.
    for &[x, y] in case.overlay_parts.iter().flatten() {
        pixel(
            &mut image,
            x.floor() as i64,
            y.floor() as i64 - 1,
            [255, 110, 230],
        );
    }
    for &[a, b] in &case.overlay_levels {
        line(&mut image, a, b, [0, 135, 150]);
    }
    for &[a, b] in &case.overlay_fills {
        line(&mut image, a, b, [255, 135, 0]);
    }
    image
        .save(out)
        .with_context(|| format!("Не удалось записать наложение {}", out.display()))
}

pub(super) fn worst(cases: &[Case], n: usize, folder: Option<&Path>) -> Result<()> {
    if n == 0 {
        return Ok(());
    }
    let mut chosen = BTreeSet::new();
    for by_false in [false, true] {
        let mut rows = Vec::new();
        for (i, case) in cases.iter().enumerate().filter(|(_, c)| !c.real) {
            let m = &case.metrics;
            let completeness = 100. * m.covered as f64 / m.samples as f64;
            let false_share = (m.found_samples > 0)
                .then(|| 100. * m.false_samples as f64 / m.found_samples as f64);
            if by_false && false_share.is_none() {
                continue;
            }
            let order = if by_false {
                -false_share.unwrap_or_default()
            } else {
                completeness
            };
            rows.push((order, i, completeness, false_share));
        }
        rows.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        println!(
            "\n{}",
            if by_false {
                "Наибольшая доля ложной длины"
            } else {
                "Наименьшая полнота"
            }
        );
        println!("| Эталон | Семейство | Теги | Толщина, px | Цвет RGB | Полнота, % | Ложные, % |");
        println!("|---|---|---|---:|---|---:|---:|");
        for (_, i, completeness, false_share) in rows.into_iter().take(n) {
            let case = &cases[i];
            let share = false_share.map_or_else(|| "–".into(), |v| format!("{v:.3}"));
            println!(
                "| {} | {} | {} | {:.3} | {:?} | {:.3} | {} |",
                case.path.display(),
                case.family,
                case.tags.join(", "),
                case.width,
                case.color,
                completeness,
                share
            );
            chosen.insert(i);
        }
    }
    if let Some(dir) = folder {
        fs::create_dir_all(dir)
            .with_context(|| format!("Не удалось создать папку {}", dir.display()))?;
        for i in chosen {
            let case = &cases[i];
            let stem = case
                .path
                .file_stem()
                .context("Нет имени эталона")?
                .to_string_lossy();
            overlay(case, &dir.join(format!("overlay-{}-{stem}.png", i + 1)))?;
        }
    }
    Ok(())
}

pub(super) fn compare(
    cases: &[Case],
    path: &Path,
    guided: bool,
    count: usize,
    overlays: Option<&Path>,
) -> Result<()> {
    use std::collections::BTreeMap;
    let mut csv = csv::Reader::from_path(path)?;
    let headers = csv.headers()?;
    let field = |name: &str| {
        headers
            .iter()
            .position(|h| h == name)
            .with_context(|| format!("В CSV нет столбца «{name}»"))
    };
    let (id, complete, false_len) = (
        field("Эталон")?,
        field(super::COLUMNS[3])?,
        field(super::COLUMNS[4])?,
    );
    let count_fields =
        [super::EVENTS[3], super::EVENTS[6]].map(|name| headers.iter().position(|h| h == name));
    let mut old = BTreeMap::new();
    for record in csv.records() {
        let r = record?;
        let parse = |i: usize| -> Result<Option<f64>> {
            if r[i].is_empty() {
                return Ok(None);
            }
            let v: f64 = r[i].parse().context("Некорректная доля в CSV")?;
            anyhow::ensure!((0.0..=100.).contains(&v), "Доля в CSV вне диапазона");
            Ok(Some(v))
        };
        let count = |field: Option<usize>| {
            field
                .map(|i| {
                    r[i].parse::<usize>()
                        .context("Некорректное число событий в CSV")
                })
                .transpose()
        };
        anyhow::ensure!(
            old.insert(
                std::path::PathBuf::from(&r[id]),
                (
                    parse(complete)?,
                    parse(false_len)?,
                    count(count_fields[0])?,
                    count(count_fields[1])?
                )
            )
            .is_none(),
            "Повтор эталона в CSV: {}",
            &r[id]
        );
    }
    println!("\nУхудшения относительно прошлого прогона");
    println!(
        "| Эталон | Теги | Полнота была, % | Стала, % | Ложные были, % | Стали, % | Различимые до → после | Вершины до → после |"
    );
    println!("|---|---|---:|---:|---:|---:|---:|---:|");
    let mut new = 0;
    let mut regressions = 0;
    let mut changes = [Vec::new(), Vec::new()];
    for c in cases {
        let Some((before, wrong, jumps, peaks)) = old.remove(&c.path) else {
            new += 1;
            continue;
        };
        let m = &c.metrics;
        let rate = |n: u64, d: u64| (d > 0).then(|| 100. * n as f64 / d as f64);
        let after = rate(m.covered, m.samples);
        let now = rate(m.false_samples, m.found_samples);
        if guided && let Some(delta) = before.zip(after).map(|(a, b)| b - a) {
            let false_delta = wrong.zip(now).map(|(a, b)| b - a);
            for (set, sign) in changes.iter_mut().zip([1., -1.]) {
                if sign * delta > 1. || false_delta.is_some_and(|v| -sign * v > 0.5) {
                    let rank = (sign * delta).max(-sign * false_delta.unwrap_or(0.));
                    set.push((rank, c, delta, false_delta));
                }
            }
        }
        let matched = c.transitions.distinct_offsets.len();
        let covered = c.transitions.covered_peaks;
        let counts = |old: Option<usize>, new: usize| {
            old.map_or_else(|| "–".into(), |n| format!("{n} → {new}"))
        };
        if before.zip(after).is_some_and(|(a, b)| a - b > 1.)
            || wrong.zip(now).is_some_and(|(a, b)| b - a > 1.)
            || jumps.is_some_and(|n| matched < n)
            || peaks.is_some_and(|n| covered < n)
        {
            println!(
                "| {} | {} | {} | {} | {} | {} | {} | {} |",
                c.path.display(),
                c.tags.join(", "),
                super::display(before),
                super::display(after),
                super::display(wrong),
                super::display(now),
                counts(jumps, matched),
                counts(peaks, covered)
            );
            regressions += 1;
        }
    }
    println!(
        "Ухудшений: {regressions}. Только в прошлом прогоне: {}. Только в текущем: {new}.",
        old.len()
    );
    if guided {
        for (mut set, (label, subdir)) in changes
            .into_iter()
            .zip([("Стали лучше", "better"), ("Стали хуже", "worse")])
        {
            set.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.path.cmp(&b.1.path)));
            println!(
                "\n{label}: {}. Пороги: 1 п. п. полноты или 0,5 п. п. ложной длины.",
                set.len()
            );
            println!(
                "| Эталон | Δ полноты, п. п. | Δ ложных, п. п. | Эталон вне досягаемости полосы, % |"
            );
            println!("|---|---:|---:|---:|");
            for (i, (_, c, delta, false_delta)) in set.into_iter().enumerate() {
                println!(
                    "| {} | {delta:+.3} | {} | {} |",
                    c.path.display(),
                    super::display(false_delta),
                    super::display(c.outside)
                );
                if i < count
                    && let Some(dir) = overlays
                {
                    let folder = dir.join(subdir);
                    fs::create_dir_all(&folder)?;
                    let stem = c
                        .path
                        .file_stem()
                        .context("Нет имени эталона")?
                        .to_string_lossy();
                    overlay(c, &folder.join(format!("{:03}-{stem}.png", i + 1)))?;
                }
            }
        }
    }
    Ok(())
}
