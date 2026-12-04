// A vertical limb has a narrow transverse stroke and repeated ordinates in
// neighboring columns. Its optical flanks locate its center between pixels.
use crate::{Frame, profile::Run};

type Point = [f64; 2];

fn transverse(s: i64, t: f64, radius: i64, sample: &impl Fn(i64, i64) -> f32) -> (f64, f64) {
    let t = t.round() as i64;
    let mut left = s;
    let mut right = s;
    // Stop at a clear trough between neighboring strokes, even inside
    // the measurement window. A merged pair still exposes one outer flank.
    for dir in [-1_i64, 1] {
        let mut prev = f64::from(sample(s, t));
        for d in 1..=radius + 2 {
            let x = s + dir * d;
            let a = f64::from(sample(x, t));
            if a < 0.018 || (d > 1 && prev < 0.5 && a > prev + 0.12) {
                break;
            }
            if dir < 0 {
                left = x;
            } else {
                right = x;
            }
            prev = a;
        }
    }
    let (mut mass, mut moment) = (0., 0.);
    for x in left..=right {
        let a = f64::from(sample(x, t));
        mass += a;
        moment += a * x as f64;
    }
    if mass <= 0. {
        return (s as f64, 0.);
    }
    let x = moment / mass;
    (x, mass)
}

#[derive(Clone, Copy)]
struct Limb {
    low: Point,
    high: Point,
}

// Move from an exposed edge towards the pen center along its inward normal.
// On the side of a neighboring steep spike that correction is mostly in X.
fn cap(
    runs: &[Run],
    j: usize,
    x: i64,
    width: f64,
    upper: bool,
    sample: &impl Fn(i64, i64) -> f32,
) -> Point {
    let sign = if upper { 1. } else { -1. };
    let edge = |r: &Run| if upper { r.hi } else { -r.lo };
    let z = edge(&runs[j]);
    let a = edge(&runs[j.saturating_sub(1)]);
    let b = edge(&runs[(j + 1).min(runs.len() - 1)]);
    let radius = (width / 2.).clamp(0.6, 2.5);
    let wanted = z - radius;
    // Fit the circular cap inside the observed envelope of adjacent columns.
    let mut best = (f64::INFINITY, 0., wanted);
    for k in -6..=6 {
        let dx = f64::from(k) / 4.;
        let pos = j as f64 + dx;
        let left = (pos - radius).floor().max(0.) as usize;
        let right = ((pos + radius).ceil() as usize + 1).min(runs.len());
        let mut level = wanted;
        for (i, run) in runs.iter().enumerate().take(right).skip(left) {
            let d = i as f64 - pos;
            if d.abs() < radius {
                level = level.min(edge(run) - (radius * radius - d * d).sqrt());
            }
        }
        let cost = dx * dx + (wanted - level).powi(2);
        if cost < best.0 {
            best = (cost, dx, level);
        }
    }
    let (center, _) = transverse(x, sign * wanted, width.ceil() as i64, sample);
    let limit = radius.clamp(0.8, 1.8);
    let measured = (center - x as f64).clamp(-limit, limit);
    let dy = best.2 - wanted;
    let dx = if dy.abs() < 1.5 {
        (measured + best.1) / 2.
    } else {
        measured
    };
    let slope = (b - a) / 2.;
    let normal = radius * slope / slope.hypot(1.);
    [
        x as f64 + (3. * dx + normal) / 4.,
        sign * (wanted + dy.max(-width.min(2.))),
    ]
}

// Test each proposed limb against the selected pigment before replacing
// the column observations. An unrelated edge can have a convincing center.
fn supported(
    path: &[Point],
    runs: &[Run],
    s: i64,
    width: f64,
    sample: &impl Fn(i64, i64) -> f32,
) -> bool {
    if path.len() < 2 {
        return false;
    }
    let mut missing = 0.;
    let mut total = 0.;
    for p in path.windows(2) {
        let [a, b] = [p[0], p[1]];
        let length = (b[0] - a[0]).hypot(b[1] - a[1]);
        let n = (length / 2.).ceil().clamp(1., 20.) as usize;
        for j in 0..n {
            let u = (j as f64 + 0.5) / n as f64;
            let x = a[0] + u * (b[0] - a[0]);
            let y = a[1] + u * (b[1] - a[1]);
            let i = x.round() as i64;
            let t = y.round() as i64;
            if sample(i, t) < 0.12 && sample(if x > i as f64 { i + 1 } else { i - 1 }, t) < 0.2 {
                missing += length / n as f64;
            }
        }
        total += length;
    }
    if missing > 0.015 * total + 1. {
        return false;
    }
    // Each exposed transverse center should be explained by a nearby limb.
    let (mut missed, mut votes) = (0., 0.);
    for (i, r) in runs.iter().enumerate() {
        let x = s + i as i64;
        let length = r.hi - r.lo;
        for k in 1..=7 {
            let y = r.lo + length * k as f64 / 8.;
            let (center, m) = transverse(x, y, width.ceil() as i64, sample);
            if m < 0.2 {
                continue;
            }
            let isolated = m <= width.max(1.) + 0.65 && (center - x as f64).abs() <= width.max(1.);
            let (center, tolerance) = if isolated {
                (center, 0.82)
            } else if sample(x, y.round() as i64) > 0.55 {
                (x as f64, width.max(1.) / 2. + 0.3)
            } else {
                continue;
            };
            let close = path.windows(2).any(|v| {
                let (a, b) = (v[0], v[1]);
                let dx = b[0] - a[0];
                let dy = b[1] - a[1];
                let denom = dx * dx + dy * dy;
                let u = (((center - a[0]) * dx + (y - a[1]) * dy) / denom.max(1e-9)).clamp(0., 1.);
                (center - a[0] - u * dx).hypot(y - a[1] - u * dy) < tolerance
            });
            votes += length;
            if !close {
                missed += length;
            }
        }
    }
    missed <= votes * 0.025 + 2.
}

pub(crate) fn polylines(
    selected: &[Option<Run>],
    first: i64,
    frame: &Frame,
    width: f64,
    sample: impl Fn(i64, i64) -> f32,
    drift: f64,
) -> Vec<Vec<Point>> {
    let mut parts = Vec::new();
    let mut offset = first;
    let tall = |r: &Run| r.hi - r.lo > (1.8 * width + 0.8).max(2.6);
    for group in selected.chunk_by(|a, b| a.is_some() == b.is_some()) {
        if group[0].is_some() {
            let runs: Vec<_> = group.iter().flatten().copied().collect();
            let mut part = Vec::new();

            let dense = runs.iter().filter(|r| tall(r)).count() * 4 > runs.len() * 3;
            let mut stable = 0;
            let mut tested = 0;
            for (j, r) in runs.iter().enumerate().step_by((runs.len() / 128).max(1)) {
                if r.hi - r.lo < 12. {
                    continue;
                }
                tested += 1;
                let samples = [0.2, 0.5, 0.8].map(|f| {
                    transverse(
                        offset + j as i64,
                        r.lo + f * (r.hi - r.lo),
                        width.ceil() as i64,
                        &sample,
                    )
                });
                if samples.iter().all(|&(x, m)| {
                    m > 0.2 && m < width.max(1.) + 0.8 && (x - samples[1].0).abs() < 0.65
                }) {
                    stable += 1;
                }
            }
            let flat = tested > 0 && stable * 9 >= tested
                || runs
                    .windows(2)
                    .filter(|p| {
                        !tall(&p[0]) && !tall(&p[1]) && (p[0].center - p[1].center).abs() < 0.20
                    })
                    .count()
                    * 6
                    > runs.len();
            let mut i = 0;
            while i < runs.len() {
                let start = i;
                let r = runs[i];
                let s = offset + i as i64;
                i += 1;
                if !tall(&r) {
                    part.push([s as f64, r.center]);
                    continue;
                }
                while i < runs.len() && tall(&runs[i]) {
                    i += 1;
                }
                let strip = &runs[start..i];
                let right = runs.get(i).map(|r| r.center);
                let left = part.last().map(|p| p[1]);
                if !dense || flat {
                    let optical = left.zip(right).and_then(|(a, b)| {
                        crate::limbs::fit(strip, s, a, b, width, &sample, drift)
                    });
                    let anchored = |v: Option<&Run>, level: Option<f64>| {
                        v.zip(level)
                            .is_some_and(|(r, h)| (r.center - h).abs() < 0.25)
                    };
                    let steps = flat
                        && strip.len() > 2
                        && anchored(start.checked_sub(2).and_then(|j| runs.get(j)), left)
                        && anchored(runs.get(i + 1), right)
                        && left.zip(right).is_some_and(|(a, b)| (a - b).abs() > width);
                    if !steps
                        && let Some(ref path) = optical
                        && supported(path, strip, s, width, &sample)
                    {
                        part.extend_from_slice(path);
                        continue;
                    }
                    if flat && strip.len() <= 160 {
                        let before = part.len();
                        if crate::stairs::fit(&mut part, strip, s, right, width, &sample, drift)
                            && supported(&part[before..], strip, s, width, &sample)
                        {
                            continue;
                        }
                        part.truncate(before);
                    }
                    if steps
                        && let Some(ref path) = optical
                        && supported(path, strip, s, width, &sample)
                    {
                        part.extend_from_slice(path);
                        continue;
                    }
                }
                let mut cursor = start;
                while cursor < i {
                    let j = cursor;
                    let r = runs[j];
                    cursor += 1;
                    if flat {
                        let eps = (width * 0.65 + 0.7).max(1.2);
                        while cursor < i
                            && (runs[cursor].lo - r.lo).abs() < eps
                            && (runs[cursor].hi - r.hi).abs() < eps
                            && (cursor - j) as f64 <= width.ceil() + 1.
                        {
                            cursor += 1;
                        }
                    }
                    let x = (offset + j as i64) as f64;
                    let mut l = Limb {
                        low: [x, r.lo + width / 2.],
                        high: [x, r.hi - width / 2.],
                    };
                    if dense && !flat {
                        l.low = cap(&runs, j, x as i64, width, false, &sample);
                        l.high = cap(&runs, j, x as i64, width, true, &sample);
                    }
                    if cursor - j > 1 {
                        let anchor = x + (cursor - j - 1) as f64 / 2.;
                        let m = transverse(
                            anchor.round() as i64,
                            r.center,
                            width.ceil() as i64,
                            &sample,
                        )
                        .0;
                        let center = m.clamp(anchor - 0.55, anchor + 0.55);
                        l.low[0] = center;
                        l.high[0] = center;
                    }
                    let reverse = part.last().map_or_else(
                        || {
                            runs.get(cursor).is_some_and(|r| {
                                (l.low[1] - r.center).abs() < (l.high[1] - r.center).abs()
                            })
                        },
                        |p| (p[1] - l.high[1]).abs() < (p[1] - l.low[1]).abs(),
                    );
                    let (a, b) = if reverse {
                        (l.high, l.low)
                    } else {
                        (l.low, l.high)
                    };
                    part.push(a);
                    part.push(b);
                }
            }
            if !dense || flat {
                crate::limbs::order(&mut part, drift);
            }
            parts.push(part.into_iter().map(|p| frame.to_pixel(p)).collect());
        }
        offset += group.len() as i64;
    }
    parts
}
