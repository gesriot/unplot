use crate::{Error, Frame, Trace};
use rstar::{PointDistance, RTree, primitives::Line};

type Point = [f64; 2];
const SINGLE_PIXEL_PEN: f64 = 1.25; // Includes a small fringe around a one-pixel stroke.

/// Pixel tolerance used for automatic polyline simplification.
pub const DEFAULT_TOLERANCE: f64 = 0.16;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum OutputMode {
    Columns,
    Envelope,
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
    /// Envelope parts are min/max pairs in this frame, at integral column centers.
    pub column_frame: Option<Frame>,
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

// A riser can wander within the pen footprint, but a sampled slope advances a whole column.
fn upright_edge(a: Point, b: Point, drift: f64, width: f64) -> bool {
    ((b[0] - a[0]) + drift * (b[1] - a[1])).abs() <= (0.5 + 0.25 * width).min(0.92)
}

// A small abrupt change counts only when both sides settle on separate, quiet shelves.
fn quiet_jump(p: &[Point], i: usize, j: usize, width: f64) -> bool {
    let dy = (p[i][1] - p[j][1]).abs();
    if dy < 0.75 || (p[j][0] - p[i][0]).abs() > 2.1 {
        return false;
    }
    let quiet = |a: usize, b: usize| {
        (1..=a.abs_diff(b))
            .map(|k| p[if b > a { a + k } else { a - k }])
            .map(|q| ((q[0] - p[a][0]).abs(), (q[1] - p[a][1]).abs()))
            .take_while(|&(_, spread)| spread <= (dy * 0.2).min(0.25))
            .any(|(span, spread)| {
                span >= 1. + 2. * width
                    || (width <= SINGLE_PIXEL_PEN && (span - 1.).abs() <= 0.05 && spread <= 0.05)
            })
    };
    quiet(i, 0) && quiet(j, p.len() - 1)
}

fn riser_direction(p: &[Point], width: f64) -> (f64, f64) {
    // Quiet shelf edges reveal how the sampled columns tilt relative to the supplied axes.
    let mut slopes: Vec<_> = p
        .windows(2)
        .filter(|w| w[1][0] - w[0][0] >= 0.5)
        .map(|w| (w[1][1] - w[0][1]) / (w[1][0] - w[0][0]))
        .filter(|slope| slope.abs() <= 0.02)
        .collect();
    let drift = crate::profile::median(&mut slopes).unwrap_or(0.);
    let mut support = [0.0_f64; 2];
    for w in p.windows(2) {
        let dy = (w[1][1] - w[0][1]).abs();
        for (sum, tilt) in support.iter_mut().zip([0., drift]) {
            if upright_edge(w[0], w[1], tilt, width) {
                *sum += dy;
            }
        }
    }
    (
        if support[1] > support[0] { drift } else { 0. },
        support[0].max(support[1]),
    )
}

fn steps(parts: &[Vec<Point>], filled: &[[Point; 2]], width: f64, frame: &Frame) -> (Output, bool) {
    // Quantization and the pen fringe can move centers on a single plateau.
    let thin = width <= SINGLE_PIXEL_PEN;
    let band = 0.45 + 0.12 * width;
    let shoulder = 1. + 2. * width; // A rounded corner can move by a pen diameter on each limb.
    let mut output = Output {
        mode: OutputMode::Steps,
        column_frame: None,
        parts: Vec::new(),
        levels: Vec::new(),
    };
    let fills = fills_index(filled);
    let (mut flat, mut horizontal, mut upright, mut rise) = (0., 0., 0., 0.);
    for (part, raw) in parts.iter().enumerate() {
        let p: Vec<_> = raw.iter().map(|&q| frame.to_axes(q)).collect();
        for w in p.windows(2) {
            let dx = (w[1][0] - w[0][0]).abs();
            let dy = (w[1][1] - w[0][1]).abs();
            if dy <= band + 0.02 * dx {
                flat += dx;
            }
            horizontal += dx;
            rise += dy;
        }
        let (tilt, supported) = riser_direction(&p, width);
        upright += supported;
        let upright_edge = |a, b| upright_edge(a, b, tilt, width);
        let keys = corners(&p, if thin { band / 5. } else { band / 2. }, false);
        let mut bounds: Vec<_> = p.iter().map(|q| (q[0], false)).collect();
        for pair in keys.windows(2) {
            let (i, j) = (pair[0], pair[1]);
            let dy = (p[j][1] - p[i][1]).abs();
            let vertical = upright_edge(p[i], p[j]);
            let small = dy <= shoulder && quiet_jump(&p, i, j, width);
            // A thin jump between column centers lies halfway between its two settled sides.
            if small && thin && !vertical {
                let middle = (p[i][0] + p[j][0]) / 2.;
                (bounds[i].0, bounds[j].0) = (middle, middle);
            }
            bounds[j].1 = small || dy > shoulder || vertical && dy >= (2. * width).max(3.);
        }
        let mut out = Vec::new();
        let mut cursor = 0;
        for shelf in keys.chunk_by(|_, &j| !bounds[j].1) {
            let [a, .., b] = *shelf else { continue };
            let (start, end) = (bounds[a].0, bounds[b].0);
            let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
            let (mut sum, mut count) = (0., 0_u64);
            let before = a > 0 && start == p[a][0] && !upright_edge(p[a - 1], p[a]);
            let after = b + 1 < p.len() && end == p[b][0] && !upright_edge(p[b], p[b + 1]);
            let low_s = start + if a == 0 { 0. } else { width };
            let stop = end - if b + 1 == p.len() { 0. } else { width };
            let first = if low_s.ceil() > stop {
                (low_s + stop) / 2.
            } else {
                low_s.ceil()
            };
            // When both pen margins meet, a measured interior vertex must confirm the short shelf.
            if low_s > stop {
                let interior = !before && !after && b > a + 1 && end - start >= width + 1.;
                if !interior || p[a..=b].iter().any(|q| (q[1] - p[a][1]).abs() > 0.2) {
                    continue;
                }
            }
            let mut columns = (0..=(stop - first).floor().max(0.) as i64)
                .map(|i| first + i as f64)
                .peekable();
            for w in p[a..=b].windows(2).filter(|w| w[1][0] > w[0][0]) {
                let corner = (a > 0 && !before && w[0][0] < low_s
                    || b + 1 < p.len() && !after && w[1][0] > stop)
                    && (w[1][1] - w[0][1]).abs() > band / 2.;
                while let Some(s) = columns.next_if(|&s| s <= w[1][0]) {
                    let y = w[0][1] + (s - w[0][0]) * (w[1][1] - w[0][1]) / (w[1][0] - w[0][0]);
                    if s >= w[0][0] && !corner && !on_fill(&fills, frame.to_pixel([s, y])) {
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
            let fringe = if before || after { band } else { shoulder };
            if p[a..=b].iter().any(|q| {
                let corner = a > 0 && !before && (q[0] - start).abs() <= width
                    || b + 1 < p.len() && !after && (end - q[0]).abs() <= width;
                (q[1] - value).abs() > if corner { width + 1. } else { fringe }
            }) {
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

// Local quadratic least squares on actual column coordinates, including irregular spacing.
fn fitted_y(points: &[Point], at: Point, radius: f64) -> f64 {
    let (mut x, mut y) = ([0.; 5], [0.; 3]);
    for q in points {
        let u = (q[0] - at[0]) / radius;
        let mut power = 1.;
        for (i, moment) in x.iter_mut().enumerate() {
            *moment += power;
            if i < y.len() {
                y[i] += power * (q[1] - at[1]);
            }
            power *= u;
        }
    }
    let a = x[2] * x[4] - x[3] * x[3];
    let b = x[2] * x[3] - x[1] * x[4];
    let c = x[1] * x[3] - x[2] * x[2];
    let det = x[0] * a + x[1] * b + x[2] * c;
    if points.len() < 4 || det <= f64::EPSILON * x[0] * a {
        at[1]
    } else {
        at[1] + (a * y[0] + b * y[1] + c * y[2]) / det
    }
}

fn smooth_part(
    raw: &[Point],
    axes: &[Point],
    frame: &Frame,
    width: f64,
    window: usize,
    tol: Option<f64>,
) -> Vec<Point> {
    let radius = (window / 2) as f64;
    let mut out = Vec::new();
    let mut offset = 0;
    let (tilt, _) = riser_direction(axes, width);
    for span in axes.chunk_by(|a, b| b[0] > a[0] && !upright_edge(*a, *b, tilt, width)) {
        let mut filtered = span.to_vec();
        for i in 1..span.len().saturating_sub(1) {
            let q = span[i];
            let lo = span.partition_point(|p| p[0] < q[0] - radius);
            let hi = span.partition_point(|p| p[0] <= q[0] + radius);
            filtered[i][1] = fitted_y(&span[lo..hi], q, radius);
        }
        let pixel = |i: usize| {
            if filtered[i] == span[i] {
                raw[offset + i]
            } else {
                frame.to_pixel(filtered[i])
            }
        };
        if let Some(tol) = tol {
            out.extend(corners(&filtered, tol, true).into_iter().map(pixel));
        } else {
            out.extend((0..span.len()).map(pixel));
        }
        offset += span.len();
    }
    out
}

impl Trace {
    /// Represent this path in the selected output mode.
    pub fn output(&self, frame: &Frame, mode: OutputMode) -> Result<Output, Error> {
        self.output_smoothed(frame, mode, 0)
    }

    /// Apply a quadratic filter to columns before optional simplification.
    pub fn output_smoothed(
        &self,
        frame: &Frame,
        mode: OutputMode,
        window: usize,
    ) -> Result<Output, Error> {
        if mode == OutputMode::Envelope {
            validate_window(window)?;
            let mut parts = Vec::with_capacity(self.bands.len() * 2);
            for band in &self.bands {
                for edge in [1, 2] {
                    let mut line = Vec::with_capacity(band.len());
                    for (i, q) in band.iter().enumerate() {
                        if i > 0 {
                            let prev = band[i - 1];
                            for x in prev[0] as i64 + 1..q[0] as i64 {
                                let u = (x as f64 - prev[0]) / (q[0] - prev[0]);
                                line.push(
                                    self.lattice.to_pixel([
                                        x as f64,
                                        prev[edge] + u * (q[edge] - prev[edge]),
                                    ]),
                                );
                            }
                        }
                        line.push(self.lattice.to_pixel([q[0], q[edge]]));
                    }
                    parts.push(line);
                }
            }
            return Ok(Output {
                mode,
                parts,
                levels: Vec::new(),
                column_frame: Some(self.lattice),
            });
        }
        build_output_smoothed(&self.parts, &self.filled, self.width, frame, mode, window)
    }
}

/// Build an output from pixel polylines, reconstructed edges and measured pen width.
pub fn build_output(
    parts: &[Vec<Point>],
    filled: &[[Point; 2]],
    width: f64,
    frame: &Frame,
    mode: OutputMode,
) -> Result<Output, Error> {
    build_output_smoothed(parts, filled, width, frame, mode, 0)
}

pub(crate) fn validate_window(window: usize) -> Result<(), Error> {
    if window != 0 && (window < 3 || window.is_multiple_of(2)) {
        return Err(Error::InvalidSmoothWindow);
    }
    Ok(())
}

/// Represent a polyline with optional quadratic smoothing. Ink bounds require a trace.
pub fn build_output_smoothed(
    parts: &[Vec<Point>],
    filled: &[[Point; 2]],
    width: f64,
    frame: &Frame,
    mut mode: OutputMode,
    window: usize,
) -> Result<Output, Error> {
    validate_window(window)?;
    if mode == OutputMode::Envelope {
        return Err(Error::MissingStrokeProfiles);
    }
    if matches!(mode, OutputMode::Auto | OutputMode::Steps) {
        let (result, stair) = steps(parts, filled, width, frame);
        if stair || mode == OutputMode::Steps {
            return Ok(result);
        }
        mode = OutputMode::Simplified(DEFAULT_TOLERANCE);
    }
    let tol = match mode {
        OutputMode::Simplified(v) if !v.is_finite() || v < 0. => {
            return Err(Error::InvalidOutputTolerance);
        }
        OutputMode::Simplified(v) => Some(v),
        _ => None,
    };
    let parts = if window > 0 || tol.is_some() {
        parts
            .iter()
            .map(|p| {
                let axes: Vec<_> = p.iter().map(|&q| frame.to_axes(q)).collect();
                if let Some(v) = tol.filter(|_| window == 0) {
                    return corners(&axes, v, true).into_iter().map(|i| p[i]).collect();
                }
                smooth_part(p, &axes, frame, width, window, tol)
            })
            .collect()
    } else {
        parts.to_vec()
    };
    Ok(Output {
        column_frame: None,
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
            bands: Vec::new(),
            lattice: *frame,
            mask: Default::default(),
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
    fn quadratic_filter_preserves_polynomials_risers_and_endpoints() -> Result<()> {
        let f = axes(0.13)?;
        let mut p: Vec<_> = (0..=20)
            .map(|i| {
                let x = f64::from(i) + 0.12 * f64::from(i % 3);
                [x, 0.04 * x * x - 0.2 * x + 7.]
            })
            .collect();
        let end = *p.last().expect("one sample per column");
        p.push([end[0] + 0.48, end[1] + 18.]);
        p.extend((1..20).map(|i| [end[0] + 0.48 + f64::from(i), end[1] + 18.]));
        let t = path(p, &f);
        let o = t.output_smoothed(&f, OutputMode::Columns, 9)?;
        for (a, b) in o.parts[0].iter().zip(&t.parts[0]) {
            assert!((a[0] - b[0]).hypot(a[1] - b[1]) < 1e-10);
        }
        for mode in [OutputMode::Columns, OutputMode::Simplified(0.6)] {
            let o = t.output_smoothed(&f, mode, 9)?;
            for i in [0, 20, 21, t.parts[0].len() - 1] {
                assert!(o.parts[0].contains(&t.parts[0][i]));
            }
        }
        assert!(t.output_smoothed(&f, OutputMode::Columns, 4).is_err());
        Ok(())
    }

    #[test]
    fn tilted_riser_is_anchored_in_a_smoothed_simplification() -> Result<()> {
        let f = axes(0.)?;
        let mut p: Vec<_> = (0..=20)
            .map(|i| [f64::from(i), -0.015 * f64::from(i)])
            .collect();
        let end = p[20];
        p.push([end[0] + 1.5, end[1] + 100.]);
        let top = p[21];
        p.extend((1..20).map(|i| [top[0] + f64::from(i), top[1] - 0.015 * f64::from(i)]));
        let t = path(p, &f);
        let out = t.output_smoothed(&f, OutputMode::Simplified(0.16), 9)?;
        assert!(out.parts[0].windows(2).any(|w| w == &t.parts[0][20..22]));
        Ok(())
    }

    #[test]
    fn nine_column_filter_halves_noise_on_a_sine() -> Result<()> {
        let f = axes(0.)?;
        let sine = |x: f64| 5. * (x / 13.).sin();
        let t = path(
            (0..121)
                .map(|i| {
                    let x = f64::from(i);
                    [x, sine(x) + 0.8 * (x * 2.1).sin()]
                })
                .collect(),
            &f,
        );
        let error = |points: &[Point]| {
            (points
                .iter()
                .map(|&q| {
                    let [x, y] = f.to_axes(q);
                    (y - sine(x)).powi(2)
                })
                .sum::<f64>()
                / points.len() as f64)
                .sqrt()
        };
        let smooth = t.output_smoothed(&f, OutputMode::Columns, 9)?;
        let (before, after) = (error(&t.parts[0]), error(&smooth.parts[0]));
        assert!(after <= 0.5 * before, "{before} → {after}");
        Ok(())
    }

    #[test]
    fn offset_riser_with_a_rounded_corner_retains_both_levels() -> Result<()> {
        let f = axes(0.)?;
        let mut p: Vec<_> = (0..10).map(|x| [x as f64, 8.]).collect();
        p.extend([[9.8, 6.9], [10.4, 8.], [10.88, 46.]]);
        p.extend((12..22).map(|x| [x as f64, 46.]));
        for phase in [0., 0.6] {
            let t = path(p.iter().map(|q| [q[0] + phase, q[1]]).collect(), &f);
            let out = t.output(&f, OutputMode::Auto)?;
            assert_eq!(out.mode, OutputMode::Steps);
            assert_eq!(out.levels.len(), 2);
            for (l, (start, end, y)) in out.levels.iter().zip([(0., 10.4, 8.), (10.88, 21., 46.)]) {
                assert!(
                    (l.start - start - phase).abs() < 1e-8 && (l.end - end - phase).abs() < 1e-8
                );
                assert!((l.value - y).abs() < 1e-8, "{l:?}");
            }
        }
        Ok(())
    }

    #[test]
    fn long_risers_use_the_direction_measured_on_horizontal_shelves() -> Result<()> {
        let exact = axes(0.)?;
        let t = path(
            vec![[0., 4.], [20., 4.], [20.48, 160.], [40., 160.]],
            &exact,
        );
        assert_eq!(
            t.output(&axes(0.012)?, OutputMode::Auto)?.mode,
            OutputMode::Steps
        );
        Ok(())
    }

    #[test]
    fn steep_ramps_still_advance_by_a_full_column() -> Result<()> {
        let f = axes(0.)?;
        let mut p = vec![[0., 0.], [25., 0.]];
        p.extend((1..=8).map(|i| [25. + f64::from(i), 5. * f64::from(i)]));
        p.push([60., 40.]);
        let t = path(p, &f);
        assert!(matches!(
            t.output(&f, OutputMode::Auto)?.mode,
            OutputMode::Simplified(_)
        ));
        assert_eq!(t.output(&f, OutputMode::Steps)?.levels.len(), 2);
        Ok(())
    }

    #[test]
    fn a_one_pixel_jump_separates_quiet_levels_but_drift_does_not() -> Result<()> {
        let f = axes(0.)?;
        let t = path(
            (0..24)
                .map(|x| [x as f64, if x < 10 { 7. } else { 8. }])
                .collect(),
            &f,
        );
        let out = t.output(&f, OutputMode::Steps)?;
        assert_eq!(out.levels.len(), 2);
        for (l, (x0, x1, y)) in out.levels.iter().zip([(0., 9.5, 7.), (9.5, 23., 8.)]) {
            assert_eq!((l.start, l.end, l.value), (x0, x1, y));
        }
        let drift = path(
            (0..=40)
                .map(|x| {
                    [
                        x as f64,
                        7. + 0.015 * f64::from(x) + if x % 2 == 0 { -0.2 } else { 0.2 },
                    ]
                })
                .collect(),
            &f,
        );
        assert_eq!(drift.output(&f, OutputMode::Steps)?.levels.len(), 1);
        Ok(())
    }

    #[test]
    fn successive_small_changes_can_share_a_short_flat_middle() -> Result<()> {
        let f = axes(0.)?;
        let t = path(
            (0..=20)
                .map(|x| {
                    [
                        f64::from(x),
                        match x {
                            0..7 => 8.,
                            7 => 8.5,
                            8..10 => 9.,
                            10 => 9.5,
                            _ => 10.,
                        },
                    ]
                })
                .collect(),
            &f,
        );
        let out = t.output(&f, OutputMode::Steps)?;
        assert_eq!(
            out.levels.iter().map(|l| l.value).collect::<Vec<_>>(),
            [8., 9., 10.]
        );
        Ok(())
    }

    #[test]
    fn overlapping_pen_margins_need_an_observed_short_plateau() -> Result<()> {
        let f = axes(0.)?;
        for (middle, expected) in [(10., true), (10.5, false)] {
            let mut t = path(
                vec![
                    [0., 0.],
                    [10., 0.],
                    [10., 10.],
                    [12., middle],
                    [14., 10.],
                    [14., 40.],
                    [28., 40.],
                ],
                &f,
            );
            t.width = 2.5;
            let out = t.output(&f, OutputMode::Steps)?;
            assert_eq!(
                out.levels.iter().any(|l| l.start == 10. && l.end == 14.),
                expected
            );
        }
        Ok(())
    }

    #[test]
    fn single_pixel_blue_stairs_keep_short_shelves_after_tracing() -> Result<()> {
        use crate::{RgbImage, trace};
        use image::Rgb;
        let plain = [(4, 15, 8), (15, 23, 9), (23, 26, 11), (26, 44, 21)];
        let dense = [
            (4, 15, 8),
            (15, 23, 9),
            (23, 26, 11),
            (26, 38, 21),
            (38, 41, 22),
            (41, 44, 23),
            (44, 61, 22),
            (61, 81, 12),
        ];
        for (shelves, width, guides) in
            [(plain.as_slice(), 50, false), (dense.as_slice(), 90, true)]
        {
            let mut image = RgbImage::from_pixel(width, 32, Rgb([255; 3]));
            if guides {
                for x in 0..image.width() {
                    image.put_pixel(x, 1, Rgb([40; 3]));
                    image.put_pixel(x, 30, Rgb([40; 3]));
                }
            }
            let mut last = shelves[0].2;
            for &(a, b, y) in shelves {
                for x in a..=b {
                    image.put_pixel(x, y, Rgb([0, 0, 255]));
                }
                for row in last.min(y)..=last.max(y) {
                    image.put_pixel(a, row, Rgb([0, 0, 255]));
                }
                last = y;
            }
            let f = Frame::new([0., 0.], [1., 0.], [0., 1.])?;
            let right = f64::from(width);
            let t = trace(
                &image,
                &f,
                &[[0., 0.], [right, 0.], [right, 32.], [0., 32.]],
                &Default::default(),
            )?;
            let out = t.output(&f, OutputMode::Steps)?;
            assert_eq!(out.levels.len(), shelves.len(), "{:?}", out.levels);
            for (l, &(a, b, y)) in out.levels.iter().zip(shelves) {
                assert!((l.value - (f64::from(y) + 0.5)).abs() <= 0.1, "{l:?}");
                assert!(
                    (l.start - (f64::from(a) + 0.5)).abs() <= 1.
                        && (l.end - (f64::from(b) + 0.5)).abs() <= 1.,
                    "{l:?}"
                );
            }
        }
        Ok(())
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
