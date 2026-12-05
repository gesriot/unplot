use super::{metrics, truth::Truth};
use anyhow::{Result, ensure};
use std::path::Path;
use unplot::{Frame, Guide};

pub(super) fn clicks(truth: &Truth, name: &Path, width: f64, shift: f64) -> Result<Guide> {
    let mut random = super::truth::uniform(name)?;
    let mut total = 0.;
    let mut segments = Vec::new();
    for e in truth.curve.iter().flat_map(|p| p.windows(2)) {
        let length = (e[0][0] - e[1][0]).hypot(e[0][1] - e[1][1]);
        if length > 0. {
            segments.push((total, total + length, e));
            total += length;
        }
    }
    ensure!(total > 0., "Для направляющей нужна кривая ненулевой длины");
    let n = 6 + (random() * 7.) as usize;
    let mut points = Vec::new();
    for i in 0..n {
        let s = total * (i as f64 / (n - 1) as f64);
        let k = segments.partition_point(|(_, end, _)| *end < s);
        let (start, end, e) = segments[k];
        let d = 3. + random() * (shift - 3.);
        let (sin, cos) = (random() * std::f64::consts::TAU).sin_cos();
        let u = (s - start) / (end - start);
        points.push([
            e[0][0] + (e[1][0] - e[0][0]) * u + d * cos,
            e[0][1] + (e[1][1] - e[0][1]) * u + d * sin,
        ]);
    }
    Ok(Guide { points, width })
}

// Reference length that even a pixel on the band edge cannot cover.
pub(super) fn outside(g: &Guide, t: &Truth, frame: &Frame) -> Result<f64> {
    let diagonal = f64::from(t.size[0]).hypot(f64::from(t.size[1]));
    let path = g.centerline(frame, [-diagonal, diagonal])?;
    let index = metrics::segment_index(&[path]);
    let radius2 = (g.width + 1. + t.tolerance).powi(2);
    let (mut outside, mut n) = (0_u64, 0_u64);
    metrics::walk(&t.curve, |p| {
        n += 1;
        outside += u64::from(
            index
                .locate_within_distance(frame.to_axes(p), radius2)
                .next()
                .is_none(),
        );
    });
    Ok(100. * outside as f64 / n as f64)
}

pub(super) fn table(cases: &[super::Case]) {
    use std::collections::BTreeMap;
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for c in cases {
        groups
            .entry(c.path.parent().unwrap_or(Path::new(".")))
            .or_default()
            .push(c);
    }
    println!("\nРешённые картинки и переходы");
    println!(
        "| Набор | N | Решено | Решено, % | Полнота, % | Ложные, % | Медиана, px | p95, px | Совпало переходов | Эталонных переходов | Время, мс |"
    );
    println!("|---|{}", "---:|".repeat(10));
    for (dir, rows) in groups {
        let n = rows.len();
        let solved = rows
            .iter()
            .filter(|c| {
                let m = &c.metrics;
                m.samples > 0
                    && m.found_samples > 0
                    && 100 * m.covered >= 99 * m.samples
                    && 200 * m.false_samples <= m.found_samples
            })
            .count();
        let s = super::summarize(rows.iter().copied()).values;
        let matched: usize = rows.iter().map(|c| c.transitions.offsets.len()).sum();
        let reference: usize = rows.iter().map(|c| c.transitions.reference).sum();
        println!(
            "| {} | {n} | {solved} | {:.2} | {} | {} | {} | {} | {matched} | {reference} | {} |",
            dir.display(),
            100. * solved as f64 / n as f64,
            super::display(s[3]),
            super::display(s[4]),
            super::display(s[0]),
            super::display(s[1]),
            super::display(s[5])
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paired_clicks_follow_visible_arclength_and_keep_their_direction() -> Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("bench/hard/0007.json");
        let mut t = Truth::read(&path)?;
        t.curve = vec![vec![[0., 0.], [40., 0.]], vec![[90., 0.], [90., 60.]]];
        let a = clicks(&t, &path, 4., 5.)?;
        let b = clicks(&t, &path, 12., 10.)?;
        assert_eq!(b.points, clicks(&t, &path, 16., 10.)?.points);
        assert!((6..=12).contains(&a.points.len()));
        for (i, (p, q)) in a.points.iter().zip(b.points).enumerate() {
            let s = 100. * i as f64 / (a.points.len() - 1) as f64;
            let [x, y] = if s <= 40. { [s, 0.] } else { [90., s - 40.] };
            let small = (p[0] - x).hypot(p[1] - y);
            let large = (q[0] - x).hypot(q[1] - y);
            assert!((3.0..=5.).contains(&small) && (3.0..=10.).contains(&large));
            assert!(((p[0] - x) * (q[1] - y) - (p[1] - y) * (q[0] - x)).abs() < 1e-8);
            assert!((large - 3. - (small - 3.) * 3.5).abs() < 1e-8);
        }
        Ok(())
    }
}
