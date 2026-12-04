mod metrics;
mod report;
mod truth;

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
const COLUMNS: [&str; 6] = [
    "Медиана, px",
    "p95, px",
    "Макс., px",
    "Полнота ≤ 1 px, %",
    "Ложные > 2 px, %",
    "Время, мс",
];

struct Case {
    path: PathBuf,
    family: String,
    tags: Vec<String>,
    real: bool,
    width: f64,
    color: [u8; 3],
    used_color: [u8; 3],
    part_count: usize,
    area: [truth::Point; 4],
    overlay_parts: Vec<Vec<truth::Point>>,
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
struct Options {
    algorithm: Algorithm,
    color: Color,
    jitter: f64,
    grow: f64,
    overlays: bool,
}

fn run_case(path: PathBuf, real: bool, options: Options) -> Result<Case> {
    let truth = Truth::read(&path)?;
    let image_path = path.with_file_name(&truth.image);
    let image = unplot::load(&image_path)?;
    ensure!(
        [image.width(), image.height()] == truth.size,
        "Размер {} не совпадает с эталоном",
        image_path.display()
    );
    let (frame, area) = truth.placement(&path, options.jitter, options.grow)?;
    let start = Instant::now();
    let (found, used_color) = match options.algorithm {
        Algorithm::Trace => {
            let params = unplot::TraceParams {
                line_color: match options.color {
                    Color::Truth => Some(truth.line.color),
                    Color::Auto => None,
                },
                ..Default::default()
            };
            let traced = unplot::trace(&image, &frame, &area, &params)?;
            (traced.parts, traced.line_color)
        }
        Algorithm::Baseline => (
            unplot::trace_baseline(&image, &area, truth.line.color),
            truth.line.color,
        ),
    };
    let ms = start.elapsed().as_secs_f64() * 1000.;
    let metrics = measure(&found, &truth.curve, truth.tolerance);
    Ok(Case {
        path,
        family: truth.family,
        tags: truth.tags,
        real,
        width: truth.line.width,
        color: truth.line.color,
        used_color,
        part_count: found.len(),
        area,
        overlay_parts: if options.overlays && !real {
            found
        } else {
            Vec::new()
        },
        metrics,
        ms,
    })
}

fn read_folder(folder: &Path, real: bool, options: Options, cases: &mut Vec<Case>) -> Result<()> {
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

fn table(cases: &[Case]) {
    println!("| Группа | N | {} |", COLUMNS.join(" | "));
    println!("|---|---:|---:|---:|---:|---:|---:|---:|");
    let synthetic = cases.iter().filter(|c| !c.real);
    print_row("все", summarize(synthetic.clone()));
    for family in FAMILIES {
        print_row(
            family,
            summarize(synthetic.clone().filter(|c| c.family == family)),
        );
    }
    print_row(
        "без искажений",
        summarize(synthetic.clone().filter(|c| distortion(c).is_none())),
    );
    for kind in DISTORTIONS {
        print_row(
            kind,
            summarize(synthetic.clone().filter(|c| distortion(c) == Some(kind))),
        );
    }
    for tag in ["sparse", "neutral"] {
        print_row(
            tag,
            summarize(
                synthetic
                    .clone()
                    .filter(|c| c.tags.iter().any(|t| t == tag)),
            ),
        );
    }
    print_row(
        "aa-off",
        summarize(
            synthetic
                .clone()
                .filter(|c| c.tags.iter().any(|t| t == "aa-off")),
        ),
    );
    print_row(
        "сетка темнее",
        summarize(
            synthetic
                .clone()
                .filter(|c| c.tags.iter().any(|t| t == "grid-gray" || t == "grid-dark")),
        ),
    );
    print_row(
        "legend/text",
        summarize(synthetic.filter(|c| c.tags.iter().any(|t| t == "legend" || t == "text"))),
    );
    if cases.iter().any(|c| c.real) {
        print_row("реальные", summarize(cases.iter().filter(|c| c.real)));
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
            .chain(["Цвет трассировки RGB", "Частей"]),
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
        writer.write_record(row)?;
    }
    writer.flush()?;
    Ok(())
}

fn run() -> Result<()> {
    let mut folders = Vec::new();
    let mut csv = None;
    let mut options = Options {
        algorithm: Algorithm::Trace,
        color: Color::Auto,
        jitter: 0.,
        grow: 0.,
        overlays: false,
    };
    let mut worst = 20;
    let mut overlay = None;
    let mut args = env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--csv" {
            ensure!(csv.is_none(), "Параметр --csv указан дважды");
            csv = Some(PathBuf::from(
                args.next().context("После --csv укажите имя файла")?,
            ));
        } else if arg == "--algo" {
            let name = args
                .next()
                .context("После --algo укажите trace или baseline")?;
            options.algorithm = match name.to_str() {
                Some("trace") => Algorithm::Trace,
                Some("baseline") => Algorithm::Baseline,
                _ => bail!("Неизвестный алгоритм: {}", name.to_string_lossy()),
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
        } else if arg == "--help" || arg == "-h" {
            println!(
                "Запуск: bench [ПАПКА...] [--algo trace|baseline] [--csv ФАЙЛ] [--color auto|truth] [--jitter PX] [--grow PX] [--worst N] [--overlay ПАПКА]"
            );
            return Ok(());
        } else if arg.to_string_lossy().starts_with('-') {
            bail!("Неизвестный параметр: {}", arg.to_string_lossy());
        } else {
            folders.push(PathBuf::from(arg));
        }
    }
    if folders.is_empty() {
        folders.push("bench/data".into());
    }
    options.overlays = overlay.is_some() && worst > 0;
    let mut cases = Vec::new();
    for folder in folders {
        read_folder(&folder, false, options, &mut cases)?;
    }
    let real = env::var_os("UNPLOT_REAL_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| "../getdata/dist/truth".into());
    read_folder(&real, true, options, &mut cases)?;
    if let Some(path) = csv {
        write_csv(&path, &cases)
            .with_context(|| format!("Не удалось записать CSV {}", path.display()))?;
    }
    table(&cases);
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
