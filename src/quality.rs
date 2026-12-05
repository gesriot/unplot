use crate::output::{fills_index, on_fill};
use crate::{Frame, profile::Run};
use rstar::{PointDistance, primitives::Line};
type Point = [f64; 2];

/// Image evidence for the original traced path. Fractions are between zero and one.
#[derive(Debug, Default, Clone, Copy)]
#[non_exhaustive]
pub struct TraceQuality {
    pub coverage: f64,
    pub hit: f64,
    pub parts: usize,
    pub fills: usize,
    pub filled_length: f64,
    pub length: f64,
}

impl TraceQuality {
    /// Whether the visible ink and the observed part of the path disagree.
    pub fn doubtful(&self) -> bool {
        const WEAK_COVERAGE: f64 = 0.90; // Unclaimed ink matters if observed edges also miss the mask.
        const CLEAN_HIT: f64 = 0.985;
        const FILL_COVERAGE: f64 = 0.95; // Reconstruction and unexplained ink together reduce confidence.
        const FILL_SHARE: f64 = 0.10;
        const MIN_COVERAGE: f64 = 0.45;
        const MIN_HIT: f64 = 0.50;
        const MAX_FILL_SHARE: f64 = 0.90;
        self.coverage < WEAK_COVERAGE && self.hit < CLEAN_HIT
            || self.coverage < FILL_COVERAGE && self.filled_length > FILL_SHARE * self.length
            || self.coverage < MIN_COVERAGE
            || self.hit < MIN_HIT
            || self.filled_length > MAX_FILL_SHARE * self.length
    }
}

/// Inclusive ranges [column, first row, last row] in the sampling frame.
#[derive(Debug, Default)]
pub struct MaskRuns {
    pub ink: Vec<[i64; 3]>,
    pub missed: Vec<[i64; 3]>,
}

// Retain the observed runs after suppressing guides and before painting gaps.
pub(crate) fn mask(columns: &[Vec<Run>]) -> Vec<Vec<(i64, i64)>> {
    let bounds = |r: &Run| (r.start.ceil() as i64, r.end.floor() as i64);
    columns
        .iter()
        .map(|c| c.iter().map(bounds).collect())
        .collect()
}

pub(crate) fn measure(
    mask: &[Vec<(i64, i64)>],
    first: i64,
    frame: &Frame,
    parts: &[Vec<Point>],
    filled: &[[Point; 2]],
) -> (TraceQuality, MaskRuns) {
    let fills = fills_index(filled);
    let mut nearby = vec![Vec::new(); mask.len()];
    let (mut length, mut observed, mut hits) = (0., 0., 0.);
    for part in parts {
        for (&a, &b) in part.iter().zip(part.iter().skip(1).chain(part.last())) {
            let [p, q] = [a, b].map(|v| frame.to_axes(v));
            let lo = ((p[0].min(q[0]) - 1.5).ceil() as i64 - first).max(0) as usize;
            let end = ((p[0].max(q[0]) + 1.5).floor() as i64 - first + 1).max(0) as usize;
            for bin in nearby.iter_mut().take(end).skip(lo) {
                bin.push(Line::new(p, q));
            }
            let d = (b[0] - a[0]).hypot(b[1] - a[1]);
            length += d;
            let n = (2. * d).ceil() as usize;
            for k in 0..n {
                let u = (k as f64 + 0.5) / n as f64;
                let pt = [p[0] + u * (q[0] - p[0]), p[1] + u * (q[1] - p[1])];
                if on_fill(&fills, frame.to_pixel(pt)) {
                    continue;
                }
                let x = pt[0].round() as i64 - first;
                let y = pt[1].round() as i64;
                let step = d / n as f64;
                observed += step;
                if mask
                    .get(x as usize)
                    .is_some_and(|c| c.iter().any(|&(lo, hi)| lo <= y && y <= hi))
                {
                    hits += step;
                }
            }
        }
    }
    let mut runs = MaskRuns::default();
    let (mut near, mut pixels) = (0usize, 0usize);
    for (i, col) in mask.iter().enumerate() {
        let x = (first + i as i64) as f64;
        for &(lo, hi) in col {
            if lo > hi {
                continue;
            }
            let column = first + i as i64;
            runs.ink.push([column, lo, hi]);
            pixels += (hi - lo + 1) as usize;
            let mut start = lo;
            for y in lo..=hi {
                if nearby[i]
                    .iter()
                    .any(|line| line.distance_2(&[x, y as f64]) <= 2.25)
                {
                    near += 1;
                    if start < y {
                        runs.missed.push([column, start, y - 1]);
                    }
                    start = y + 1;
                }
            }
            if start <= hi {
                runs.missed.push([column, start, hi]);
            }
        }
    }
    let coverage = near as f64 / pixels.max(1) as f64;
    let hit = if observed > 0. { hits / observed } else { 0. };
    let filled_length = filled
        .iter()
        .map(|[a, b]| (a[0] - b[0]).hypot(a[1] - b[1]))
        .sum();
    (
        TraceQuality {
            coverage,
            hit,
            parts: parts.len(),
            fills: filled.len(),
            filled_length,
            length,
        },
        runs,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RgbImage, TraceParams, trace};
    use anyhow::Result;
    use image::Rgb;

    fn measured(paint: impl Fn(u32, u32) -> bool) -> Result<TraceQuality> {
        let blue = [18, 52, 191];
        let image = RgbImage::from_fn(128, 80, |x, y| {
            Rgb(if paint(x, y) { blue } else { [255; 3] })
        });
        let area = [[0., 0.], [128., 0.], [128., 80.], [0., 80.]];
        let frame = Frame::new(area[3], area[2], area[0])?;
        Ok(trace(
            &image,
            &frame,
            &area,
            &TraceParams {
                line_color: Some(blue),
                ..Default::default()
            },
        )?
        .quality)
    }

    #[test]
    fn missed_pixels_are_the_complement_of_coverage_in_the_sampling_frame() -> Result<()> {
        let frame = Frame::new([6., 12.], [106., 18.], [3., 62.])?;
        let path = vec![frame.to_pixel([0., 2.]), frame.to_pixel([3., 2.])];
        let mask = vec![vec![(0, 6)]; 4];
        let (q, runs) = measure(&mask, 0, &frame, &[path], &[]);
        let count = |rows: &[[i64; 3]]| rows.iter().map(|r| r[2] - r[1] + 1).sum::<i64>();
        assert_eq!((count(&runs.missed), count(&runs.ink)), (16, 28));
        assert!((1. - q.coverage - 16. / 28.).abs() < 1e-12);
        Ok(())
    }

    #[test]
    fn clean_stroke_and_a_separate_patch_share_the_ink_mask() -> Result<()> {
        let clean = measured(|_, y| y == 34)?;
        assert!(clean.coverage >= 0.99 && clean.hit >= 0.99 && !clean.doubtful());
        assert_eq!((clean.parts, clean.fills, clean.filled_length), (1, 0, 0.));
        let spot = measured(|x, y| y == 34 || (49..=62).contains(&x) && (52..=65).contains(&y))?;
        assert!(spot.coverage < clean.coverage - 0.25 && spot.hit >= 0.99);
        Ok(())
    }

    #[test]
    fn hint_on_a_dotted_grid_without_a_curve_is_doubtful() -> Result<()> {
        let q = measured(|x, y| (x % 20 == 5 && y % 5 == 0) || (y % 20 == 5 && x % 5 == 0))?;
        assert!(q.doubtful());
        Ok(())
    }
}
