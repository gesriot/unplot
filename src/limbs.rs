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

pub(crate) fn fit(
    runs: &[Run],
    s: i64,
    left: f64,
    right: f64,
    width: f64,
    sample: &impl Fn(i64, i64) -> f32,
    drift: f64,
) -> Option<Vec<Point>> {
    let low = runs.iter().map(|r| r.lo).fold(f64::INFINITY, f64::min) + width / 2.;
    let high = runs.iter().map(|r| r.hi).fold(f64::NEG_INFINITY, f64::max) - width / 2.;
    let (below, above) = (left.min(right) - low, high - left.max(right));
    let tol = (width + 0.4).max(1.5);
    if below > tol && above > tol {
        return None;
    }
    let tip = if below > tol {
        low
    } else if above > tol {
        high
    } else {
        right
    };
    let peak = tip != right;
    let mut legs = [Vec::new(), Vec::new()];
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
                mass += w;
                moment += w * x as f64;
            } else if mass > 0. {
                if mass > 0.2 {
                    lobes.push((moment / mass, mass));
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
            let (x, m) = lobes[0];
            let h = if expected == 2 {
                (m - width).max(0.) / 2.
            } else {
                0.
            };
            (x - h, x + h)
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
