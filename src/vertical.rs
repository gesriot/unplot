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
fn on_ink(path: &[Point], sample: &impl Fn(i64, i64) -> f32) -> bool {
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
    missing <= 0.015 * total + 1.
}

fn supported(
    path: &[Point],
    runs: &[Run],
    s: i64,
    width: f64,
    max_missed: f64,
    sample: &impl Fn(i64, i64) -> f32,
) -> bool {
    if !on_ink(path, sample) {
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
    // On a two-sided peak the transverse centroid can lie between both
    // branches, particularly near the cap. The forward check still applies.
    missed <= votes * max_missed + 2.
}

// Suppress subpixel kinks between consecutive portions of the same riser.
fn simplify_risers(part: &mut Vec<Point>, drift: f64) {
    part.dedup();
    let mut used = 0;
    for i in 0..part.len() {
        let c = part[i];
        while used >= 2 {
            let a = part[used - 2];
            let b = part[used - 1];
            let dy = c[1] - a[1];
            let dx = c[0] - a[0];
            if dy.abs() < 3. || (dx - drift * dy).abs() > 1.5 || (b[1] - a[1]) * (c[1] - b[1]) < 0.
            {
                break;
            }
            let offset = b[0] - a[0] - (b[1] - a[1]) * dx / dy;
            let first_dx = b[0] - a[0] - drift * (b[1] - a[1]);
            let last_dx = c[0] - b[0] - drift * (c[1] - b[1]);
            if offset.abs() > 0.5 || first_dx.abs().min(last_dx.abs()) > 0.25 {
                break;
            }
            used -= 1;
        }
        part[used] = c;
        used += 1;
    }
    part.truncate(used);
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
            let stationary = |j: usize, r: &Run| {
                let samples = [0.2, 0.5, 0.8].map(|f| {
                    transverse(
                        offset + j as i64,
                        r.lo + f * (r.hi - r.lo),
                        width.ceil() as i64,
                        &sample,
                    )
                });
                samples.iter().all(|&(x, m)| {
                    m > 0.2 && m < width.max(1.) + 0.8 && (x - samples[1].0).abs() < 0.65
                })
            };
            let mut stable = 0;
            let mut tested = 0;
            for (j, r) in runs.iter().enumerate().step_by((runs.len() / 128).max(1)) {
                if r.hi - r.lo >= 12. {
                    tested += 1;
                    stable += usize::from(stationary(j, r));
                }
            }
            let repeated = runs
                .windows(2)
                .filter(|p| {
                    tall(&p[0])
                        && tall(&p[1])
                        && (p[0].lo - p[1].lo).abs() < 0.8
                        && (p[0].hi - p[1].hi).abs() < 0.8
                })
                .count();
            let flat = !dense && repeated * 20 > runs.len()
                || tested > 0 && stable * 9 >= tested
                || runs
                    .windows(2)
                    .filter(|p| {
                        !tall(&p[0]) && !tall(&p[1]) && (p[0].center - p[1].center).abs() < 0.20
                    })
                    .count()
                    * 6
                    > runs.len();
            // A column on the flank can retain just a displaced piece of
            // the entering plateau. Include that fragment in the joint fit.
            let steep = |i: usize| {
                if tall(&runs[i]) {
                    return true;
                }
                !dense
                    && [-1_isize, 1].into_iter().any(|d| {
                        let neighbor = |k: isize| runs.get(i.checked_add_signed(k * d)?);
                        neighbor(-1).zip(neighbor(1)).is_some_and(|(a, b)| {
                            tall(a)
                                && !tall(b)
                                && (b.center - runs[i].center).abs() > width.max(1.) + 0.6
                        })
                    })
            };
            let mut i = 0;
            'strip: while i < runs.len() {
                let start = i;
                let r = runs[i];
                let s = offset + i as i64;
                i += 1;
                if !steep(start) {
                    part.push([s as f64, r.center]);
                    continue;
                }
                while i < runs.len() && steep(i) {
                    i += 1;
                }
                let left = part.last().map(|p| p[1]);
                let mut right = runs.get(i).map(|r| r.center);
                let height = runs[start..i]
                    .iter()
                    .map(|r| r.hi - r.lo)
                    .fold(0., f64::max);
                if !dense
                    && i - start >= 16
                    && flat
                    && left
                        .zip(right)
                        .is_some_and(|(l, r)| (l - r).abs() > 0.15 * height + width)
                {
                    // Opposing caps locate a common level when adjacent long
                    // staircases meet with no exposed horizontal between them.
                    let end = i;
                    for j in start + 1..end {
                        let (a, b) = (runs[j - 1], runs[j]);
                        let lo = a.lo.max(b.lo);
                        let hi = a.hi.min(b.hi);
                        let anchored = j >= 2
                            && (runs[j - 2].hi - a.hi)
                                .abs()
                                .min((runs[j - 2].lo - a.lo).abs())
                                < 0.65
                            || runs.get(j + 1).is_some_and(|r| {
                                (r.hi - b.hi).abs().min((r.lo - b.lo).abs()) < 0.65
                            });
                        if anchored
                            && tall(&a)
                            && tall(&b)
                            && (-width..1.5 * width + 0.5).contains(&(hi - lo))
                        {
                            i = j;
                            right = Some((lo + hi) / 2.);
                            break;
                        }
                    }
                }
                let strip = &runs[start..i];
                let baseline = |j: usize, dir: isize, y: f64| {
                    let x = (offset + j as i64) as f64;
                    let get = |k: isize| {
                        runs.get(j.checked_add_signed(k * dir)?)
                            .filter(|r| !tall(r))
                            .map(|r| r.center)
                    };
                    if let (Some(v), Some(w), Some(z)) = (get(1), get(2), get(3)) {
                        let slope = (z - v) / 2.;
                        if (v + z - 2. * w).abs() < 0.65 && slope.abs() < 1.5 {
                            return ([x, v - slope], slope * dir as f64);
                        }
                    }
                    ([x, y], 0.)
                };
                let ends = [
                    left.map(|y| baseline(start - 1, -1, y)),
                    right.map(|y| baseline(i, 1, y)),
                ];
                if !dense || flat {
                    let optical = ends[0].zip(ends[1]).and_then(|(l, r)| {
                        crate::limbs::fit(strip, s, [l, r], width, &sample, drift)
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
                    let peak = optical.as_ref().is_some_and(|p| {
                        left.zip(right).is_some_and(|(a, b)| {
                            let depth = p.iter().map(|v| (v[1] - a).abs()).fold(0., f64::max);
                            (a - b).abs() < 0.12 * depth
                                && p.iter().any(|v| {
                                    v[1] < a.min(b) - 2. * width || v[1] > a.max(b) + 2. * width
                                })
                        })
                    });
                    let optical = optical.filter(|path| {
                        supported(
                            path,
                            strip,
                            s,
                            width,
                            if peak && path.len() <= 4 { 0.08 } else { 0.025 },
                            &sample,
                        )
                    });
                    if let Some(path) = optical.as_ref()
                        && (!steps || peak && path.len() == 3)
                    {
                        part.extend_from_slice(path);
                        continue;
                    }
                    if flat && strip.len() <= 160 {
                        let before = part.len();
                        if crate::stairs::fit(&mut part, strip, s, right, width, &sample, drift)
                            && supported(&part[before..], strip, s, width, 0.025, &sample)
                        {
                            continue;
                        }
                        part.truncate(before);
                    }
                    if let Some(path) = optical {
                        part.extend(path);
                        continue;
                    }
                }
                if (!dense || strip.len() <= 32)
                    && let Some(path) = crate::limbs::slopes(strip, s, ends, width, &sample)
                    && (!dense || supported(&path, strip, s, width, 0.08, &sample))
                {
                    part.extend(path);
                    continue;
                }
                if (flat || left.is_none() || right.is_none()) && (2..=32).contains(&strip.len()) {
                    // At an open end either cap can be the incident level.
                    let caps = |y: Option<f64>, r: Run| {
                        if let Some(y) = y {
                            [Some(y), None]
                        } else {
                            [Some(r.lo + width / 2.), Some(r.hi - width / 2.)]
                        }
                    };
                    for a in caps(left, strip[0]).into_iter().flatten() {
                        for b in caps(right, strip[strip.len() - 1]).into_iter().flatten() {
                            if let Some(p) =
                                crate::stairs::ridges(strip, s, [a, b], width, &sample, drift)
                                && if p.len() == 2 {
                                    on_ink(&p, &sample)
                                } else {
                                    supported(&p, strip, s, width, 0.24, &sample)
                                }
                            {
                                part.extend(p);
                                continue 'strip;
                            }
                        }
                    }
                }
                let mut cursor = start;
                while cursor < i {
                    let j = cursor;
                    let r = runs[j];
                    cursor += 1;
                    let eps = width.max(1.) + 2.;
                    let merge = flat
                        || (runs.len() <= 32
                            && r.hi - r.lo > 12. * width
                            && (stable > 0 || repeated >= 2));
                    while merge
                        && cursor < i
                        && (runs[cursor].lo - r.lo).abs() < eps
                        && (runs[cursor].hi - r.hi).abs() < eps
                        && (cursor - j) as f64 <= width.ceil() + 1.
                    {
                        cursor += 1;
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
            simplify_risers(&mut part, drift);
            parts.push(part.into_iter().map(|p| frame.to_pixel(p)).collect());
        }
        offset += group.len() as i64;
    }
    parts
}
