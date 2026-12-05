use super::{Case, truth::Truth};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
};
use unplot::{Preset, Project, Scale, Settings, ValueFormat};

pub(super) struct Check {
    format: ValueFormat,
    log: bool,
    vertices: usize,
    worst: f64,
    printed: f64,
}

pub(super) fn check(truth: &Truth, project: &Project, expected: [f64; 4]) -> Result<Check> {
    let c = unplot::Calibration::new(project.points, &project.x, &project.y)?;
    let [o, x, y] = project.points.map(|p| c.values(p));
    ensure!(
        [o[0], o[1], x[0], y[1]] == expected,
        "Значения опорных точек не совпали с эталоном"
    );
    let (mut worst, mut printed) = (0.0_f64, 0.0_f64);
    for &p in truth.curve.iter().flatten() {
        let v = c.values(p);
        let q = c.pixel(v)?;
        for ((axis, value), position) in [(&c.x, v[0]), (&c.y, v[1])]
            .into_iter()
            .zip(c.frame.to_axes(p))
        {
            let (format, parsed) = ValueFormat::parse(&axis.text(value)?)?;
            let delta = (axis.position(parsed)? - position).abs();
            ensure!(
                format == axis.format && delta <= 0.01,
                "Текст значения изменил координату на {delta} px"
            );
            printed = printed.max(delta);
        }
        let err = (p[0] - q[0]).hypot(p[1] - q[1]);
        ensure!(err <= 1e-6, "Обратный пересчёт дал ошибку {err} px");
        worst = worst.max(err);
    }
    Ok(Check {
        format: c.x.format,
        log: [project.x.scale, project.y.scale].contains(&Scale::Log),
        vertices: truth.curve.iter().map(Vec::len).sum(),
        worst,
        printed,
    })
}

pub(super) fn table(cases: &[Case]) {
    println!(
        "\nКалибровка\n| Набор | N | Обе линейные | Есть логарифмическая | X число | X время | X дата и время | Вершин | Число, макс. px | Текст, макс. px |\n|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|"
    );
    for real in [false, true] {
        let rows: Vec<_> = cases
            .iter()
            .filter(|c| c.real == real)
            .map(|c| &c.calibration)
            .collect();
        if rows.is_empty() {
            continue;
        }
        let n = rows.len();
        let log = rows.iter().filter(|r| r.log).count();
        let [number, time, date] = [
            ValueFormat::Number,
            ValueFormat::Time,
            ValueFormat::DateTime,
        ]
        .map(|f| rows.iter().filter(|r| r.format == f).count());
        println!(
            "| {} | {n} | {} | {log} | {number} | {time} | {date} | {} | {:.3e} | {:.6} |",
            if real {
                "реальные"
            } else {
                "основной"
            },
            n - log,
            rows.iter().map(|r| r.vertices).sum::<usize>(),
            rows.iter().map(|r| r.worst).fold(0., f64::max),
            rows.iter().map(|r| r.printed).fold(0., f64::max)
        );
    }
}

pub(super) fn save(
    mut project: Project,
    folder: &Path,
    source: &Path,
    preset: Preset,
    settings: Settings,
    guide: Option<&unplot::Guide>,
) -> Result<()> {
    let parent = source.parent().context("Нет папки эталона")?;
    let input = parent.canonicalize()?;
    let group = parent
        .file_name()
        .or_else(|| input.file_name())
        .context("Нет имени набора")?;
    let folder = folder.join(group);
    fs::create_dir_all(&folder)?;
    let dest = folder.canonicalize()?;
    let image = source.with_file_name(&project.image).canonicalize()?;
    ensure!(dest != input, "Для проектов нужна отдельная папка");
    let common = dest
        .ancestors()
        .find(|p| image.starts_with(p))
        .context("Картинка и проект находятся на разных дисках")?;
    let mut relative = PathBuf::new();
    for _ in dest.strip_prefix(common)?.components() {
        relative.push("..");
    }
    project.image = relative.join(image.strip_prefix(common)?);
    project.preset = preset;
    let base = serde_json::to_value(preset.settings())?;
    let fields = serde_json::to_value(settings)?;
    for (k, v) in fields
        .as_object()
        .context("Параметры должны быть объектом")?
    {
        if v != &base[k] {
            project.settings.insert(k.clone(), v.clone());
        }
    }
    project.set_guide(guide)?;
    project.save(
        &dest
            .join(source.file_name().context("Нет имени эталона")?)
            .with_extension("project.json"),
    )?;
    Ok(())
}
