use super::{Case, display, metrics::quantile, truth::Point};
use std::collections::BTreeMap;
use unplot::{Frame, Output};

#[derive(Default)]
pub(super) struct BandStats {
    low: Vec<f64>,
    high: Vec<f64>,
    widths: Vec<f64>,
    columns: usize,
    inside: f64,
    length: f64,
}

type Bounds = BTreeMap<i64, [f64; 2]>;

/// Clip each reference segment to the pixel cells of the actual sampling lattice.
pub(super) fn measure(
    output: &Output,
    fallback: &Frame,
    truth: &[Vec<Point>],
    tolerance: f64,
    width: f64,
) -> BandStats {
    let frame = output.column_frame.as_ref().unwrap_or(fallback);
    let mut measured = Bounds::new();
    let mut stats = BandStats::default();
    for [low, high] in output.parts.as_chunks::<2>().0 {
        for (&a, &b) in low.iter().zip(high) {
            let [s, lo] = frame.to_axes(a);
            let hi = frame.to_axes(b)[1];
            measured.insert(s.round() as i64, [lo, hi]);
            stats.widths.push(hi - lo);
        }
    }
    let mut reference = Bounds::new();
    for w in truth.iter().flat_map(|p| p.windows(2)) {
        let [a, b] = [w[0], w[1]].map(|p| frame.to_axes(p));
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let column = |x: f64| (x + 0.5).floor() as i64;
        for k in column(a[0].min(b[0]))..=column(a[0].max(b[0])) {
            let (u, v) = if dx == 0. {
                (0., 1.)
            } else {
                let t = [k as f64 - 0.5, k as f64 + 0.5].map(|x| ((x - a[0]) / dx).clamp(0., 1.));
                (t[0].min(t[1]), t[0].max(t[1]))
            };
            if u >= v {
                continue;
            }
            let [c, d] = [u, v].map(|t| a[1] + t * dy);
            let (lo, hi) = (c.min(d), c.max(d));
            let span = reference.entry(k).or_insert([lo, hi]);
            span[0] = span[0].min(lo);
            span[1] = span[1].max(hi);
            let length = (v - u) * dx.hypot(dy);
            stats.length += length;
            if let Some([bottom, top]) = measured.get(&k) {
                let (min, max) = (bottom - 1. - tolerance, top + 1. + tolerance);
                let share = if hi > lo {
                    (hi.min(max) - lo.max(min)).max(0.) / (hi - lo)
                } else {
                    f64::from(lo >= min && hi <= max)
                };
                stats.inside += length * share;
            }
        }
    }
    stats.columns = reference.len();
    // Ink of a steep stroke reaches neighboring columns, so a bound may take the extreme
    // of the reference within that reach but no further.
    let reach = (width / 2. + 0.5).ceil() as i64;
    for (&k, &[lo, hi]) in &reference {
        if let Some(q) = measured.get(&k) {
            let near = reference.range(k - reach..=k + reach).map(|(_, r)| r);
            let (low, high) = near.fold((lo, hi), |(l, h), r| (l.min(r[0]), h.max(r[1])));
            stats.low.push((low - q[0]).max(q[0] - lo).max(0.));
            stats.high.push((q[1] - high).max(hi - q[1]).max(0.));
        }
    }
    stats
}

pub(super) fn table(cases: &[Case]) {
    println!(
        "\nОгибающая\n| Группа | N | Общих столбцов / эталонных | Низ, медиана / p95, px | Верх, медиана / p95, px | Внутри, % длины | Медиана ширины, px |\n|---|---:|---:|---|---|---:|---:|"
    );
    for family in ["noisy", "smooth"] {
        let group: Vec<_> = cases
            .iter()
            .filter(|c| !c.real && c.family == family)
            .collect();
        if group.is_empty() {
            continue;
        }
        let mut values = [Vec::new(), Vec::new(), Vec::new()];
        let (mut cols, mut inside, mut len) = (0, 0., 0.);
        for c in &group {
            let b = &c.band;
            for (dst, src) in values.iter_mut().zip([&b.low, &b.high, &b.widths]) {
                dst.extend_from_slice(src);
            }
            cols += b.columns;
            inside += b.inside;
            len += b.length;
        }
        for v in &mut values {
            v.sort_unstable_by(f64::total_cmp);
        }
        let errors = |v: &[f64]| {
            format!(
                "{} / {}",
                display(quantile(v, 0.5)),
                display(quantile(v, 0.95))
            )
        };
        println!(
            "| {family} | {} | {} / {cols} | {} | {} | {} | {} |",
            group.len(),
            values[0].len(),
            errors(&values[0]),
            errors(&values[1]),
            display((len > 0.).then(|| 100. * inside / len)),
            display(quantile(&values[2], 0.5))
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    #[test]
    fn cell_extrema_include_intersections_and_missing_cells_reduce_coverage() -> Result<()> {
        let f = Frame::new([0., 0.], [1., 0.], [0., 1.])?;
        let mut out = unplot::build_output(&[], &[], 1., &f, unplot::OutputMode::Columns)?;
        out.parts = vec![vec![[0., 0.]], vec![[0., 1.]]];
        let b = measure(&out, &f, &[vec![[-0.5, 0.], [1.5, 2.]]], 0., 0.);
        assert_eq!((b.columns, b.low, b.high), (2, vec![0.], vec![0.]));
        assert!((b.inside / b.length - 0.5).abs() < 1e-10);
        Ok(())
    }
}
