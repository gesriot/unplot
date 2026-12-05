mod envelope;
mod guide;
mod metrics;
mod output;
mod report;
mod settings;
mod transitions;
mod truth;
mod values;

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::ExitCode,
    time::Instant,
};

use anyhow::{Context, Result, bail, ensure};
use metrics::{Measurements, measure, quantile};
use truth::{FAMILIES, Truth};

const DISTORTIONS: [&str; 5] = ["jpeg", "downscale", "blur", "noise", "rotate"];
const EVENTS: [&str; 7] = [
    "Переходов эталона",
    "Различимых",
    "Совпало переходов",
    "Совпало различимых",
    "Найдено переходов",
    "Вершин",
    "Покрыто вершин",
];
const COLUMNS: [&str; 6] = [
    "Медиана, px",
    "p95, px",
    "Макс., px",
    "Полнота ≤ 1 px, %",
    "Ложные > 2 px, %",
    "Время, мс",
];

struct Case {
    calibration: values::Check,
    path: PathBuf,
    family: String,
    tags: Vec<String>,
    real: bool,
    width: f64,
    color: [u8; 3],
    used_color: [u8; 3],
    mode: unplot::OutputMode,
    quality: Option<unplot::TraceQuality>,
    raw_points: usize,
    points: usize,
    pen: f64,
    length: f64,
    levels: output::LevelStats,
    band: envelope::BandStats,
    overlay_levels: Vec<[truth::Point; 2]>,
    part_count: usize,
    reference_parts: usize,
    crosses_break: bool,
    overlay_fills: Vec<[truth::Point; 2]>,
    area: [truth::Point; 4],
    guide: Option<unplot::Guide>,
    outside: Option<f64>,
    area_delta: Option<[f64; 4]>,
    area_ms: Option<f64>,
    overlay_parts: Vec<Vec<truth::Point>>,
    transitions: transitions::Transitions,
    metrics: Measurements,
    ms: f64,
}

#[derive(Clone, Copy)]
enum Algorithm {
    Trace,
    Baseline,
}

#[derive(Clone, Copy)]
enum Color {
    Auto,
    Truth,
}

#[derive(Clone, Copy)]
struct Options<'a> {
    projects: Option<&'a Path>,
    preset: unplot::Preset,
    algorithm: Algorithm,
    color: Color,
    jitter: f64,
    grow: f64,
    overlays: bool,
    auto_area: bool,
    guided: bool,
    guide_width: f64,
    guide_shift: f64,
    settings: unplot::Settings,
}

fn run_case(path: PathBuf, real: bool, options: Options<'_>) -> Result<Case> {
    let truth = Truth::read(&path)?;
    let image_path = path.with_file_name(&truth.image);
    let image = unplot::load(&image_path)?;
    ensure!(
        [image.width(), image.height()] == truth.size,
        "Размер {} не совпадает с эталоном",
        image_path.display()
    );
    let mut settings = options.settings;
    if matches!(options.color, Color::Truth) {
        settings.params.line_color = Some(truth.line.color);
    }
    let (mut project, expected) = truth.project()?;
    let calibration = values::check(&truth, &project, expected)?;
    let (exact, _) = truth.placement(&path, 0., 0.)?;
    let (frame, area, area_delta, area_ms) = if options.auto_area {
        let c = unplot::Calibration::new(
            truth.shifted_marks(&path, options.jitter)?,
            &project.x,
            &project.y,
        )?;
        let start = Instant::now();
        let mut found = c.frame_area(&image)?;
        let ms = start.elapsed().as_secs_f64() * 1000.;
        if options.grow > 0. {
            let g = options.grow;
            for (p, [dx, dy]) in found.iter_mut().zip([[-g, -g], [g, -g], [g, g], [-g, g]]) {
                let [x, y] = c.frame.to_axes(*p);
                *p = c.frame.to_pixel([x + dx, y + dy]);
            }
        }
        // Compare both ends of each side along the true normal, including click tilt.
        let bounds = |quad: [[f64; 2]; 4], axis: usize| {
            let mut positions = quad.map(|p| exact.to_axes(p)[axis]);
            positions.sort_by(f64::total_cmp);
            positions
        };
        let delta = std::array::from_fn(|side| {
            let a = bounds(found, side / 2);
            let b = bounds(truth.area, side / 2);
            let i = 2 * (side % 2);
            let d = [a[i] - b[i], a[i + 1] - b[i + 1]];
            if d[0].abs() > d[1].abs() { d[0] } else { d[1] }
        });
        (c.frame, found, Some(delta), Some(ms))
    } else {
        let (frame, area) = truth.placement(&path, options.jitter, options.grow)?;
        (frame, area, None, None)
    };
    let guide = options
        .guided
        .then(|| guide::clicks(&truth, &path, options.guide_width, options.guide_shift))
        .transpose()?;
    if let Some(dir) = options.projects {
        project.points = truth.shifted_marks(&path, options.jitter)?;
        project.area = (!options.auto_area || options.grow > 0.).then_some(area);
        values::save(
            project,
            dir,
            &path,
            options.preset,
            settings,
            guide.as_ref(),
        )?;
    }
    let start = Instant::now();
    let (output, raw, used_color, filled, pen, quality, lattice) = match options.algorithm {
        Algorithm::Trace => {
            let t = settings.trace_with_guide(&image, &frame, &area, guide.as_ref())?;
            (
                settings.output(&t, &frame)?,
                t.parts,
                t.line_color,
                t.filled,
                t.width,
                Some(t.quality),
                t.lattice,
            )
        }
        Algorithm::Baseline => {
            let raw = unplot::trace_baseline(&image, &area, truth.line.color);
            let out = unplot::build_output_smoothed(
                &raw,
                &[],
                1.,
                &frame,
                settings.output,
                settings.smooth_window,
            )?;
            (out, raw, truth.line.color, Vec::new(), 1., None, frame)
        }
    };
    let ms = start.elapsed().as_secs_f64() * 1000.;
    let band = if output.mode == unplot::OutputMode::Envelope
        && matches!(truth.family.as_str(), "noisy" | "smooth")
    {
        envelope::measure(
            &output,
            &frame,
            &truth.curve,
            truth.tolerance,
            truth.line.width,
        )
    } else {
        Default::default()
    };
    let found = output.parts;
    let metrics = measure(
        &found,
        &truth.curve,
        truth.tolerance,
        &filled,
        truth.dash.as_ref(),
    );
    let levels = if matches!(
        options.settings.output,
        unplot::OutputMode::Steps | unplot::OutputMode::Auto
    ) && (real || truth.family == "step")
    {
        output::levels(&truth, &exact, &frame, &output.levels, &raw, &filled)
    } else {
        Default::default()
    };
    let transitions = transitions::measure(
        &truth.family,
        &truth.curve,
        &found,
        &exact,
        truth.line.width,
        truth.tolerance,
    );
    let crosses_break = truth.tags.iter().any(|t| t == "break")
        && truth.curve.windows(2).any(|pair| {
            let left = exact.to_axes(pair[0][pair[0].len() - 1])[0];
            let right = exact.to_axes(pair[1][0])[0];
            let middle = (left + right) * 0.5;
            found.iter().any(|part| {
                part.windows(2).any(|edge| {
                    let x = [exact.to_axes(edge[0])[0], exact.to_axes(edge[1])[0]];
                    x[0].min(x[1]) < middle && x[0].max(x[1]) >= middle
                })
            })
        });
    let outside = guide
        .as_ref()
        .map(|g| guide::outside(g, &truth, &lattice))
        .transpose()?;
    Ok(Case {
        guide,
        outside,
        calibration,
        area_delta,
        area_ms,
        reference_parts: truth.curve.len(),
        crosses_break,
        quality,
        mode: output.mode,
        pen,
        length: raw
            .iter()
            .flat_map(|p| p.windows(2))
            .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
            .sum(),
        raw_points: raw.iter().map(Vec::len).sum(),
        points: found.iter().map(Vec::len).sum(),
        levels,
        overlay_levels: if options.overlays && (!real || options.guided) {
            output
                .levels
                .iter()
                .map(|l| [l.start, l.end].map(|s| frame.to_pixel([s, l.value])))
                .collect()
        } else {
            Vec::new()
        },
        overlay_fills: if options.overlays && (!real || options.guided) {
            filled
        } else {
            Vec::new()
        },
        transitions,
        path,
        family: truth.family,
        tags: truth.tags,
        real,
        width: truth.line.width,
        color: truth.line.color,
        used_color,
        part_count: raw.len(),
        band,
        area,
        overlay_parts: if options.overlays && (!real || options.guided) {
            found
        } else {
            Vec::new()
        },
        metrics,
        ms,
    })
}

fn read_folder(
    folder: &Path,
    real: bool,
    options: Options<'_>,
    cases: &mut Vec<Case>,
) -> Result<()> {
    let entries = match fs::read_dir(folder) {
        Err(err) if real && err.kind() == io::ErrorKind::NotFound => {
            println!(
                "Реальный набор пропущен: папка {} отсутствует.",
                folder.display()
            );
            return Ok(());
        }
        result => {
            result.with_context(|| format!("Не удалось прочитать папку {}", folder.display()))?
        }
    };
    let mut paths = Vec::new();
    for entry in entries {
        let path = entry
            .with_context(|| format!("Ошибка чтения папки {}", folder.display()))?
            .path();
        if path.extension().is_some_and(|ext| ext == "json") {
            paths.push(path);
        }
    }
    paths.sort();
    ensure!(
        !paths.is_empty(),
        "В папке {} нет эталонов JSON",
        folder.display()
    );
    for path in paths {
        let context = format!("Эталон {}", path.display());
        cases.push(run_case(path, real, options).context(context)?);
    }
    Ok(())
}

struct Summary {
    n: usize,
    values: [Option<f64>; 6],
}

fn mean(values: &[f64]) -> Option<f64> {
    (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
}

/// Distance quantiles pool the points of all images; completeness and the false share are
/// averaged per image, so that long curves (noisy signals) do not outweigh the others.
fn summarize<'a>(cases: impl Iterator<Item = &'a Case>) -> Summary {
    let mut ds = Vec::new();
    let mut times = Vec::new();
    let mut completeness = Vec::new();
    let mut false_shares = Vec::new();
    for case in cases {
        let m = &case.metrics;
        ds.extend_from_slice(&m.distances);
        times.push(case.ms);
        if m.samples > 0 {
            completeness.push(100. * m.covered as f64 / m.samples as f64);
        }
        if m.found_samples > 0 {
            false_shares.push(100. * m.false_samples as f64 / m.found_samples as f64);
        }
    }
    ds.sort_unstable_by(f64::total_cmp);
    times.sort_unstable_by(f64::total_cmp);
    Summary {
        n: times.len(),
        values: [
            quantile(&ds, 0.5),
            quantile(&ds, 0.95),
            ds.last().copied(),
            mean(&completeness),
            mean(&false_shares),
            quantile(&times, 0.5),
        ],
    }
}

fn print_row(label: &str, summary: Summary) {
    print!("| {label} | {} |", summary.n);
    for value in summary.values {
        match value {
            Some(v) => print!(" {v:.3} |"),
            None => print!(" – |"),
        }
    }
    println!();
}

fn distortion(case: &Case) -> Option<&'static str> {
    DISTORTIONS.into_iter().find(|kind| {
        case.tags.iter().any(|tag| {
            tag.split_once('-')
                .is_some_and(|(prefix, _)| prefix == *kind)
        })
    })
}

fn display(value: Option<f64>) -> String {
    value.map_or_else(|| "–".into(), |v| format!("{v:.3}"))
}

fn table(cases: &[Case]) {
    let mut groups: Vec<(&str, Vec<&Case>)> = Vec::new();
    let synthetic: Vec<_> = cases.iter().filter(|c| !c.real).collect();
    let subset = |predicate: &dyn Fn(&Case) -> bool| {
        synthetic.iter().copied().filter(|c| predicate(c)).collect()
    };
    groups.push(("все", synthetic.clone()));
    for f in FAMILIES {
        groups.push((f, subset(&|c| c.family == f)));
    }
    groups.push(("без искажений", subset(&|c| distortion(c).is_none())));
    groups.push((
        "без искажений со сглаживанием",
        subset(&|c| distortion(c).is_none() && !c.tags.iter().any(|t| t == "aa-off")),
    ));
    groups.push((
        "JPEG ≥ 50",
        subset(&|c| {
            c.tags
                .iter()
                .filter_map(|t| t.strip_prefix("jpeg-"))
                .any(|q| q.parse::<u32>().is_ok_and(|v| v >= 50))
        }),
    ));
    for k in DISTORTIONS {
        groups.push((k, subset(&|c| distortion(c) == Some(k))));
    }
    for tag in ["sparse", "neutral", "aa-off"] {
        groups.push((tag, subset(&|c| c.tags.iter().any(|t| t == tag))));
    }
    groups.push((
        "сетка темнее",
        subset(&|c| c.tags.iter().any(|t| t == "grid-gray" || t == "grid-dark")),
    ));
    groups.push((
        "legend/text",
        subset(&|c| c.tags.iter().any(|t| t == "legend" || t == "text")),
    ));
    let dash = |c: &Case| c.tags.iter().any(|t| t.starts_with("dash-"));
    let brk = |c: &Case| c.tags.iter().any(|t| t == "break");
    let specks = |c: &Case| c.tags.iter().any(|t| t == "specks");
    for (label, group) in [
        (
            "без новых свойств",
            subset(&|c| !dash(c) && !brk(c) && !specks(c)),
        ),
        (
            "с новыми свойствами",
            subset(&|c| dash(c) || brk(c) || specks(c)),
        ),
        ("dash", subset(&dash)),
        ("dash без break", subset(&|c| dash(c) && !brk(c))),
        ("break", subset(&brk)),
        ("specks", subset(&specks)),
    ] {
        groups.push((label, group));
    }
    if cases.iter().any(|c| c.real) {
        groups.push(("реальные", cases.iter().filter(|c| c.real).collect()));
    }
    println!("| Группа | N | {} |", COLUMNS.join(" | "));
    println!("|---|---:|---:|---:|---:|---:|---:|---:|");
    for (name, cases) in &groups {
        print_row(name, summarize(cases.iter().copied()));
    }
    println!("\nРазрывы и пятна");
    println!(
        "| Группа | N | Частей эталона | Частей найдено | Совпало частей, % | Заполнено, px | Ложных заполнений, % | Полнота промежутков, % | Пересечено разрывов |"
    );
    println!("|---|---:|---:|---:|---:|---:|---:|---:|---:|");
    for (name, rows) in &groups {
        if rows.is_empty() {
            continue;
        }
        let mut sums = [0.; 4];
        for m in rows.iter().map(|c| &c.metrics.gap) {
            for (sum, value) in sums
                .iter_mut()
                .zip([m.filled, m.false_fill, m.omitted, m.covered])
            {
                *sum += value;
            }
        }
        let ratio = |a, b| display((b > 0.).then(|| 100. * a / b));
        println!(
            "| {name} | {} | {} | {} | {:.3} | {:.2} | {} | {} | {} |",
            rows.len(),
            rows.iter().map(|c| c.reference_parts).sum::<usize>(),
            rows.iter().map(|c| c.part_count).sum::<usize>(),
            100. * rows
                .iter()
                .filter(|c| c.part_count == c.reference_parts)
                .count() as f64
                / rows.len() as f64,
            sums[0],
            ratio(sums[1], sums[0]),
            ratio(sums[3], sums[2]),
            rows.iter().filter(|c| c.crosses_break).count()
        );
    }
    println!("\nПереходы ступенек и вершины пиков");
    println!(
        "| Группа | Эталон | Найденные | Совпало, % | Ложные, % | Медиана ΔX, px | p95 ΔX, px | Ошибка уровня, px | Вершины | Покрыто вершин, % | Различимые | Совпало различимых, % | Ложных для различимых, % | Медиана ΔX различимых, px | p95 ΔX различимых, px |"
    );
    println!("|---|{}", "---:|".repeat(14));
    for (name, cases) in groups {
        if cases
            .iter()
            .any(|c| c.family == "step" || c.family == "spiky")
        {
            transitions::row(name, cases.into_iter());
        }
    }
}

fn write_csv(path: &Path, cases: &[Case]) -> Result<()> {
    if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(dir)?;
    }
    let mut writer = csv::Writer::from_path(path)?;
    writer.write_record(
        ["Эталон", "Набор", "Семейство"]
            .into_iter()
            .chain(COLUMNS)
            .chain(["Цвет трассировки RGB", "Частей"])
            .chain(EVENTS)
            .chain([
                "Частей эталона",
                "Заполнено, px",
                "Ложно заполнено, px",
                "Промежутки, px",
                "Покрыто промежутков, px",
                "Пересечён разрыв",
            ])
            .chain(output::HEADERS)
            .chain([
                "Δ Xmin, px",
                "Δ Xmax, px",
                "Δ Ymin, px",
                "Δ Ymax, px",
                "Поиск рамки, мс",
                "Линия выходит за область",
                "Эталон вне досягаемости полосы, %",
            ]),
    )?;
    for case in cases {
        let group = if case.real {
            "реальные"
        } else {
            "синтетические"
        };
        let mut row = vec![
            case.path.display().to_string(),
            group.to_owned(),
            case.family.clone(),
        ];
        row.extend(
            summarize(std::iter::once(case))
                .values
                .map(|v| v.map_or_else(String::new, |v| v.to_string())),
        );
        row.push(format!("{:?}", case.used_color));
        row.push(case.part_count.to_string());
        let t = &case.transitions;
        row.extend(
            [
                t.reference,
                t.distinct,
                t.offsets.len(),
                t.distinct_offsets.len(),
                t.detected,
                t.peaks,
                t.covered_peaks,
            ]
            .map(|v| v.to_string()),
        );
        row.push(case.reference_parts.to_string());
        let g = &case.metrics.gap;
        row.extend([g.filled, g.false_fill, g.omitted, g.covered].map(|v| v.to_string()));
        row.push(u8::from(case.crosses_break).to_string());
        row.extend(output::csv(case));
        row.extend((0..4).map(|i| {
            case.area_delta
                .map(|d| d[i].to_string())
                .unwrap_or_default()
        }));
        row.push(case.area_ms.map(|v| v.to_string()).unwrap_or_default());
        row.push(
            case.quality
                .map(|q| u8::from(q.clipped.contains(&true)).to_string())
                .unwrap_or_default(),
        );
        row.push(case.outside.map(|v| v.to_string()).unwrap_or_default());
        writer.write_record(row)?;
    }
    writer.flush()?;
    Ok(())
}

fn run() -> Result<()> {
    let mut folders = Vec::new();
    let mut csv = None;
    let mut compare = None;
    let mut projects = None;
    let mut options = Options {
        projects: None,
        preset: Default::default(),
        algorithm: Algorithm::Trace,
        color: Color::Auto,
        jitter: 0.,
        grow: 0.,
        overlays: false,
        auto_area: false,
        guided: false,
        guide_width: 12.,
        guide_shift: 10.,
        settings: unplot::Settings::default(),
    };
    let mut preset = None;
    let mut overrides = Vec::new();
    let mut worst = 20;
    let mut overlay = None;
    let mut args = env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--compare" {
            ensure!(compare.is_none(), "Параметр --compare указан дважды");
            compare = Some(PathBuf::from(
                args.next().context("После --compare укажите имя файла")?,
            ));
        } else if arg == "--csv" {
            ensure!(csv.is_none(), "Параметр --csv указан дважды");
            csv = Some(PathBuf::from(
                args.next().context("После --csv укажите имя файла")?,
            ));
        } else if arg == "--output" {
            let value = args
                .next()
                .context("После --output укажите вид результата")?;
            overrides.push(("output".to_owned(), value.to_string_lossy().into_owned()));
        } else if arg == "--preset" {
            let value = args.next().context("После --preset укажите имя")?;
            preset = Some(settings::parse(&value.to_string_lossy())?);
        } else if arg == "--smooth" {
            let value = args
                .next()
                .context("После --smooth укажите окно в столбцах")?;
            overrides.push((
                "smooth_window".to_owned(),
                value.to_string_lossy().into_owned(),
            ));
        } else if arg == "--set" {
            let value = args
                .next()
                .context("После --set укажите параметр=значение")?;
            let value = value.to_string_lossy();
            let (k, v) = value
                .split_once('=')
                .context("Ожидалось параметр=значение")?;
            overrides.push((k.to_owned(), v.to_owned()));
        } else if arg == "--algo" {
            let name = args
                .next()
                .context("После --algo укажите trace или baseline")?;
            options.algorithm = match name.to_str() {
                Some("trace") => Algorithm::Trace,
                Some("baseline") => Algorithm::Baseline,
                _ => bail!("Неизвестный алгоритм: {}", name.to_string_lossy()),
            };
        } else if arg == "--area" {
            options.auto_area = match args.next().as_deref().and_then(|v| v.to_str()) {
                Some("auto") => true,
                Some("truth") => false,
                _ => bail!("Допустимые значения --area: auto, truth"),
            };
        } else if arg == "--color" {
            options.color = match args
                .next()
                .context("После --color укажите auto или truth")?
                .to_str()
            {
                Some("truth") => Color::Truth,
                Some("auto") => Color::Auto,
                _ => bail!("Допустимые значения --color: auto, truth"),
            };
        } else if arg == "--worst" {
            worst = args
                .next()
                .context("После --worst укажите количество")?
                .to_string_lossy()
                .parse()
                .context("Некорректное количество картинок")?;
        } else if arg == "--overlay" {
            overlay = Some(PathBuf::from(
                args.next().context("После --overlay укажите папку")?,
            ));
        } else if arg == "--guide" {
            options.guided = true;
        } else if arg == "--guide-width" || arg == "--guide-shift" {
            let v: f64 = args
                .next()
                .context("Укажите расстояние в пикселях")?
                .to_string_lossy()
                .parse()
                .context("Некорректное расстояние")?;
            ensure!(
                v.is_finite() && v > 0.,
                "Расстояние должно быть положительным и конечным"
            );
            if arg == "--guide-width" {
                options.guide_width = v;
            } else {
                ensure!(v >= 3., "Максимальный сдвиг должен быть не меньше 3 px");
                options.guide_shift = v;
            }
        } else if arg == "--jitter" || arg == "--grow" {
            let distance: f64 = args
                .next()
                .context("Укажите расстояние в пикселях")?
                .to_string_lossy()
                .parse()
                .context("Некорректное расстояние")?;
            ensure!(
                distance.is_finite() && distance >= 0.,
                "Расстояние должно быть конечным и неотрицательным"
            );
            if arg == "--grow" {
                options.grow = distance;
            } else {
                options.jitter = distance;
            }
        } else if arg == "--write-projects" {
            projects = Some(PathBuf::from(
                args.next()
                    .context("После --write-projects укажите папку")?,
            ));
        } else if arg == "--help" || arg == "-h" {
            println!(
                "Запуск: bench [ПАПКА...] [--algo trace|baseline] [--csv ФАЙЛ] [--write-projects ПАПКА] [--compare ФАЙЛ.csv] [--preset auto|smooth|steps|noisy|dashed|scan] [--set параметр=значение] [--output columns|simplified[=PX]|steps|envelope|auto] [--smooth N] [--color auto|truth] [--area truth|auto] [--guide] [--guide-width PX] [--guide-shift PX] [--jitter PX] [--grow PX] [--worst N] [--overlay ПАПКА]"
            );
            return Ok(());
        } else if arg.to_string_lossy().starts_with('-') {
            bail!("Неизвестный параметр: {}", arg.to_string_lossy());
        } else {
            folders.push(PathBuf::from(arg));
        }
    }
    ensure!(
        !options.guided || matches!(options.algorithm, Algorithm::Trace),
        "Направляющая поддерживается только алгоритмом trace"
    );
    if folders.is_empty() {
        folders.push("bench/data".into());
    }
    options.projects = projects.as_deref();
    if let Some(preset) = preset {
        options.preset = preset;
        options.settings = preset.settings();
    } else {
        options.settings.output = unplot::OutputMode::Columns;
    }
    for (key, value) in overrides {
        settings::set(&mut options.settings, &key, &value)?;
    }
    options.overlays = overlay.is_some() && worst > 0;
    let mut cases = Vec::new();
    for folder in folders {
        read_folder(&folder, false, options, &mut cases)?;
    }
    let real = env::var_os("UNPLOT_REAL_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| "bench/real".into());
    read_folder(&real, true, options, &mut cases)?;
    table(&cases);
    println!(
        "\nОбласть поиска\n| Набор | Картинок | Все стороны в пределах 2 px | Линия выходит за область |\n|---|---:|---:|---:|"
    );
    for real in [false, true] {
        let rows: Vec<_> = cases.iter().filter(|c| c.real == real).collect();
        if rows.is_empty() {
            continue;
        }
        let name = if real {
            "реальные"
        } else {
            "синтетические"
        };
        let aligned = rows
            .iter()
            .filter(|c| {
                c.area_delta
                    .is_some_and(|d| d.iter().all(|v| v.abs() <= 2. + 1e-9))
            })
            .count();
        let count = rows
            .iter()
            .filter(|c| c.quality.is_some_and(|q| q.clipped.contains(&true)))
            .count();
        println!(
            "| {name} | {} | {} | {} |",
            rows.len(),
            if options.auto_area {
                aligned.to_string()
            } else {
                "–".into()
            },
            if matches!(options.algorithm, Algorithm::Trace) {
                count.to_string()
            } else {
                "–".into()
            }
        );
    }
    guide::table(&cases);
    values::table(&cases);
    if options.settings.output == unplot::OutputMode::Envelope {
        envelope::table(&cases);
    }
    output::tables(&cases, options.settings.output);
    if let Some(preset) = preset {
        settings::table(&cases, preset);
    }
    if let Some(path) = compare {
        report::compare(&cases, &path, options.guided, worst, overlay.as_deref())
            .with_context(|| format!("Не удалось сравнить с {}", path.display()))?;
    }
    if let Some(path) = csv {
        write_csv(&path, &cases)
            .with_context(|| format!("Не удалось записать CSV {}", path.display()))?;
    }
    report::worst(&cases, worst, overlay.as_deref())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Ошибка: {err:#}");
            ExitCode::FAILURE
        }
    }
}
