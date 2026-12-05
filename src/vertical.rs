// A vertical limb has a narrow transverse stroke and repeated ordinates in
// neighboring columns. Its optical flanks locate its center between pixels.
use crate::{
    Frame,
    profile::{Run, Strip, centroid},
};
use rstar::{PointDistance, primitives::Line};

const MIN_RISER_SPAN: f64 = 3.; // Only a resolved vertical run can absorb a redundant knee.
const RISER_DRIFT: f64 = 1.5; // A vertical run stays within a narrow lattice column.
const CAP_SHIFT: f64 = 1.5; // The fitted cap and the transverse estimate should indicate the same row.
const MAX_MERGE_SHIFT: f64 = 0.55; // Neighboring sides can displace an integrated center by half a pixel.
const MAX_INK_SAMPLES: f64 = 20.; // Sample the length of each candidate limb at several independent positions.
const MAX_STAIR_COLUMNS: usize = 32; // Resolve separate optical ridges within short groups of dense columns.
const MIN_STAIRCASE: usize = 16; // Touching staircases occupy many consecutive columns.
const MIN_TEST_HEIGHT: f64 = 12.; // A tall side leaves room for independent transverse samples.
const NEXT_PIGMENT: f32 = 0.2; // An adjacent covered pixel can corroborate the same stroke.
const NEAR_PIGMENT: f32 = 0.12; // A segment may sample the faint side of a subpixel stroke.
const SOLID_CENTER: f32 = 0.55; // A merged section needs a visible central pixel.
const FIT_MISSING: f64 = 0.015; // Short sampling holes are permitted along a painted limb.
const CENTER_ERROR: f64 = 0.82; // Subpixel centers on an isolated limb agree to within a pixel.
const MISSED_RIDGES: f64 = 0.24; // Overlapping quantized risers hide a larger share of their centers.
const MISSED_PEAK: f64 = 0.08; // At a merged peak the centroid can lie between both slopes.
const MISSED_SINGLE: f64 = 0.025; // An isolated limb accounts for nearly all visible cross sections.
const PEAK_BASE_SHARE: f64 = 0.12; // The two feet of a sharp peak lie near the same level.
const ANCHOR_NOISE: f64 = 0.25; // Adjacent quiet columns corroborate an incident plateau.
const LEVEL_NOISE: f64 = 0.20; // A short horizontal plateau has nearly constant centers.
const LEVEL_REPEAT: f64 = 0.8; // Two sampled tall runs may represent the same antialiased side.
const PLATEAU_SLOPE: f64 = 1.5; // Extrapolate a plateau only while its slope is resolved by columns.
const LEVEL_DRIFT: f64 = 0.65; // Adjacent plateau edges can differ by less than a pixel.
const MAX_CENTER_DRIFT: f64 = 0.65; // Quantized centers on a straight limb can move by a fraction of a pixel.
const MIN_SECTION_MASS: f64 = 0.2; // An exposed cross section needs at least a fifth of a pixel of pigment.
const TROUGH_RISE: f64 = 0.12; // A renewed rise across a pale trough belongs to the next stroke.
const MIN_FLANK_INK: f64 = 0.018; // Below this coverage the pen flank ends.
type Point = [f64; 2];

fn transverse(s: i64, t: f64, radius: i64, sample: &dyn Fn(i64, i64) -> f32) -> (f64, f64) {
    let t = t.round() as i64;
    const HALF_COVERED: f64 = 0.5; // A pale trough separates the near flank from its neighbor.
    let flank = |dir| {
        let mut prev = f64::from(sample(s, t));
        for d in 1..=radius + 2 {
            let a = f64::from(sample(s + dir * d, t));
            if a < MIN_FLANK_INK || (d > 1 && prev < HALF_COVERED && a > prev + TROUGH_RISE) {
                return s + dir * (d - 1);
            }
            prev = a;
        }
        s + dir * (radius + 2)
    };
    let (left, right) = (flank(-1), flank(1));
    centroid((left..=right).map(|x| (x, f64::from(sample(x, t))))).unwrap_or((s as f64, 0.))
}

// Move from an exposed edge towards the pen center along its inward normal.
// On the side of a neighboring steep spike that correction is mostly in X.
fn cap(
    runs: &[Run],
    j: usize,
    x: i64,
    width: f64,
    upper: bool,
    sample: &dyn Fn(i64, i64) -> f32,
) -> Point {
    let sign = if upper { 1. } else { -1. };
    let edge = |r: &Run| if upper { r.hi } else { -r.lo };
    let z = edge(&runs[j]);
    let a = edge(&runs[j.saturating_sub(1)]);
    let b = edge(&runs[(j + 1).min(runs.len() - 1)]);
    let radius = (width / 2.).clamp(0.6, 2.5); // The visible cap spans a few source pixels.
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
    let limit = radius.clamp(0.8, 1.8); // A neighboring flank bounds the transverse correction.
    let measured = (center - x as f64).clamp(-limit, limit);
    let dy = best.2 - wanted;
    let dx = if dy.abs() < CAP_SHIFT {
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
fn on_ink(path: &[Point], sample: &dyn Fn(i64, i64) -> f32) -> bool {
    if path.len() < 2 {
        return false;
    }
    let mut missing = 0.;
    let mut total = 0.;
    for p in path.windows(2) {
        let [a, b] = [p[0], p[1]];
        let length = (b[0] - a[0]).hypot(b[1] - a[1]);
        let n = (length / 2.).ceil().clamp(1., MAX_INK_SAMPLES) as usize;
        for j in 0..n {
            let u = (j as f64 + 0.5) / n as f64;
            let x = a[0] + u * (b[0] - a[0]);
            let y = a[1] + u * (b[1] - a[1]);
            let i = x.round() as i64;
            let t = y.round() as i64;
            if sample(i, t) < NEAR_PIGMENT
                && sample(if x > i as f64 { i + 1 } else { i - 1 }, t) < NEXT_PIGMENT
            {
                missing += length / n as f64;
            }
        }
        total += length;
    }
    missing <= FIT_MISSING * total + 1.
}

fn supported(strip: Strip<'_>, path: &[Point], max_missed: f64) -> bool {
    if !on_ink(path, strip.sample) {
        return false;
    }
    // Each exposed transverse center should be explained by a nearby limb.
    let max_single_mass = strip.width.max(1.) + 0.65; // One isolated pen has at most a pixel fringe.
    let merged_radius = strip.width.max(1.) / 2. + 0.3; // Merged centers can fall on either side of the core.
    let (mut missed, mut votes) = (0., 0.);
    for (i, r) in strip.runs.iter().enumerate() {
        let x = strip.first + i as i64;
        let length = r.hi - r.lo;
        for k in 1..=7 {
            let y = r.lo + length * k as f64 / 8.;
            let (center, m) = transverse(x, y, strip.width.ceil() as i64, strip.sample);
            if m < MIN_SECTION_MASS {
                continue;
            }
            let isolated = m <= max_single_mass && (center - x as f64).abs() <= strip.width.max(1.);
            let (center, tolerance) = if isolated {
                (center, CENTER_ERROR)
            } else if (strip.sample)(x, y.round() as i64) > SOLID_CENTER {
                (x as f64, merged_radius)
            } else {
                continue;
            };
            let close = path
                .windows(2)
                .any(|v| Line::new(v[0], v[1]).distance_2(&[center, y]) < tolerance * tolerance);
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
    const MAX_KNEE: f64 = 0.5; // A redundant knee lies within half a pixel of the common side.
    const AXIAL_KNEE: f64 = 0.25; // At least one adjoining edge is nearly axial.
    part.dedup();
    let mut used = 0;
    for i in 0..part.len() {
        let c = part[i];
        while used >= 2 {
            let a = part[used - 2];
            let b = part[used - 1];
            let dy = c[1] - a[1];
            let dx = c[0] - a[0];
            if dy.abs() < MIN_RISER_SPAN
                || (dx - drift * dy).abs() > RISER_DRIFT
                || (b[1] - a[1]) * (c[1] - b[1]) < 0.
            {
                break;
            }
            let offset = b[0] - a[0] - (b[1] - a[1]) * dx / dy;
            let first_dx = b[0] - a[0] - drift * (b[1] - a[1]);
            let last_dx = c[0] - b[0] - drift * (c[1] - b[1]);
            if offset.abs() > MAX_KNEE || first_dx.abs().min(last_dx.abs()) > AXIAL_KNEE {
                break;
            }
            used -= 1;
        }
        part[used] = c;
        used += 1;
    }
    part.truncate(used);
}

pub(crate) struct StrokePart {
    pub(crate) points: Vec<Point>,
    pub(crate) band: Vec<[f64; 3]>,
}

pub(crate) fn polylines(
    selected: &[Option<Run>],
    first: i64,
    frame: &Frame,
    width: f64,
    sample: impl Fn(i64, i64) -> f32,
    drift: f64,
) -> Vec<StrokePart> {
    let section = |s, t| transverse(s, t, width.ceil() as i64, &sample);
    let mut parts = Vec::new();
    let mut offset = first;
    let tall_height = (1.8 * width + 0.8).max(2.6); // A tall column exceeds a transverse footprint.
    let tall = |r: &Run| r.hi - r.lo > tall_height;
    for group in selected.chunk_by(|a, b| a.is_some() == b.is_some()) {
        if group[0].is_some() {
            let runs: Vec<_> = group.iter().flatten().copied().collect();
            let mut part = Vec::new();

            let dense_min = runs.len() * 3 / 4; // A dense group has tall sections in over three quarters of its columns.
            let dense = runs.iter().filter(|r| tall(r)).count() > dense_min;
            let stationary_mass = width.max(1.) + 0.8; // A single stationary flank tolerates a partial edge pixel.
            let stationary = |j: usize, r: &Run| {
                let samples =
                    [0.2, 0.5, 0.8].map(|f| section(offset + j as i64, r.lo + f * (r.hi - r.lo)));
                samples.iter().all(|&(x, m)| {
                    m > MIN_SECTION_MASS
                        && m < stationary_mass
                        && (x - samples[1].0).abs() < MAX_CENTER_DRIFT
                })
            };
            let mut stable = 0;
            let mut tested = 0usize;
            for (j, r) in runs.iter().enumerate().step_by((runs.len() / 128).max(1)) {
                if r.hi - r.lo >= MIN_TEST_HEIGHT {
                    tested += 1;
                    stable += usize::from(stationary(j, r));
                }
            }
            let (mut repeated, mut levels) = (0, 0);
            for pair in runs.windows(2) {
                let (a, b) = (&pair[0], &pair[1]);
                if tall(a) && tall(b) {
                    repeated +=
                        usize::from((a.lo - b.lo).abs().max((a.hi - b.hi).abs()) < LEVEL_REPEAT);
                } else if !tall(a) && !tall(b) && (a.center - b.center).abs() < LEVEL_NOISE {
                    levels += 1;
                }
            }
            let min_repeated = runs.len() / 20; // A few repeated tall sides identify a staircase.
            let min_stable = tested.div_ceil(9); // One stationary side in nine is evidence of a step.
            let min_quiet = runs.len() / 6; // Frequent quiet neighbors supply horizontal levels.
            let flat = !dense && repeated > min_repeated
                || tested > 0 && stable >= min_stable
                || levels > min_quiet;
            // A column on the flank can retain just a displaced piece of
            // the entering plateau. Include that fragment in the joint fit.
            let min_flank_jump = width.max(1.) + 0.6; // Adjacent short runs on a steep side clear the pen footprint.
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
                                && (b.center - runs[i].center).abs() > min_flank_jump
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
                // Opposed caps mark an intermediate level between touching staircases.
                if flat && !dense && i - start >= MIN_STAIRCASE {
                    let aligned =
                        |a: Run, b: Run| (a.hi - b.hi).abs().min((a.lo - b.lo).abs()) < LEVEL_DRIFT;
                    for (k, pair) in runs[start..i].windows(2).enumerate() {
                        let j = start + k + 1;
                        let (a, b) = (pair[0], pair[1]);
                        let (lo, hi) = (a.lo.max(b.lo), a.hi.min(b.hi));
                        if tall(&a)
                            && tall(&b)
                            && (-width..1.5 * width + 0.5).contains(&(hi - lo))
                            && (j >= 2 && aligned(runs[j - 2], a)
                                || runs.get(j + 1).is_some_and(|&r| aligned(b, r)))
                        {
                            i = j;
                            right = Some((lo + hi) / 2.);
                            break;
                        }
                    }
                }
                let strip = Strip {
                    runs: &runs[start..i],
                    first: s,
                    width,
                    drift,
                    sample: &sample,
                };
                let baseline = |j: usize, dir: isize, y: f64| {
                    let x = (offset + j as i64) as f64;
                    let get = |k: isize| {
                        runs.get(j.checked_add_signed(k * dir)?)
                            .filter(|r| !tall(r))
                            .map(|r| r.center)
                    };
                    if let (Some(v), Some(w), Some(z)) = (get(1), get(2), get(3)) {
                        let slope = (z - v) / 2.;
                        if (v + z - 2. * w).abs() < LEVEL_DRIFT && slope.abs() < PLATEAU_SLOPE {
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
                    let optical = ends[0]
                        .zip(ends[1])
                        .and_then(|(a, b)| crate::limbs::fit(strip, [a, b]));
                    let anchored = |v: Option<&Run>, level: Option<f64>| {
                        v.zip(level)
                            .is_some_and(|(r, h)| (r.center - h).abs() < ANCHOR_NOISE)
                    };
                    let steps = flat
                        && strip.runs.len() > 2
                        && anchored(start.checked_sub(2).and_then(|j| runs.get(j)), left)
                        && anchored(runs.get(i + 1), right)
                        && left.zip(right).is_some_and(|(a, b)| (a - b).abs() > width);
                    let peak = optical
                        .as_ref()
                        .zip(left.zip(right))
                        .is_some_and(|(p, (a, b))| {
                            let depth = p.iter().map(|v| (v[1] - a).abs()).fold(0., f64::max);
                            (a - b).abs() < PEAK_BASE_SHARE * depth
                                && p.iter().any(|v| {
                                    v[1] < a.min(b) - 2. * width || v[1] > a.max(b) + 2. * width
                                })
                        });
                    let optical = optical.filter(|path| {
                        let missed = if peak && path.len() <= 4 {
                            MISSED_PEAK
                        } else {
                            MISSED_SINGLE
                        };
                        supported(strip, path, missed)
                    });
                    if let Some(path) = optical.as_ref()
                        && (!steps || peak && path.len() == 3)
                    {
                        part.extend_from_slice(path);
                        continue;
                    }
                    if flat {
                        let before = part.len();
                        if crate::stairs::fit(strip, &mut part, right)
                            && supported(strip, &part[before..], MISSED_SINGLE)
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
                if (!dense || strip.runs.len() <= MAX_STAIR_COLUMNS)
                    && let Some(path) = crate::limbs::slopes(strip, ends)
                    && (!dense || supported(strip, &path, MISSED_PEAK))
                {
                    part.extend(path);
                    continue;
                }
                if (flat || left.is_none() || right.is_none())
                    && (2..=MAX_STAIR_COLUMNS).contains(&strip.runs.len())
                {
                    // Without an adjoining plateau either optical cap can start a riser.
                    let caps = |y: Option<f64>, r: Run| {
                        [
                            Some(y.unwrap_or(r.lo + width / 2.)),
                            y.is_none().then_some(r.hi - width / 2.),
                        ]
                        .into_iter()
                        .flatten()
                    };
                    for a in caps(left, runs[start]) {
                        for b in caps(right, runs[i - 1]) {
                            if let Some(p) = crate::stairs::ridges(strip, [a, b])
                                && if p.len() == 2 {
                                    on_ink(&p, &sample)
                                } else {
                                    supported(strip, &p, MISSED_RIDGES)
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
                    let eps = width.max(1.) + 2.; // Neighboring runs may share a side within its sampled flanks.
                    while flat
                        && cursor < i
                        && (runs[cursor].lo - r.lo).abs() < eps
                        && (runs[cursor].hi - r.hi).abs() < eps
                        && (cursor - j) as f64 <= width.ceil() + 1.
                    {
                        cursor += 1;
                    }
                    let x = (offset + j as i64) as f64;
                    let mut low = [x, r.lo + width / 2.];
                    let mut high = [x, r.hi - width / 2.];
                    if dense && !flat {
                        low = cap(&runs, j, x as i64, width, false, &sample);
                        high = cap(&runs, j, x as i64, width, true, &sample);
                    }
                    if cursor - j > 1 {
                        let anchor = x + (cursor - j - 1) as f64 / 2.;
                        let m = section(anchor.round() as i64, r.center).0;
                        let center = m.clamp(anchor - MAX_MERGE_SHIFT, anchor + MAX_MERGE_SHIFT);
                        low[0] = center;
                        high[0] = center;
                    }
                    let reverse = part.last().map_or_else(
                        || {
                            runs.get(cursor).is_some_and(|r| {
                                (low[1] - r.center).abs() < (high[1] - r.center).abs()
                            })
                        },
                        |p| (p[1] - high[1]).abs() < (p[1] - low[1]).abs(),
                    );
                    part.extend(if reverse { [high, low] } else { [low, high] });
                }
            }
            if !dense || flat {
                crate::limbs::order(&mut part, drift);
            }
            simplify_risers(&mut part, drift);
            let band = runs
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    let mid = (r.hi + r.lo) / 2.;
                    let half = ((r.hi - r.lo - width) / 2.).max(0.);
                    [(offset + i as i64) as f64, mid - half, mid + half]
                })
                .collect();
            parts.push(StrokePart {
                points: part.into_iter().map(|p| frame.to_pixel(p)).collect(),
                band,
            });
        }
        offset += group.len() as i64;
    }
    parts
}
