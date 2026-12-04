// All lengths are measured in pixels along the unperturbed reference axes.
use super::{metrics::quantile, truth::Point};
use rstar::{RTree, primitives::Line};

#[derive(Default)]
pub(super) struct Transitions {
    pub reference: usize,
    pub detected: usize,
    pub offsets: Vec<f64>,
    pub levels: Vec<f64>,
    pub peaks: usize,
    pub covered_peaks: usize,
}

struct Jump {
    x: f64,
    lo: f64,
    hi: f64,
}

fn found_jumps(part: &[Point], height: f64, span: f64) -> Vec<Jump> {
    let mut candidates = Vec::new();
    for (i, &a) in part.iter().enumerate() {
        let (mut left, mut right, mut moment) = (a[0], a[0], 0.);
        for (j, pair) in part[i..].windows(2).enumerate() {
            let [p, q] = [pair[0], pair[1]];
            let dy = q[1] - p[1];
            left = left.min(q[0]);
            right = right.max(q[0]);
            if right - left > span || dy == 0. || dy * (p[1] - a[1]) < 0. {
                break;
            }
            moment += dy * (p[0] + q[0]) / 2.;
            let rise = q[1] - a[1];
            if rise.abs() >= height {
                candidates.push((
                    rise.abs(),
                    i,
                    i + j + 1,
                    Jump {
                        x: moment / rise,
                        lo: a[1].min(q[1]),
                        hi: a[1].max(q[1]),
                    },
                ));
            }
        }
    }
    candidates.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut used = vec![false; part.len()];
    let mut result = Vec::new();
    for (_, i, j, jump) in candidates {
        if !used[i..j].contains(&true) {
            used[i..j].fill(true);
            result.push(jump);
        }
    }
    result
}

pub(super) fn measure(
    family: &str,
    truth: &[Vec<Point>],
    found: &[Vec<Point>],
    frame: &unplot::Frame,
    width: f64,
    tolerance: f64,
) -> Transitions {
    let mut stats = Transitions::default();
    let height = (2. * width).max(3.);
    if family == "spiky" {
        let index = super::metrics::segment_index(found);
        for triple in truth.iter().flat_map(|p| p.windows(3)) {
            let [a, b, c] = [triple[0], triple[1], triple[2]].map(|p| frame.to_axes(p)[1]);
            if (b - a) * (b - c) > 0. && (b - a).abs().min((b - c).abs()) >= height {
                stats.peaks += 1;
                stats.covered_peaks += usize::from(
                    index
                        .locate_within_distance(triple[1], (1. + tolerance).powi(2))
                        .next()
                        .is_some(),
                );
            }
        }
        return stats;
    }
    if family != "step" {
        return stats;
    }
    let projected: Vec<Vec<_>> = found
        .iter()
        .map(|part| part.iter().map(|&p| frame.to_axes(p)).collect())
        .collect();
    let jumps: Vec<_> = projected
        .iter()
        .flat_map(|part| found_jumps(part, height, width.max(1.5)))
        .collect();
    stats.detected = jumps.len();
    let lines = super::metrics::segment_index(&projected);
    let mut pairs = Vec::new();
    for pair in truth.iter().flat_map(|p| p.windows(2)) {
        let [a, b] = [pair[0], pair[1]].map(|p| frame.to_axes(p));
        let (lo, hi) = (a[1].min(b[1]), a[1].max(b[1]));
        if (a[0] - b[0]).abs() < 0.01 && hi - lo >= height {
            for (j, jump) in jumps.iter().enumerate() {
                let dx = (jump.x - (a[0] + b[0]) / 2.).abs();
                if dx <= 1. + tolerance && hi.min(jump.hi) - lo.max(jump.lo) >= 0.8 * (hi - lo) {
                    pairs.push((dx, stats.reference, j));
                }
            }
            stats.reference += 1;
        } else if hi - lo < 0.01 {
            let y = (a[1] + b[1]) / 2.;
            let mut x = a[0].min(b[0]) + width + 1.;
            while x <= a[0].max(b[0]) - width - 1. {
                if let Some(err) = level_error(&lines, x, y) {
                    stats.levels.push(err);
                }
                x += 1.;
            }
        }
    }
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut used_ref = vec![false; stats.reference];
    let mut used_found = vec![false; jumps.len()];
    for (dx, i, j) in pairs {
        if !used_ref[i] && !used_found[j] {
            used_ref[i] = true;
            used_found[j] = true;
            stats.offsets.push(dx);
        }
    }
    stats
}

fn level_error(lines: &RTree<Line<Point>>, x: f64, y: f64) -> Option<f64> {
    let slice = rstar::AABB::from_corners([x, f64::MIN], [x, f64::MAX]);
    lines
        .locate_in_envelope_intersecting(&slice)
        .map(|l| {
            let (a, b) = (l.from, l.to);
            if a[0] == b[0] {
                return (y - y.clamp(a[1].min(b[1]), a[1].max(b[1]))).abs();
            }
            (a[1] + (b[1] - a[1]) * (x - a[0]) / (b[0] - a[0]) - y).abs()
        })
        .min_by(f64::total_cmp)
}

pub(super) fn row<'a>(name: &str, group: impl Iterator<Item = &'a super::Case>) {
    let mut s = Transitions::default();
    for c in group {
        let t = &c.transitions;
        s.reference += t.reference;
        s.detected += t.detected;
        s.offsets.extend_from_slice(&t.offsets);
        s.levels.extend_from_slice(&t.levels);
        s.peaks += t.peaks;
        s.covered_peaks += t.covered_peaks;
    }
    s.offsets.sort_unstable_by(f64::total_cmp);
    s.levels.sort_unstable_by(f64::total_cmp);
    let percent = |n: usize, d: usize| (d > 0).then(|| 100. * n as f64 / d as f64);
    print!("| {name} | {} | {} |", s.reference, s.detected);
    for value in [
        percent(s.offsets.len(), s.reference),
        percent(s.detected - s.offsets.len(), s.detected),
        quantile(&s.offsets, 0.5),
        quantile(&s.offsets, 0.95),
        quantile(&s.levels, 0.5),
    ] {
        print!(" {} |", super::display(value));
    }
    println!(
        " {} | {} |",
        s.peaks,
        super::display(percent(s.covered_peaks, s.peaks))
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_transition_rotated_and_duplicate() -> anyhow::Result<()> {
        let f = unplot::Frame::new([2., 3.], [12., 5.], [0., 13.])?;
        let project = |ps: &[Point]| vec![ps.iter().map(|&p| f.to_pixel(p)).collect()];
        let truth = project(&[[0., 0.], [5., 0.], [5., 10.], [15., 10.]]);
        let path = project(&[
            [0., 0.],
            [5., 0.],
            [5.25, 5.],
            [5.5, 10.],
            [5.5, 0.],
            [5.5, 10.],
            [15., 10.],
        ]);
        let m = measure("step", &truth, &path, &f, 1., 0.);
        assert_eq!((m.reference, m.detected, m.offsets.len()), (1, 3, 1));
        assert!((m.offsets[0] - 0.25).abs() < 1e-8);
        assert!(m.levels.iter().all(|v| *v < 1e-8));
        let peak = project(&[[0., 0.], [1., 20.], [2., 0.]]);
        let m = measure("spiky", &peak, &peak, &f, 1., 0.);
        assert_eq!((m.peaks, m.covered_peaks), (1, 1));
        Ok(())
    }
}
