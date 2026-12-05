use super::truth::{Dash, Point};
use rstar::{PointDistance, RTree, primitives::Line};

pub(super) fn segment_index(parts: &[Vec<Point>]) -> RTree<Line<Point>> {
    let mut lines = Vec::new();
    for part in parts {
        if let [p] = part.as_slice() {
            lines.push(Line::new(*p, *p));
        }
        lines.extend(part.windows(2).map(|pair| Line::new(pair[0], pair[1])));
    }
    RTree::bulk_load(lines)
}

#[derive(Default)]
pub(crate) struct Measurements {
    pub(crate) distances: Vec<f64>,
    pub(crate) along_path: Vec<f64>,
    pub(crate) gap: GapLengths,
    pub(crate) covered: u64,
    pub(crate) samples: u64,
    pub(crate) false_samples: u64,
    pub(crate) found_samples: u64,
}

#[derive(Default)]
pub(crate) struct GapLengths {
    pub(crate) filled: f64,
    pub(crate) false_fill: f64,
    pub(crate) omitted: f64,
    pub(crate) covered: f64,
}

// Midpoint quadrature with weights in final image pixels, including fractional ends.
fn lengths(a: Point, b: Point, index: &RTree<Line<Point>>, radius2: f64) -> (f64, f64) {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let length = dx.hypot(dy);
    let n = (4. * length).ceil().max(1.) as usize;
    let near = (0..n)
        .filter(|i| {
            let t = (*i as f64 + 0.5) / n as f64;
            index
                .locate_within_distance([a[0] + dx * t, a[1] + dy * t], radius2)
                .next()
                .is_some()
        })
        .count();
    (length, length * (near as f64 / n as f64))
}

/// Visit both ends of each part and points every 0.25 px along it.
pub(super) fn walk(parts: &[Vec<Point>], mut sample: impl FnMut(Point)) {
    for part in parts {
        sample(part[0]);
        let mut walked = 0.0;
        let mut next = 0.25;
        for pair in part.windows(2) {
            let [x, y] = pair[0];
            let dx = pair[1][0] - x;
            let dy = pair[1][1] - y;
            let length = dx.hypot(dy);
            let end = walked + length;
            while next < end {
                let t = (next - walked) / length;
                sample([x + dx * t, y + dy * t]);
                next += 0.25;
            }
            walked = end;
        }
        if walked > 0.0 {
            sample(part[part.len() - 1]);
        }
    }
}

pub(crate) fn measure(
    found: &[Vec<Point>],
    truth: &[Vec<Point>],
    tolerance: f64,
    fills: &[[Point; 2]],
    dash: Option<&Dash>,
) -> Measurements {
    let reference = segment_index(truth);
    let result = segment_index(found);
    let mut m = Measurements::default();
    for p in found.iter().flatten() {
        let line = reference
            .nearest_neighbor(p)
            .expect("validated truth has at least one point");
        m.distances.push(line.distance_2(p).sqrt());
    }
    // Counted along the found lines, so that a long false vertical run weighs by its length.
    let far2 = (2.0 + tolerance).powi(2);
    walk(found, |p| {
        // A fixed spacing complements the historic quantile over output vertices.
        if m.found_samples.is_multiple_of(4) {
            m.along_path.push(
                reference
                    .nearest_neighbor(&p)
                    .expect("validated truth has at least one point")
                    .distance_2(&p)
                    .sqrt(),
            );
        }
        m.found_samples += 1;
        m.false_samples += u64::from(reference.locate_within_distance(p, far2).next().is_none());
    });
    let radius2 = (1.0 + tolerance).powi(2);
    walk(truth, |p| {
        m.samples += 1;
        m.covered += u64::from(result.locate_within_distance(p, radius2).next().is_some());
    });
    for &[a, b] in fills {
        let (length, near) = lengths(a, b, &reference, far2);
        m.gap.filled += length;
        m.gap.false_fill += length - near;
    }
    if let Some(dash) = dash {
        for part in truth {
            let mut phase = 0;
            let mut left = dash.lengths[0];
            for pair in part.windows(2) {
                let [a, b] = [pair[0], pair[1]];
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let span = (dx / dash.scale[0]).hypot(dy / dash.scale[1]);
                let at = |s| [a[0] + dx * s / span, a[1] + dy * s / span];
                let mut pos = 0.;
                while pos < span {
                    let step = left.min(span - pos);
                    if phase % 2 == 1 {
                        let (total, near) = lengths(at(pos), at(pos + step), &result, radius2);
                        m.gap.omitted += total;
                        m.gap.covered += near;
                    }
                    pos += step;
                    left -= step;
                    if left <= 1e-10 {
                        phase = (phase + 1) % dash.lengths.len();
                        left = dash.lengths[phase];
                    }
                }
            }
        }
    }
    m
}

pub(crate) fn quantile(sorted: &[f64], q: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let pos = q * (sorted.len() - 1) as f64;
    let lo = sorted[pos.floor() as usize];
    Some(lo + (sorted[pos.ceil() as usize] - lo) * pos.fract())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distance_to_segment_and_endpoints() {
        let index = segment_index(&[vec![[1., 1.], [4., 1.]]]);
        for (point, squared) in [([2., 3.], 4.), ([0., 0.], 2.), ([5., 2.], 2.)] {
            assert_eq!(
                index
                    .nearest_neighbor(&point)
                    .expect("test index has a segment")
                    .distance_2(&point),
                squared
            );
        }
    }

    #[test]
    fn dash_phase_turns_with_the_curve_and_resets_at_a_break() {
        let part = vec![[0., 0.], [2., 0.], [2., 3.]];
        let second = vec![[10., 0.], [12., 0.]];
        let dash = Dash {
            lengths: vec![2., 1.],
            scale: [0.5, 1.],
        };
        // The first edge spans four source pixels. The two gaps on this
        // L-shaped part measure 0.5 and 1 final pixels. The next part restarts.
        let truth = [part, second];
        let fills = [[[0., 0.], [2., 0.]], [[0., 10.], [3., 10.]]];
        let m = measure(&truth, &truth, 0., &fills, Some(&dash));
        assert_eq!((m.gap.omitted, m.gap.covered), (2., 2.));
        assert_eq!((m.gap.filled, m.gap.false_fill), (5., 3.));
        let m = measure(&[], &truth, 0., &[], Some(&dash));
        assert_eq!((m.gap.omitted, m.gap.covered), (2., 0.));
    }

    #[test]
    fn coverage_spacing_gaps_and_tolerance() {
        let measure = |found: &[Vec<Point>], truth: &[Vec<Point>], tolerance| {
            super::measure(found, truth, tolerance, &[], None)
        };
        let truth = [vec![[0., 0.], [0.1, 0.], [4., 0.]]];
        let same = measure(&truth, &truth, 0.);
        assert_eq!(
            (
                same.covered,
                same.samples,
                same.false_samples,
                same.found_samples
            ),
            (17, 17, 0, 17)
        );
        let shifted = [vec![[0., 2.], [4., 2.]]];
        assert_eq!(measure(&shifted, &truth, 0.).covered, 0);
        assert_eq!(measure(&shifted, &truth, 1.).covered, 17);
        let ends = [vec![[0., 0.]], vec![[4., 0.]]];
        assert_eq!(measure(&ends, &truth, 0.).covered, 10);
        assert_eq!(measure(&[], &truth, 0.).covered, 0);
        assert_eq!(measure(&[vec![[0., 2.5]]], &truth, 0.5).false_samples, 0);
        // A false vertical run of 8 px from the line: 25 samples, of which 2 px are near it.
        let spike = measure(&[vec![[2., 0.], [2., 8.]]], &truth, 0.);
        assert_eq!((spike.false_samples, spike.found_samples), (24, 33));
    }
}
