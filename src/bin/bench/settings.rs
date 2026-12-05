use super::{Case, display, output, summarize};
use anyhow::{Context, Result, bail};
use unplot::{Preset, Settings};

const PRESETS: [(Preset, &str, &str); 6] = [
    (Preset::Auto, "auto", "Авто"),
    (Preset::Smooth, "smooth", "Плавная кривая"),
    (Preset::Steps, "steps", "Ступенчатый"),
    (Preset::Noisy, "noisy", "Шумный сигнал"),
    (Preset::Dashed, "dashed", "Пунктир"),
    (Preset::Scan, "scan", "Сжатый JPEG / скан"),
];

pub(super) fn parse(name: &str) -> Result<Preset> {
    PRESETS
        .iter()
        .find(|(_, id, title)| name == *id || name == *title)
        .map(|p| p.0)
        .with_context(|| format!("Неизвестный пресет: {name}"))
}

pub(super) fn set(s: &mut Settings, key: &str, v: &str) -> Result<()> {
    let number = || {
        v.parse::<f64>()
            .with_context(|| format!("Не число для {key}: {v}"))
    };
    match key {
        "color_tolerance" => s.params.color_tolerance = number()? as f32,
        "weak_threshold" => s.params.weak_threshold = number()? as f32,
        "strong_threshold" => s.params.strong_threshold = number()? as f32,
        "max_gap_px" => s.params.max_gap_px = number()?,
        "max_gap_widths" => s.params.max_gap_widths = number()?,
        "line_width" => s.line_width = if v == "auto" { None } else { Some(number()?) },
        "end_gap_px" => s.end_gap_px = if v == "auto" { None } else { Some(number()?) },
        "speck_radius" => s.speck_radius = number()?,
        "output" => s.output = output::parse(v)?,
        "smooth_window" => s.smooth_window = v.parse().context("Некорректное окно сглаживания")?,
        _ => bail!("Неизвестный параметр: {key}"),
    }
    Ok(())
}

pub(super) fn table(cases: &[Case], selected: Preset) {
    println!(
        "\nПресеты\n| Группа | N | Полнота, % | Ложные, % | p95, px | Совпало различимых | Покрыто вершин | Частей пути |\n|---|---:|---:|---:|---:|---:|---:|---:|"
    );
    for (preset, _, name) in PRESETS {
        if selected != Preset::Auto && preset != selected && preset != Preset::Auto {
            continue;
        }
        let rows: Vec<_> = cases
            .iter()
            .filter(|c| {
                !c.real
                    && match preset {
                        Preset::Smooth => matches!(c.family.as_str(), "smooth" | "monotone"),
                        Preset::Steps => c.family == "step",
                        Preset::Noisy => c.family == "noisy",
                        Preset::Dashed => c.tags.iter().any(|t| t.starts_with("dash-")),
                        Preset::Scan => c.tags.iter().any(|t| {
                            ["blur-", "jpeg-", "noise-"]
                                .iter()
                                .any(|p| t.starts_with(p))
                        }),
                        _ => true,
                    }
            })
            .collect();
        let s = summarize(rows.iter().copied());
        let sums = rows.iter().fold([0; 3], |[j, v, p], c| {
            [
                j + c.transitions.distinct_offsets.len(),
                v + c.transitions.covered_peaks,
                p + c.part_count,
            ]
        });
        println!(
            "| {} | {} | {} | {} | {} | {} | {} | {} |",
            if preset == Preset::Auto {
                "Весь набор"
            } else {
                name
            },
            s.n,
            display(s.values[3]),
            display(s.values[4]),
            display(s.values[1]),
            sums[0],
            sums[1],
            sums[2]
        );
    }
}
