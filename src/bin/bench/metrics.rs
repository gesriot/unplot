use super::truth::Point;
use rstar::{PointDistance, RTree, primitives::Line};

fn segment_index(parts: &[Vec<Point>]) -> RTree<Line<Point>> {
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
    pub(crate) false_points: usize,
    pub(crate) covered: u64,
    pub(crate) samples: u64,
}

pub(crate) fn measure(found: &[Vec<Point>], truth: &[Vec<Point>], tolerance: f64) -> Measurements {
    let reference = segment_index(truth);
    let result = segment_index(found);
    let mut m = Measurements::default();
    for p in found.iter().flatten() {
        let line = reference
            .nearest_neighbor(p)
            .expect("validated truth has at least one point");
        let distance = line.distance_2(p).sqrt();
        m.distances.push(distance);
        m.false_points += usize::from(distance > 2.0 + tolerance);
    }

    let radius2 = (1.0 + tolerance).powi(2);
    let mut sample = |p| {
        m.samples += 1;
        m.covered += u64::from(result.locate_within_distance(p, radius2).next().is_some());
    };
    for part in truth {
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
    fn coverage_spacing_gaps_and_tolerance() {
        let truth = [vec![[0., 0.], [0.1, 0.], [4., 0.]]];
        let same = measure(&truth, &truth, 0.);
        assert_eq!((same.covered, same.samples, same.false_points), (17, 17, 0));
        let shifted = [vec![[0., 2.], [4., 2.]]];
        assert_eq!(measure(&shifted, &truth, 0.).covered, 0);
        assert_eq!(measure(&shifted, &truth, 1.).covered, 17);
        let ends = [vec![[0., 0.]], vec![[4., 0.]]];
        assert_eq!(measure(&ends, &truth, 0.).covered, 10);
        assert_eq!(measure(&[], &truth, 0.).covered, 0);
        assert_eq!(measure(&[vec![[0., 2.5]]], &truth, 0.5).false_points, 0);
    }
}
