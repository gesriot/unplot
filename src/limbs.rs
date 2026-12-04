// In a steep portion of a single-valued curve, a horizontal scan sees one
// crossing on a slope and two below the cap of an isolated peak.
use crate::profile::{Strip, centroid};
type Point = [f64; 2];

const MIN_SLOPE_INK: f64 = 0.15; // A fitted slope needs visible pigment in every interior cross section.
const MIN_FIT_ROWS: usize = 4; // A straight side needs several independent observations.
const MAX_TIP_EXTENSION: i64 = 6; // Without tilt a rounded cap can extend by only a few scanned rows.
const END_DRIFT: f64 = 1.5; // Limit extrapolation beyond the first and last measured row.
const MIN_CHORD_SPAN: f64 = 0.1; // A chord needs distinct ordinates at its ends.
const MIN_FOOT_ANGLE: f64 = 0.25; // The baseline intersection is unstable near tangency.
const FIT_DIVISOR: usize = 16; // At most one in sixteen centers may miss a straight fit.
const SLOPE_INTERIOR: std::ops::RangeInclusive<f64> = 0.10..=0.90; // The middle of a steep side is clear of curved caps.
const PARALLEL_SLOPE: f64 = 0.001; // Nearly parallel slopes cannot locate a finite common tip.
const CAP_CLEARANCE: f64 = 0.35; // Cross sections clear the pen radius and its antialiased fringe.
const MERGED_EXCESS: f64 = 0.9; // Two unresolved sides cover roughly one extra pixel or more.
const MIN_LOBE_MASS: f64 = 0.2; // Isolated traces below a fifth of a pixel do not define a limb.
const LOBE_EDGE: f64 = 0.045; // Count the visible flank of a lightly antialiased footprint.
const TIP_ROW_INK: f64 = 0.10; // Faint transverse rows still extend a painted cap.
const MIN_SLOPE_RUN: f64 = 1.2; // A visible change in X distinguishes a slope from a vertical.
const MIN_SLOPE_HEIGHT: f64 = 6.; // Several pen widths are needed to resolve a steep straight side.
const END_BIAS: f64 = 0.42; // Both ends of a straight slope must have small mean residual.
const LINE_ERROR: f64 = 0.60; // An exposed straight side fits its centers within a pixel.
const CHORD_ERROR: f64 = 0.25; // Retain a knee if a chord misses the transverse center.
const VERTICAL_DRIFT: f64 = 0.42; // A subpixel change in X is compatible with a vertical side.
const ORDER_ERROR: f64 = 0.8; // Small reversals of a measured center arise from raster phase.
pub(crate) fn order(rows: &mut [Point], drift: f64) -> usize {
    // Pool adjacent violations of increasing X. This averages the varying
    // raster phase on a vertical without introducing a backward traversal.
    let mut blocks: Vec<(f64, usize)> = Vec::new();
    for p in rows.iter() {
        let mut sum = p[0] - drift * p[1];
        let mut count = 1;
        while let Some(&(previous, n)) = blocks.last() {
            if previous / n as f64 <= sum / count as f64 {
                break;
            }
            blocks.pop();
            sum += previous;
            count += n;
        }
        blocks.push((sum, count));
    }
    let mut i = 0;
    let mut bad = 0;
    for (sum, n) in blocks {
        let x = sum / n as f64;
        for p in &mut rows[i..i + n] {
            bad += usize::from((x + drift * p[1] - p[0]).abs() > ORDER_ERROR);
            p[0] = x + drift * p[1];
        }
        i += n;
    }
    bad
}

fn consistent(bad: usize, total: usize) -> bool {
    let max_bad = (total + 8) / 12; // Rasterization can reorder roughly one cross section in twelve.
    total > 0 && bad <= max_bad
}

fn centerline(rows: &mut [Point], from: f64, to: f64, drift: f64) -> Option<Vec<Point>> {
    if from > to {
        rows.reverse();
    }
    let bad = order(rows, drift);
    for p in rows.iter_mut() {
        p[0] -= drift * p[1];
    }
    if !consistent(bad, rows.len()) {
        return None;
    }
    let n = rows.len();
    let first = rows[0];
    let last = rows[n - 1];
    if last[0] - first[0] < VERTICAL_DRIFT {
        let x = rows[n / 2][0];
        return Some(vec![[x + drift * from, from], [x + drift * to, to]]);
    }
    let k = (n / 5).clamp(1, 5).min(n - 1); // Infer the local slope from the nearest fifth of the limb.
    let extrapolate = |a: Point, b: Point, y: f64| {
        let dx = if a[1] == b[1] {
            0.
        } else {
            (y - a[1]) * (b[0] - a[0]) / (b[1] - a[1])
        };
        [a[0] + dx.clamp(-END_DRIFT, END_DRIFT), y]
    };
    let mut points = Vec::with_capacity(n + 2);
    points.push(extrapolate(rows[0], rows[k], from));
    points.extend_from_slice(rows);
    points.push(extrapolate(rows[n - 1], rows[n - 1 - k], to));
    // Fit X as a function of Y to the sampled cross-sections. Retain knees
    // whenever a straight chord misses their center by a quarter pixel.
    let mut keep = vec![false; n + 2];
    keep[0] = true;
    keep[n + 1] = true;
    let mut ranges = vec![(0, n + 1)];
    while let Some((a, b)) = ranges.pop() {
        let dy = points[b][1] - points[a][1];
        if dy.abs() < MIN_CHORD_SPAN {
            continue;
        }
        let mut best = (CHORD_ERROR, 0);
        for j in a + 1..b {
            let f = (points[j][1] - points[a][1]) / dy;
            let err = (points[j][0] - points[a][0] - f * (points[b][0] - points[a][0])).abs();
            if err > best.0 {
                best = (err, j);
            }
        }
        if best.1 > 0 {
            let j = best.1;
            keep[j] = true;
            ranges.extend([(a, j), (j, b)]);
        }
    }
    Some(
        points
            .into_iter()
            .zip(keep)
            .filter_map(|(p, k)| k.then_some([p[0] + drift * p[1], p[1]]))
            .collect(),
    )
}

// Fit X as a function of Y through the interior of a straight stroke.
// The intercept is expressed at the mean ordinate to avoid cancellation.
fn straight(rows: &[Point]) -> Option<(Point, f64)> {
    if rows.len() < MIN_FIT_ROWS {
        return None;
    }
    let n = rows.len() as f64;
    let mean = rows
        .iter()
        .fold([0., 0.], |[x, y], p| [x + p[0], y + p[1]])
        .map(|sum| sum / n);
    let slope = rows
        .iter()
        .map(|p| (p[0] - mean[0]) * (p[1] - mean[1]))
        .sum::<f64>()
        / rows.iter().map(|p| (p[1] - mean[1]).powi(2)).sum::<f64>();
    let residual = |p: &Point| p[0] - mean[0] - slope * (p[1] - mean[1]);
    let errors = rows
        .iter()
        .filter(|p| residual(p).abs() > LINE_ERROR)
        .count();
    let end = (rows.len() / FIT_DIVISOR).clamp(1, 8); // Only the exposed ends are tested for systematic bias.
    let biased = [&rows[..end], &rows[rows.len() - end..]]
        .into_iter()
        .any(|band| band.iter().map(residual).sum::<f64>().abs() > END_BIAS * end as f64);
    (errors * FIT_DIVISOR <= rows.len() && !biased).then_some((mean, slope))
}

fn at((p, slope): (Point, f64), y: f64) -> Point {
    [p[0] + slope * (y - p[1]), y]
}

// Intersect X(Y) on the limb with Y(X) on the incident baseline.
fn foot(line: (Point, f64), ([x, y], slope): (Point, f64)) -> Point {
    let denom = 1. - slope * line.1;
    if denom.abs() < MIN_FOOT_ANGLE {
        return at(line, y);
    }
    let offset = (at(line, y)[0] - x) / denom;
    [x + offset, y + slope * offset]
}

// A tilted stroke translates a single transverse section across successive
// rows. This also works at an open end where there is no adjoining plateau.
fn slope(strip: Strip<'_>, levels: [Option<(Point, f64)>; 2]) -> Option<[Point; 2]> {
    if strip.runs.len() < 3 {
        return None;
    }
    let last = strip.runs.last()?;
    let sign = (last.center - strip.runs[0].center).signum();
    if strip
        .runs
        .windows(2)
        .any(|w| (w[1].center - w[0].center) * sign < -strip.width)
    {
        return None;
    }
    let [lo, hi] = crate::profile::envelope(strip.runs, |r| [r.lo, r.hi]);
    let (bottom, top) = (lo + strip.width / 2., hi - strip.width / 2.);
    let [a, b] = if sign > 0. {
        [bottom, top]
    } else {
        [top, bottom]
    };
    let a = levels[0].map_or(a, |(p, _)| p[1]);
    let b = levels[1].map_or(b, |(p, _)| p[1]);
    if sign * (b - a) < MIN_SLOPE_HEIGHT * strip.width.max(1.) {
        return None;
    }
    let mut rows = Vec::new();
    for y in a.min(b).ceil() as i64..=a.max(b).floor() as i64 {
        let u = (y as f64 - a) / (b - a);
        if !SLOPE_INTERIOR.contains(&u) {
            continue;
        }
        let (x, mass) = centroid(strip.section(y, 0))?;
        if mass < MIN_SLOPE_INK {
            return None;
        }
        rows.push([x, y as f64]);
    }
    let line = straight(&rows)?;
    let ends = [
        levels[0].map_or(at(line, a), |base| foot(line, base)),
        levels[1].map_or(at(line, b), |base| foot(line, base)),
    ];
    let dx = ends[1][0] - ends[0][0];
    (dx > MIN_SLOPE_RUN).then_some(ends)
}

// A reversal of the column centers separates two incident straight limbs.
pub(crate) fn slopes(strip: Strip<'_>, ends: [Option<(Point, f64)>; 2]) -> Option<Vec<Point>> {
    let turn = strip
        .runs
        .windows(3)
        .position(|w| (w[1].center - w[0].center) * (w[1].center - w[2].center) > 0.);
    let Some(mid) = turn.map(|j| j + 1) else {
        return slope(strip, ends).map(Vec::from);
    };
    let left = Strip {
        runs: &strip.runs[..=mid],
        ..strip
    };
    let right = Strip {
        runs: &strip.runs[mid..],
        first: strip.first + mid as i64,
        ..strip
    };
    let [a, u] = slope(left, [ends[0], None])?;
    let [v, b] = slope(right, [None, ends[1]])?;
    let ku = (u[0] - a[0]) / (u[1] - a[1]);
    let kv = (v[0] - b[0]) / (v[1] - b[1]);
    if (ku - kv).abs() < PARALLEL_SLOPE {
        return None;
    }
    let dir = (u[1] - a[1]).signum();
    let delta = (v[0] + kv * (u[1] - v[1]) - u[0]) / (ku - kv);
    let y = u[1] + dir * (dir * delta).clamp(0., strip.width);
    let tip = [(u[0] + ku * (y - u[1]) + v[0] + kv * (y - v[1])) / 2., y];
    Some(vec![a, tip, b])
}

pub(crate) fn fit(strip: Strip<'_>, ends: [(Point, f64); 2]) -> Option<Vec<Point>> {
    let [([_, left], _), ([_, right], _)] = ends;
    let [lo, hi] = crate::profile::envelope(strip.runs, |r| [r.lo, r.hi]);
    let (low, high) = (lo + strip.width / 2., hi - strip.width / 2.);
    let (below, above) = (left.min(right) - low, high - left.max(right));
    let tol = (strip.width + 0.4).max(1.5); // A peak clears the adjoining plateau by its pen width and fringe.
    if below > tol && above > tol {
        return None;
    }
    let mut tip = if below > tol {
        low
    } else if above > tol {
        high
    } else {
        right
    };
    let peak = tip != right;
    if peak {
        // Integrate the faint last rows that the column hysteresis discarded.
        // Each full transverse pen width contributes one pixel of extent.
        let dir = if tip == high { 1 } else { -1 };
        let radius = strip.width / 2.;
        let edge = tip + dir as f64 * radius;
        let inside = edge.round() as i64 - 2 * dir;
        let mut end = inside as f64 - dir as f64 / 2.;
        // If the sampling columns and the axes differ, the tip can lean
        // beyond the column containing the incident baseline.
        const MIN_TIP_DRIFT: f64 = 0.001; // A tilted pen can expose additional cap rows.
        let extension = if strip.drift.abs() > MIN_TIP_DRIFT {
            (edge - left).abs().ceil() as i64
        } else {
            MAX_TIP_EXTENSION
        };
        let mut reached = 0;
        for k in 0..=extension.max(MAX_TIP_EXTENSION) {
            let y = inside + dir * k;
            let shift = (strip.drift * (y as f64 - left)).round() as i64;
            let mass: f64 = (strip.first + shift - 1
                ..=strip.first + shift + strip.runs.len() as i64)
                .map(|x| f64::from((strip.sample)(x, y)))
                .sum();
            if mass < TIP_ROW_INK {
                break;
            }
            end += dir as f64 * (mass / strip.width.max(0.5)).min(1.);
            reached = k;
        }
        let extension = if reached >= MAX_TIP_EXTENSION {
            (inside + reached * dir) as f64 - edge
        } else {
            end - edge
        };
        tip += dir as f64 * (extension * dir as f64).max(0.);
    }
    let mut legs = [Vec::new(), Vec::new()];
    let mut binary_rows = 0;
    let mut bad = 0;
    let mut total = 0;
    let margin = strip.width / 2. + CAP_CLEARANCE;
    let between = |y: f64, a: f64, b: f64| y > a.min(b) + margin && y < a.max(b) - margin;
    for y in low.min(left).min(right).floor() as i64..=high.max(left).max(right).ceil() as i64 {
        let t = y as f64;
        let first = between(t, left, tip);
        let second = peak && between(t, tip, right);
        if !first && !second {
            continue;
        }
        total += 1;
        let ink = strip
            .section(y, 1)
            .map(|(x, w)| (x, if w > LOBE_EDGE { w } else { 0. }));
        let mut lobes = crate::profile::lobes(ink);
        lobes.retain(|l| l.mass > MIN_LOBE_MASS);
        let expected = usize::from(first) + usize::from(second);
        let max_ink = expected as f64 * (strip.width.max(1.) + 1.2) + 0.8; // Allow one sampled flank per expected crossing.
        if lobes.is_empty()
            || lobes.len() > expected
            || lobes.iter().map(|p| p.mass).sum::<f64>() > max_ink
        {
            bad += 1;
            continue;
        }
        let (l, r) = if lobes.len() == 2 {
            (lobes[0].center, lobes[1].center)
        } else {
            let lobe = &lobes[0];
            let (x, lo, hi) = (lobe.center, lobe.lo, lobe.hi);
            const INK_ROUNDING: f64 = 0.08; // A binary footprint covers whole pixels.
            const WIDTH_ROUNDING: f64 = 0.12; // The inferred width of a binary footprint is nearly integral.
            let opaque = (hi - lo - lobe.mass).abs() < INK_ROUNDING
                && (strip.width - strip.width.round()).abs() < WIDTH_ROUNDING;
            if expected == 2 && hi - lo > strip.width + MERGED_EXCESS {
                binary_rows += usize::from(opaque && strip.width >= 2.);
                (lo + strip.width / 2., hi - strip.width / 2.)
            } else {
                (x, x)
            }
        };
        if first {
            legs[0].push([l, t]);
        }
        if second {
            legs[1].push([r, t]);
        }
    }
    if !consistent(bad, total) {
        return None;
    }
    let first_line = straight(&legs[0]);
    let second_line = straight(&legs[1]);
    if let Some(first) = first_line
        && (peak && second_line.is_some() || !peak && (left - right).abs() * first.1.abs() > 1.)
    {
        let mut first = first;
        let mut other = second_line.unwrap_or(first);
        let min_binary = total * 3 / 4; // Most rows must exhibit the binary footprint.
        const PARALLEL_DRIFT: f64 = 0.8; // Parallel binary sides diverge by less than a pixel.
        if binary_rows > min_binary
            && (first.1 - other.1).abs() * (tip - left).abs() < PARALLEL_DRIFT
        {
            first.0[0] -= 0.5;
            other.0[0] += 0.5;
        }
        let a = foot(first, ends[0]);
        let b = foot(other, ends[1]);
        if peak {
            let u = at(first, tip);
            let v = at(other, tip);
            if v[0] - u[0] < 1. {
                return Some(vec![a, [(u[0] + v[0]) / 2., tip], b]);
            }
            return Some(vec![a, u, v, b]);
        }
        return Some(vec![a, b]);
    }
    let mut out = centerline(&mut legs[0], left, tip, strip.drift)?;
    if peak {
        out.extend(centerline(&mut legs[1], tip, right, strip.drift)?);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RgbImage, TraceParams, profile::runs};
    use image::Rgb;

    #[test]
    fn a_stroke_extending_past_both_levels_is_not_one_peak() {
        let image = RgbImage::from_fn(9, 64, |x, y| {
            Rgb([if x == 4 && (10..=52).contains(&y) {
                0
            } else {
                255
            }; 3])
        });
        let sample = |x: i64, y: i64| {
            image
                .get_pixel_checked(x as u32, y as u32)
                .map_or(0., |p| 1. - f32::from(p[0]) / 255.)
        };
        let column = runs((0..64).map(|y| (y, sample(4, y))), &TraceParams::default());
        let strip = Strip {
            runs: &column,
            first: 4,
            width: 1.,
            drift: 0.,
            sample: &sample,
        };
        assert!(fit(strip, [([3., 30.], 0.), ([5., 40.], 0.)]).is_none());
    }

    #[test]
    fn a_faint_cross_section_cannot_support_a_steep_side() {
        let image = RgbImage::from_fn(12, 54, |x, y| {
            let center = 2. + f64::from(y) / 8.;
            let mut coverage = (1. - (f64::from(x) - center).abs()).max(0.);
            if y == 25 {
                coverage *= 0.10;
            }
            Rgb([(255. * (1. - coverage)).round() as u8; 3])
        });
        let sample = |x: i64, y: i64| {
            image
                .get_pixel_checked(x as u32, y as u32)
                .map_or(0., |p| 1. - f32::from(p[0]) / 255.)
        };
        let params = TraceParams {
            weak_threshold: 0.01,
            ..Default::default()
        };
        let columns: Vec<_> = (2..=9)
            .flat_map(|x| runs((0..54).map(|y| (y, sample(x, y))), &params))
            .collect();
        let strip = Strip {
            runs: &columns,
            first: 2,
            width: 1.,
            drift: 0.,
            sample: &sample,
        };
        assert!(slopes(strip, [Some(([2., 2.], 0.)), Some(([9., 52.], 0.))]).is_none());
    }
}
