// In a steep portion of a single-valued curve, a horizontal scan sees one
// crossing on a slope and two below the cap of an isolated peak.
use crate::profile::Run;
type Point = [f64; 2];

pub(crate) fn order(rows: &mut [Point], drift: f64) -> usize {
    // Pool adjacent violations of increasing X. This averages the varying
    // raster phase on a vertical without introducing a backward traversal.
    let mut blocks: Vec<(f64, usize)> = Vec::new();
    for p in rows.iter() {
        blocks.push((p[0] - drift * p[1], 1));
        while blocks.len() > 1 {
            let i = blocks.len() - 1;
            let (a, n) = blocks[i - 1];
            let (b, m) = blocks[i];
            if a / n as f64 <= b / m as f64 {
                break;
            }
            blocks.pop();
            blocks[i - 1] = (a + b, n + m);
        }
    }
    let mut i = 0;
    let mut bad = 0;
    for (sum, n) in blocks {
        let x = sum / n as f64;
        for p in &mut rows[i..i + n] {
            bad += usize::from((x + drift * p[1] - p[0]).abs() > 0.8);
            p[0] = x + drift * p[1];
        }
        i += n;
    }
    bad
}

fn centerline(rows: &mut [Point], from: f64, to: f64, drift: f64) -> Option<Vec<Point>> {
    if rows.is_empty() {
        return None;
    }
    if from > to {
        rows.reverse();
    }
    let bad = order(rows, drift);
    for p in rows.iter_mut() {
        p[0] -= drift * p[1];
    }
    if bad * 12 > rows.len() + 8 {
        return None;
    }
    let n = rows.len();
    let trim = (n / 10).min(3);
    let first = rows[trim];
    let last = rows[n - 1 - trim];
    if last[0] - first[0] < 0.42 {
        let x = rows[n / 2][0];
        return Some(vec![[x + drift * from, from], [x + drift * to, to]]);
    }
    let k = (n / 5).clamp(1, 5).min(n - 1);
    let extrapolate = |a: Point, b: Point, y: f64| {
        let dx = if a[1] == b[1] {
            0.
        } else {
            (y - a[1]) * (b[0] - a[0]) / (b[1] - a[1])
        };
        [a[0] + dx.clamp(-1.5, 1.5), y]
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
        if dy.abs() < 0.1 {
            continue;
        }
        let mut best = (0.25, 0);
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
    if rows.len() < 4 {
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
    let errors = rows
        .iter()
        .filter(|p| (p[0] - mean[0] - slope * (p[1] - mean[1])).abs() > 0.60)
        .count();
    let end = (rows.len() / 16).clamp(1, 8);
    let biased = [&rows[..end], &rows[rows.len() - end..]]
        .iter()
        .any(|band| {
            band.iter()
                .map(|p| p[0] - mean[0] - slope * (p[1] - mean[1]))
                .sum::<f64>()
                .abs()
                > 0.42 * end as f64
        });
    (errors * 16 <= rows.len() && !biased).then_some((mean, slope))
}

fn at((p, slope): (Point, f64), y: f64) -> Point {
    [p[0] + slope * (y - p[1]), y]
}

// Intersect X(Y) on the limb with Y(X) on the incident baseline.
fn foot(line: (Point, f64), ([x, y], slope): (Point, f64)) -> Point {
    let denom = 1. - slope * line.1;
    if denom.abs() < 0.25 {
        return at(line, y);
    }
    let offset = (at(line, y)[0] - x) / denom;
    [x + offset, y + slope * offset]
}

// A tilted stroke translates a single transverse section across successive
// rows. This also works at an open end where there is no adjoining plateau.
fn slope(
    runs: &[Run],
    first: i64,
    levels: [Option<(Point, f64)>; 2],
    width: f64,
    sample: &impl Fn(i64, i64) -> f32,
) -> Option<[Point; 2]> {
    if runs.len() < 3 {
        return None;
    }
    let last = runs.last()?;
    let sign = (last.center - runs[0].center).signum();
    if runs
        .windows(2)
        .any(|w| (w[1].center - w[0].center) * sign < -width)
    {
        return None;
    }
    let bottom = runs.iter().map(|r| r.lo).fold(f64::INFINITY, f64::min) + width / 2.;
    let top = runs.iter().map(|r| r.hi).fold(f64::NEG_INFINITY, f64::max) - width / 2.;
    let [a, b] = if sign > 0. {
        [bottom, top]
    } else {
        [top, bottom]
    };
    let a = levels[0].map_or(a, |(p, _)| p[1]);
    let b = levels[1].map_or(b, |(p, _)| p[1]);
    if sign * (b - a) < 6. * width.max(1.) {
        return None;
    }
    let mut rows = Vec::new();
    for y in a.min(b).ceil() as i64..=a.max(b).floor() as i64 {
        let u = (y as f64 - a) / (b - a);
        if !(0.10..=0.90).contains(&u) {
            continue;
        }
        let mut mass = 0.;
        let mut moment = 0.;
        for (j, r) in runs.iter().enumerate() {
            if r.start - 1. <= y as f64 && y as f64 <= r.end + 1. {
                let x = first + j as i64;
                let w = f64::from(sample(x, y));
                mass += w;
                moment += w * x as f64;
            }
        }
        if mass < 0.15 || mass > 2. * width.max(1.) + 1.5 {
            return None;
        }
        rows.push([moment / mass, y as f64]);
    }
    let line = straight(&rows)?;
    let ends = [
        levels[0].map_or(at(line, a), |base| foot(line, base)),
        levels[1].map_or(at(line, b), |base| foot(line, base)),
    ];
    let dx = ends[1][0] - ends[0][0];
    let margin = width.max(1.);
    (dx > 1.2
        && ends[0][0] >= first as f64 - margin
        && ends[1][0] <= first as f64 + runs.len() as f64 - 1. + margin)
        .then_some(ends)
}

// A reversal of the column centers separates two incident straight limbs.
pub(crate) fn slopes(
    runs: &[Run],
    first: i64,
    ends: [Option<(Point, f64)>; 2],
    width: f64,
    sample: &impl Fn(i64, i64) -> f32,
) -> Option<Vec<Point>> {
    let turn = runs
        .windows(3)
        .position(|w| (w[1].center - w[0].center) * (w[1].center - w[2].center) > 0.);
    let Some(mid) = turn.map(|j| j + 1) else {
        return slope(runs, first, ends, width, sample).map(Vec::from);
    };
    let [a, u] = slope(&runs[..=mid], first, [ends[0], None], width, sample)?;
    let [v, b] = slope(
        &runs[mid..],
        first + mid as i64,
        [None, ends[1]],
        width,
        sample,
    )?;
    if (u[0] - v[0]).hypot(u[1] - v[1]) >= width + 1. {
        return None;
    }
    let ku = (u[0] - a[0]) / (u[1] - a[1]);
    let kv = (v[0] - b[0]) / (v[1] - b[1]);
    if (ku - kv).abs() < 0.001 {
        return None;
    }
    let dir = (u[1] - a[1]).signum();
    let delta = (v[0] + kv * (u[1] - v[1]) - u[0]) / (ku - kv);
    let y = u[1] + dir * (dir * delta).clamp(0., width);
    let tip = [(u[0] + ku * (y - u[1]) + v[0] + kv * (y - v[1])) / 2., y];
    Some(vec![a, tip, b])
}

pub(crate) fn fit(
    runs: &[Run],
    s: i64,
    ends: [(Point, f64); 2],
    width: f64,
    sample: &impl Fn(i64, i64) -> f32,
    drift: f64,
) -> Option<Vec<Point>> {
    let [([_, left], _), ([_, right], _)] = ends;
    let low = runs.iter().map(|r| r.lo).fold(f64::INFINITY, f64::min) + width / 2.;
    let high = runs.iter().map(|r| r.hi).fold(f64::NEG_INFINITY, f64::max) - width / 2.;
    let (below, above) = (left.min(right) - low, high - left.max(right));
    let tol = (width + 0.4).max(1.5);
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
        let radius = width / 2.;
        let edge = tip + dir as f64 * radius;
        let inside = edge.round() as i64 - 2 * dir;
        let mut end = inside as f64 - dir as f64 / 2.;
        // If the sampling columns and the axes differ, the tip can lean
        // beyond the column containing the incident baseline.
        let extension = if drift.abs() > 0.001 {
            (edge - left).abs().ceil() as i64
        } else {
            6
        };
        let mut reached = 0;
        for k in 0..=extension.max(6) {
            let y = inside + dir * k;
            let shift = (drift * (y as f64 - left)).round() as i64;
            let mass: f64 = (s + shift - 1..=s + shift + runs.len() as i64)
                .map(|x| f64::from(sample(x, y)))
                .sum();
            if mass < 0.10 || k > 5 && mass > 2. * width.max(1.) + 1. {
                break;
            }
            end += dir as f64 * (mass / width.max(0.5)).min(1.);
            reached = k;
        }
        let extension = if reached > 5 {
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
    let between = |y: f64, a: f64, b: f64| {
        y > a.min(b) + width / 2. + 0.35 && y < a.max(b) - width / 2. - 0.35
    };
    for y in low.min(left).min(right).floor() as i64..=high.max(left).max(right).ceil() as i64 {
        let t = y as f64;
        let first = between(t, left, tip);
        let second = peak && between(t, tip, right);
        if !first && !second {
            continue;
        }
        total += 1;
        let mut lobes = Vec::new();
        let mut mass = 0.;
        let mut moment = 0.;
        let mut lo = 0.;
        let mut hi = 0.;
        for j in -1..=runs.len() as i64 + 1 {
            let x = s + j;
            let w = if j <= runs.len() as i64
                && (j < 0
                    || j >= runs.len() as i64
                    || runs[j as usize].start - 1. <= t && runs[j as usize].end + 1. >= t)
            {
                f64::from(sample(x, y))
            } else {
                0.
            };
            if w > 0.045 {
                if mass == 0. {
                    lo = x as f64 + 0.5 - w.min(1.);
                }
                hi = x as f64 - 0.5 + w.min(1.);
                mass += w;
                moment += w * x as f64;
            } else if mass > 0. {
                if mass > 0.2 {
                    lobes.push((moment / mass, mass, lo, hi));
                }
                mass = 0.;
                moment = 0.;
            }
        }
        let expected = usize::from(first) + usize::from(second);
        if lobes.is_empty()
            || lobes.len() > expected
            || lobes.iter().map(|p| p.1).sum::<f64>()
                > expected as f64 * (width.max(1.) + 1.2) + 0.8
        {
            bad += 1;
            continue;
        }
        let (l, r) = if lobes.len() == 2 {
            (lobes[0].0, lobes[1].0)
        } else {
            let (x, _, lo, hi) = lobes[0];
            // A binary footprint includes both partially touched edge pixels.
            // Their unknown phases contribute one extra pixel on average.
            let opaque =
                (hi - lo - lobes[0].1).abs() < 0.08 && (width - width.round()).abs() < 0.12;
            if expected == 2 && hi - lo > width + 0.9 {
                binary_rows += usize::from(opaque && width >= 2.);
                (lo + width / 2., hi - width / 2.)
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
    if total == 0 || bad * 12 > total + 8 {
        return None;
    }
    let first_line = straight(&legs[0]);
    let second_line = straight(&legs[1]);
    if let Some(first) = first_line
        && (peak && second_line.is_some() || !peak && (left - right).abs() * first.1.abs() > 1.)
    {
        let mut first = first;
        let mut other = second_line.unwrap_or(first);
        if binary_rows * 4 > total * 3 && (first.1 - other.1).abs() * (tip - left).abs() < 0.8 {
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
    let mut out = centerline(&mut legs[0], left, tip, drift)?;
    if peak {
        let mut other = centerline(&mut legs[1], tip, right, drift)?;
        let a = out.last_mut()?;
        if other[0][0] - a[0] < 0.65 {
            a[0] = (a[0] + other[0][0]) / 2.;
            other.remove(0);
        }
        out.extend(other);
    }
    Some(out)
}
