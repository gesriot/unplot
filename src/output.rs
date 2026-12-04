use crate::{Error, Frame, Trace};
use rstar::{PointDistance, RTree, primitives::Line};

type Point = [f64; 2];

/// Pixel tolerance used for automatic polyline simplification.
pub const DEFAULT_TOLERANCE: f64 = 0.16;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OutputMode {
    Columns,
    Simplified(f64),
    Steps,
    Auto,
}

#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct Level {
    pub part: usize,
    /// Endpoints and duration along X, in axis pixels.
    pub start: f64,
    pub end: f64,
    pub duration: f64,
    /// Mean ordinate of observed columns in axis pixels.
    pub value: f64,
}

#[derive(Debug)]
#[non_exhaustive]
pub struct Output {
    /// Resolved mode, including the effective tolerance.
    pub mode: OutputMode,
    pub parts: Vec<Vec<Point>>,
    pub levels: Vec<Level>,
}

pub(crate) fn fills_index(filled: &[[Point; 2]]) -> RTree<Line<Point>> {
    RTree::bulk_load(filled.iter().map(|&[a, b]| Line::new(a, b)).collect())
}

pub(crate) fn on_fill(fills: &RTree<Line<Point>>, point: Point) -> bool {
    fills.size() > 0 && fills.locate_within_distance(point, 1e-12).next().is_some()
}

// Iterative Douglas–Peucker between retained anchors, using endpoint-clamped distances.
fn corners(p: &[Point], tolerance: f64, protect: bool) -> Vec<usize> {
    if p.is_empty() {
        return Vec::new();
    }
    let mut keep = vec![false; p.len()];
    keep[0] = true;
    keep[p.len() - 1] = true;
    if protect {
        for (i, e) in p.windows(2).enumerate() {
            let dy = (e[1][1] - e[0][1]).abs();
            if dy > tolerance && (e[1][0] - e[0][0]).abs() <= 0.01 * dy {
                keep[i..=i + 1].fill(true);
            }
        }
        // A reversal exceeding tolerance fixes the actual extreme, including broad peaks.
        let (mut extreme, mut sign) = (0, 1.);
        for (i, q) in p.iter().enumerate().skip(1) {
            let change = sign * (q[1] - p[extreme][1]);
            if change >= 0. {
                extreme = i;
            } else if change < -tolerance {
                keep[extreme] = true;
                sign = -sign;
                extreme = i;
            }
        }
    }
    let anchors: Vec<_> = (0..p.len()).filter(|&i| keep[i]).collect();
    let mut stack: Vec<_> = anchors.windows(2).map(|w| (w[0], w[1])).collect();
    while let Some((a, b)) = stack.pop() {
        let line = Line::new(p[a], p[b]);
        let split = (a + 1..b)
            .map(|i| (i, line.distance_2(&p[i])))
            .filter(|&(_, distance)| distance > tolerance * tolerance)
            .max_by(|left, right| left.1.total_cmp(&right.1).then(right.0.cmp(&left.0)));
        if let Some((i, _)) = split {
            keep[i] = true;
            stack.extend([(a, i), (i, b)]);
        }
    }
    (0..p.len()).filter(|&i| keep[i]).collect()
}

fn upright_edge(a: Point, b: Point) -> bool {
    (a[0] - b[0]).abs() <= 0.2 + 0.004 * (a[1] - b[1]).abs()
}

fn steps(parts: &[Vec<Point>], filled: &[[Point; 2]], width: f64, frame: &Frame) -> (Output, bool) {
    // Quantization and the pen fringe can move centers on a single plateau.
    let band = 0.45 + 0.12 * width;
    let shoulder = 1. + 2. * width; // A rounded corner can move by a pen diameter on each limb.
    let mut output = Output {
        mode: OutputMode::Steps,
        parts: Vec::new(),
        levels: Vec::new(),
    };
    let fills = fills_index(filled);
    let (mut flat, mut horizontal, mut upright, mut rise) = (0., 0., 0., 0.);
    for (part, raw) in parts.iter().enumerate() {
        let p: Vec<_> = raw.iter().map(|&q| frame.to_axes(q)).collect();
        let keys = corners(&p, band / 2., false);
        let mut out = Vec::new();
        let mut cursor = 0;
        for w in p.windows(2) {
            let dx = (w[1][0] - w[0][0]).abs();
            let dy = (w[1][1] - w[0][1]).abs();
            if dy <= band + 0.02 * dx {
                flat += dx;
            }
            horizontal += dx;
            rise += dy;
            if upright_edge(w[0], w[1]) {
                upright += dy;
            }
        }
        // A resolved vertical separates shelves even inside the rounded-corner allowance.
        for shelf in keys.chunk_by(|&i, &j| {
            let dy = (p[j][1] - p[i][1]).abs();
            dy <= shoulder && (dy < (2. * width).max(3.) || !upright_edge(p[i], p[j]))
        }) {
            let [a, .., b] = *shelf else { continue };
            let (start, end) = (p[a][0], p[b][0]);
            let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
            let (mut sum, mut count) = (0., 0_u64);
            let low_s = start + if a == 0 { 0. } else { width };
            let stop = end - if b + 1 == p.len() { 0. } else { width };
            let first = if low_s.ceil() > stop {
                (low_s + stop) / 2.
            } else {
                low_s.ceil()
            };
            let mut columns = (0..=(stop - first).floor() as i64)
                .map(|i| first + i as f64)
                .peekable();
            for w in p[a..=b].windows(2).filter(|w| w[1][0] > w[0][0]) {
                while let Some(s) = columns.next_if(|&s| s <= w[1][0]) {
                    let y = w[0][1] + (s - w[0][0]) * (w[1][1] - w[0][1]) / (w[1][0] - w[0][0]);
                    if !on_fill(&fills, frame.to_pixel([s, y])) {
                        low = low.min(y);
                        high = high.max(y);
                        sum += y;
                        count += 1;
                    }
                }
            }
            if count == 0 || end - start < 1. || high - low > 2. * band {
                continue;
            }
            let value = sum / count as f64;
            let before = a > 0 && !upright_edge(p[a - 1], p[a]);
            let after = b + 1 < p.len() && !upright_edge(p[b], p[b + 1]);
            let fringe = if before || after { band } else { shoulder };
            if p[a..=b].iter().any(|q| (q[1] - value).abs() > fringe) {
                continue;
            }
            output.levels.push(Level {
                part,
                start,
                end,
                duration: end - start,
                value,
            });
            out.extend_from_slice(&raw[cursor..a]);
            if before && (p[a][1] - value).abs() > 1e-9 {
                out.push(raw[a]);
            }
            out.extend([frame.to_pixel([start, value]), frame.to_pixel([end, value])]);
            if after && (p[b][1] - value).abs() > 1e-9 {
                out.push(raw[b]);
            }
            cursor = b + 1;
        }
        out.extend_from_slice(&raw[cursor..]);
        output.parts.push(out);
    }
    // Stairs traverse most of their width on plateaus and change height on upright sides.
    let stair = horizontal > 0.
        && flat > 0.58 * horizontal
        && (upright > 0.65 * rise || rise < 0.02 * horizontal);
    (output, stair)
}

impl Trace {
    /// Represent this path in the selected output mode.
    pub fn output(&self, frame: &Frame, mode: OutputMode) -> Result<Output, Error> {
        build_output(&self.parts, &self.filled, self.width, frame, mode)
    }
}

/// Build an output from pixel polylines, reconstructed edges and measured pen width.
pub fn build_output(
    parts: &[Vec<Point>],
    filled: &[[Point; 2]],
    width: f64,
    frame: &Frame,
    mut mode: OutputMode,
) -> Result<Output, Error> {
    if matches!(mode, OutputMode::Auto | OutputMode::Steps) {
        let (result, stair) = steps(parts, filled, width, frame);
        if stair || mode == OutputMode::Steps {
            return Ok(result);
        }
        mode = OutputMode::Simplified(DEFAULT_TOLERANCE);
    }
    let parts = if let OutputMode::Simplified(tol) = mode {
        if !tol.is_finite() || tol < 0. {
            return Err(Error::InvalidOutputTolerance);
        }
        parts
            .iter()
            .map(|p| {
                let axes: Vec<_> = p.iter().map(|&q| frame.to_axes(q)).collect();
                let keys = corners(&axes, tol, true);
                keys.into_iter().map(|i| p[i]).collect()
            })
            .collect()
    } else {
        parts.to_vec()
    };
    Ok(Output {
        mode,
        parts,
        levels: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    fn path(points: Vec<Point>, frame: &Frame) -> Trace {
        Trace {
            parts: vec![points.into_iter().map(|p| frame.to_pixel(p)).collect()],
            filled: Vec::new(),
            width: 1.,
            line_color: [0; 3],
            background: [255.; 3],
            quality: Default::default(),
        }
    }
    fn axes(angle: f64) -> Result<Frame> {
        Ok(Frame::new(
            [4., 7.],
            [4. + angle.cos(), 7. + angle.sin()],
            [4. - angle.sin(), 7. + angle.cos()],
        )?)
    }

    #[test]
    fn simplification_keeps_riser_and_peak_and_separate_ends() -> Result<()> {
        let frame = axes(0.)?;
        let mut trace = path(
            vec![
                [0., 0.],
                [1., 0.],
                [3., 0.],
                [3., 8.],
                [5., 8.],
                [8., 8.],
                [9., 15.],
                [10., 8.],
            ],
            &frame,
        );
        trace.parts.push(vec![[23., 18.]]);
        let out = trace.output(&frame, OutputMode::Simplified(1.))?;
        assert_eq!(out.parts[0], [0, 2, 3, 5, 6, 7].map(|i| trace.parts[0][i]));
        assert_eq!(out.parts[1], trace.parts[1]);
        assert!(
            trace
                .output(&frame, OutputMode::Simplified(f64::NAN))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn measured_plateaus_exclude_corners_and_fills_in_axis_coordinates() -> Result<()> {
        for angle in [0., 1_f64.to_radians()] {
            let frame = axes(angle)?;
            let mut points: Vec<_> = (0..=12)
                .map(|i| [i as f64, if (3..=7).contains(&i) { 20.55 } else { 20.3 }])
                .collect();
            points.extend([[13.4, 20.6], [13.4, 28.], [24., 28.]]);
            let mut trace = path(points, &frame);
            trace.filled.push([trace.parts[0][2], trace.parts[0][3]]);
            for i in 3..8 {
                trace
                    .filled
                    .push([trace.parts[0][i], trace.parts[0][i + 1]]);
            }
            let out = trace.output(&frame, OutputMode::Auto)?;
            assert_eq!(out.mode, OutputMode::Steps);
            assert_eq!(out.levels.len(), 2);
            for (level, (a, b, y)) in out.levels.iter().zip([(0., 13.4, 20.3), (13.4, 24., 28.)]) {
                assert!((level.start - a).abs() < 1e-9 && (level.end - b).abs() < 1e-9);
                assert!((level.duration - (b - a)).abs() < 1e-9 && (level.value - y).abs() < 0.05);
            }
            assert_eq!(out.parts[0].len(), 4);
        }
        Ok(())
    }

    #[test]
    fn a_short_shelf_keeps_its_riser_beside_a_wide_plateau() -> Result<()> {
        let f = axes(0.)?;
        let mut t = path(
            vec![
                [0., 0.],
                [8., 0.],
                [8., 30.],
                [10., 30.],
                [10., 35.],
                [22., 35.],
                [22., 65.],
                [36., 65.],
            ],
            &f,
        );
        t.width = 2.5;
        let o = t.output(&f, OutputMode::Steps)?;
        assert!(o.parts[0].windows(2).any(|w| w == &t.parts[0][3..5]));
        Ok(())
    }

    #[test]
    fn a_plateau_with_only_reconstructed_columns_keeps_the_original_path() -> Result<()> {
        let f = axes(0.)?;
        let mut t = path(vec![[0., 20.], [5., 20.2], [10., 20.]], &f);
        t.filled.extend(t.parts[0].windows(2).map(|w| [w[0], w[1]]));
        let out = t.output(&f, OutputMode::Steps)?;
        assert!(out.levels.is_empty());
        assert_eq!(out.parts, t.parts);
        Ok(())
    }

    #[test]
    fn ramp_between_levels_and_sinusoid_keep_their_shape() -> Result<()> {
        let f = axes(0.)?;
        let trace = path(
            vec![[0., 0.], [8., 0.], [10., 2.], [16., 8.], [24., 8.]],
            &f,
        );
        let out = trace.output(&f, OutputMode::Steps)?;
        assert_eq!(out.levels.len(), 2);
        assert!(out.parts[0].contains(&trace.parts[0][2]));
        let sine = path(
            (0..100)
                .map(|x| [f64::from(x), 10. * (f64::from(x) / 11.).sin()])
                .collect(),
            &f,
        );
        assert!(matches!(
            sine.output(&f, OutputMode::Auto)?.mode,
            OutputMode::Simplified(_)
        ));
        Ok(())
    }
}
