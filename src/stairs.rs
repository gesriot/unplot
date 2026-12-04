// A vertical pen stroke leaves a stationary optical flank over many rows.
// Two close steps can share one solid band; its two outer flanks still vote
// for their respective centers. Horizontal levels connect successive limbs.
use crate::profile::{Run, Strip, centroid};

const LEVEL_PRIOR_WEIGHT: f64 = 0.15; // Unobserved overlaps retain the scanline level estimate.
const EDGE_DISTANCE_WEIGHT: f64 = 0.12; // Favor nearby endpoints when assigning a horizontal level.
const RIDGE_DRIFT: f64 = 0.95; // Succeeding row centers on a riser vary by less than a pixel.
const CENTER_SEPARATION: f64 = 0.9; // Separate risers occupy distinct source columns.
const FOOTPRINT_EXCESS: f64 = 0.65; // Merged footprints exceed a single pen width.
const MIN_PEN_WIDTH: f64 = 0.75; // A subpixel stroke still occupies part of a sampled pixel.
const RIDGE_PEAK: f64 = 0.4; // Require a consistent fraction of the brightest row pixel.
const RIDGE_FLOOR: f64 = 0.12; // Weak isolated fringes cannot start a ridge.
const MIN_PEAK_VOTE: u32 = 10; // Several transverse samples must agree on a riser.
const BIN_SCALE: f64 = 5.; // Five bins per pixel resolve the phase of a riser.
const WINDOW_FLANK: f64 = 0.18; // Allow a fractional pixel beyond a predicted pen flank.
const CROSSING_PENALTY: [f64; 2] = [0.26, 0.10]; // An additional crossing needs less new ink if the preceding row supports it.
const RIDGE_GAP: i64 = 4; // A short interruption can still be part of the same optical ridge.
const LEVEL_RESOLUTION: f64 = 0.65; // Subpixel level differences need not form separate steps.
type Point = [f64; 2];

fn edges(strip: Strip<'_>) -> Vec<f64> {
    let mut out = Vec::new();
    let [low, high] = crate::profile::envelope(strip.runs, |r| [r.start, r.end]);
    for y in low.ceil() as i64..=high.floor() as i64 {
        let inside = |r: &Run| r.start <= y as f64 && y as f64 <= r.end;
        let mut next = strip.first;
        for group in strip.runs.chunk_by(|a, b| inside(a) == inside(b)) {
            let lo = next;
            next += group.len() as i64;
            if !inside(&group[0]) {
                continue;
            }
            let hi = next - 1;
            let ink = (lo - 1..=hi + 1).map(|j| (j - lo, f64::from((strip.sample)(j, y))));
            let Some((center, mass)) = centroid(ink) else {
                continue;
            };
            let x = lo as f64 + center - strip.drift * y as f64;
            let excess = (mass - strip.width).max(0.);
            if excess < FOOTPRINT_EXCESS {
                out.push(x);
            } else {
                out.extend([x - excess / 2., x + excess / 2.]);
            }
        }
    }
    out
}

pub(crate) fn fit(strip: Strip<'_>, part: &mut Vec<Point>, right: Option<f64>) -> bool {
    let (Some(left), Some(right)) = (part.last().map(|p| p[1]), right) else {
        return false;
    };
    let evidence = edges(strip);
    let Some(min) = evidence.iter().copied().reduce(f64::min) else {
        return false;
    };
    let bucket = |x: f64| ((x - min) * BIN_SCALE).round() as usize;
    let mut bins = vec![0_u32; bucket(evidence.iter().copied().fold(min, f64::max)) + 1];
    const KERNEL_RADIUS: usize = 3; // Nearby subpixel votes can straddle the same bin edge.
    for e in &evidence {
        let i = bucket(*e);
        for j in i.saturating_sub(KERNEL_RADIUS)..=(i + KERNEL_RADIUS).min(bins.len() - 1) {
            bins[j] += (KERNEL_RADIUS + 1 - i.abs_diff(j)) as u32;
        }
    }
    let mut peaks: Vec<_> = (0..bins.len())
        .filter(|&i| {
            bins[i] >= MIN_PEAK_VOTE
                && (i == 0 || bins[i - 1] < bins[i])
                && (i + 1 == bins.len() || bins[i + 1] <= bins[i])
        })
        .collect();
    peaks.sort_by_key(|&i| std::cmp::Reverse(bins[i]));
    let mut centers = Vec::new();
    for i in peaks {
        let x = min + i as f64 / BIN_SCALE;
        if centers
            .iter()
            .all(|&c: &f64| (c - x).abs() >= CENTER_SEPARATION)
        {
            centers.push(x);
        }
    }
    // When two wide footprints touch, neither individual center need be
    // visible along their overlap. Leave a possible crossing in such a gap.
    let separation = (0.75 * strip.width).clamp(0.82, 1.15); // Two distinct pen axes must be resolved on the source lattice.
    for (j, r) in strip.runs.iter().enumerate() {
        let x = strip.first as f64 + j as f64 - strip.drift * r.center;
        if centers.iter().all(|c| (x - c).abs() > separation) {
            centers.push(x);
        }
    }
    centers.sort_unstable_by(f64::total_cmp);
    let [low, high] = crate::profile::envelope(strip.runs, |r| [r.start, r.end]);
    let lower = low.min(left).min(right).floor() as i64;
    let upper = high.max(left).max(right).ceil() as i64;
    let n = centers.len();
    let mut balance = vec![0_i64; n];
    let mut best = vec![0_i64; n];
    let mut levels = vec![lower as f64; n];
    let radius = strip.width.max(MIN_PEN_WIDTH) / 2.;
    // At each ordinate a step toggles which side of the scanline the curve
    // occupies. The outer plateaus fix the parity, even for merged strokes.
    let mut previous_crossing = vec![false; n];
    for t in lower..=upper {
        let y = t as f64;
        let mut prev = vec![[None; 2]; n];
        let mut score = vec![[f64::NEG_INFINITY; 2]; n];
        let footprint =
            |x: f64, c: f64| ((x + 0.5).min(c + radius) - (x - 0.5).max(c - radius)).clamp(0., 1.);
        let center = |j: usize| centers[j] + strip.drift * y;
        let overlap = |i: usize, j: usize| {
            let a = center(i);
            let b = center(j);
            let mut sum = 0.;
            for s in (b - radius - 0.5).ceil() as i64..=(a + radius + 0.5).floor() as i64 {
                let pigment = f64::from((strip.sample)(s, t));
                let w = footprint(s as f64, a).min(footprint(s as f64, b));
                sum += w * (2. * pigment - w);
            }
            sum
        };
        let mut distant = [(f64::NEG_INFINITY, 0_usize); 2];
        let mut next_distant = 0;
        for j in 0..n {
            // The self-overlap is the gain explained by this single footprint.
            let penalty = CROSSING_PENALTY[usize::from(previous_crossing[j])];
            let gain = overlap(j, j) - penalty * strip.width.max(1.);
            score[j][1] = gain;
            while next_distant < j && centers[j] - centers[next_distant] > 2. * radius + 1. {
                for (k, best) in distant.iter_mut().enumerate() {
                    if score[next_distant][k] > best.0 {
                        *best = (score[next_distant][k], next_distant);
                    }
                }
                next_distant += 1;
            }
            for k in 0..2 {
                let (mut value, mut parent) = distant[k];
                for (i, sc) in score.iter().enumerate().take(j).skip(next_distant) {
                    let v = sc[k] - overlap(i, j);
                    if v > value {
                        value = v;
                        parent = i;
                    }
                }
                if value + gain > score[j][1 - k] {
                    score[j][1 - k] = value + gain;
                    prev[j][1 - k] = Some(parent);
                }
            }
        }
        let required = usize::from((left > y) != (right > y));
        let mut end = (0..n)
            .rev()
            .max_by(|&a, &b| score[a][required].total_cmp(&score[b][required]))
            .filter(|&j| required != 0 || score[j][required] > 0.);
        let mut k = required;
        previous_crossing.fill(false);
        while let Some(j) = end {
            previous_crossing[j] = true;
            end = prev[j][k];
            k = 1 - k;
        }
        let mut above = left > y;
        for j in 0..n - 1 {
            above ^= previous_crossing[j];
            balance[j] += if above { 1 } else { -1 };
            if balance[j] > best[j] {
                best[j] = balance[j];
                levels[j] = y + 0.5;
            }
        }
    }
    for j in 0..n - 1 {
        let y = levels[j];
        let x0 = centers[j] + strip.drift * y;
        let x1 = centers[j + 1] + strip.drift * y;
        let mut value = y;
        let mut distance = (strip.width + 1.).max(2.);
        for (i, r) in strip.runs.iter().enumerate() {
            let x = strip.first as f64 + i as f64;
            if x < x0 - strip.width || x > x1 + strip.width {
                continue;
            }
            for end in [r.lo + strip.width / 2., r.hi - strip.width / 2.] {
                let d = (end - y).abs() + EDGE_DISTANCE_WEIGHT * (x - x.clamp(x0, x1)).abs();
                if d < distance {
                    value = end;
                    distance = d;
                }
            }
        }
        levels[j] = value;
    }
    levels[n - 1] = right;
    // Every selected column also measures the extrema of the plateaus
    // touched by a pen of this width. Refine ambiguous levels with those
    // optical edges, keeping the scanline estimate in unobserved overlaps.
    let prior = levels.clone();
    let mut windows = Vec::with_capacity(strip.runs.len());
    for (j, r) in strip.runs.iter().enumerate() {
        let x = strip.first as f64 + j as f64 - strip.drift * r.center;
        let lo = centers.partition_point(|c| *c < x - radius - WINDOW_FLANK);
        let hi = centers.partition_point(|c| *c < x + radius + WINDOW_FLANK);
        windows.push((lo, hi, r.lo + strip.width / 2., r.hi - strip.width / 2.));
    }
    for pass in 0..3 {
        for k in 0..n - 1 {
            let j = if pass % 2 == 0 { k } else { n - 2 - k };
            let slot = j + 1;
            let mut constraints = Vec::new();
            let mut candidates = vec![levels[j], prior[j]];
            for &(lo, hi, low, high) in &windows {
                if !(lo..=hi).contains(&slot) {
                    continue;
                }
                let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
                for l in lo..=hi {
                    if l != slot {
                        let v = if l == 0 { left } else { levels[l - 1] };
                        min = min.min(v);
                        max = max.max(v);
                    }
                }
                constraints.push((min, max, low, high));
                candidates.extend([low, high]);
            }
            let loss = |v: f64| {
                LEVEL_PRIOR_WEIGHT * (v - prior[j]).abs()
                    + constraints
                        .iter()
                        .map(|&(min, max, low, high)| {
                            (v.min(min) - low).abs() + (v.max(max) - high).abs()
                        })
                        .sum::<f64>()
            };
            if let Some(v) = candidates
                .into_iter()
                .min_by(|a, b| loss(*a).total_cmp(&loss(*b)))
            {
                levels[j] = v;
            }
        }
    }
    let mut enter = left;
    let min_mass = 0.4 * strip.width; // A visible riser carries a substantial part of the pen.
    let max_mass = strip.width + 0.65; // An isolated riser fits within one pen and its fringe.
    for (j, &x) in centers.iter().enumerate() {
        let exit = levels[j];
        if (exit - enter).abs() < LEVEL_RESOLUTION {
            continue;
        }
        // Recover the raster phase of isolated risers after binning the votes.
        let mut shifts = [0.; 5];
        for (k, shift) in shifts.iter_mut().enumerate() {
            let y = (enter + (exit - enter) * (k + 1) as f64 / 6.).round() as i64;
            let c = x + strip.drift * y as f64;
            let (mut mass, mut moment) = (0., 0.);
            let mut lo = c - radius - 1.;
            let mut hi = c + radius + 1.;
            for (i, &other) in centers.iter().enumerate() {
                let a = if i == 0 { left } else { levels[i - 1] };
                if i == j || (a - y as f64) * (levels[i] - y as f64) >= 0. {
                    continue;
                }
                let mid = c + (other - x) / 2.;
                if i < j {
                    lo = lo.max(mid);
                } else {
                    hi = hi.min(mid);
                }
            }
            for col in (lo - 0.5).ceil() as i64..=(hi + 0.5).floor() as i64 {
                let area = (hi.min(col as f64 + 0.5) - lo.max(col as f64 - 0.5)).max(0.);
                let ink = area * f64::from((strip.sample)(col, y));
                mass += ink;
                moment += ink * (col as f64 - c);
            }
            if mass > min_mass && mass < max_mass {
                *shift = moment / mass;
            }
        }
        shifts.sort_unstable_by(f64::total_cmp);
        let x = x + shifts[2].clamp(-0.5, 0.5);
        part.extend([
            [x + strip.drift * enter, enter],
            [x + strip.drift * exit, exit],
        ]);
        enter = exit;
    }
    (left - right).abs() > LEVEL_RESOLUTION
        || levels.iter().any(|v| (v - left).abs() > LEVEL_RESOLUTION)
}

// On quantized strokes a fringe may cover an entire neighboring column.
// Track maxima through successive horizontal scans to locate the actual risers.
pub(crate) fn ridges(strip: Strip<'_>, [left, right]: [f64; 2]) -> Option<Vec<Point>> {
    let [low, high] = crate::profile::envelope(strip.runs, |r| [r.lo, r.hi]);
    struct Ridge {
        x: f64,
        low: i64,
        high: i64,
        rows: usize,
    }
    let mut strokes: Vec<Ridge> = Vec::new();
    for y in low.ceil() as i64..=high.floor() as i64 {
        let weight = |i: usize| {
            if strip.runs[i].lo - 0.5 <= y as f64 && strip.runs[i].hi + 0.5 >= y as f64 {
                f64::from((strip.sample)(strip.first + i as i64, y))
            } else {
                0.
            }
        };
        let cutoff =
            ((0..strip.runs.len()).map(weight).fold(0., f64::max) * RIDGE_PEAK).max(RIDGE_FLOOR);
        let lobes = crate::profile::lobes((0..strip.runs.len()).map(|i| {
            let w = weight(i);
            (i as i64, if w >= cutoff { w } else { 0. })
        }));
        let odd = (left > y as f64) != (right > y as f64);
        let split = if (lobes.len() % 2 == 1) != odd {
            lobes
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| (a.hi - a.lo).total_cmp(&(b.hi - b.lo)))
                .map(|(j, _)| j)
        } else {
            None
        };
        for (j, lobe) in lobes.into_iter().enumerate() {
            let crate::profile::Lobe { lo, hi, center, .. } = lobe;
            let centers = if split == Some(j) && hi - lo > strip.width + 1. {
                [Some(lo + strip.width / 2.), Some(hi - strip.width / 2.)]
            } else {
                [Some(center), None]
            };
            for center in centers.into_iter().flatten() {
                let x = strip.first as f64 + center - strip.drift * y as f64;
                let near = strokes
                    .iter_mut()
                    .filter(|s| {
                        y > s.high && y - s.high <= RIDGE_GAP && (s.x - x).abs() < RIDGE_DRIFT
                    })
                    .min_by(|a, b| (a.x - x).abs().total_cmp(&(b.x - x).abs()));
                if let Some(s) = near {
                    s.rows += 1;
                    s.x += (x - s.x) / s.rows as f64;
                    s.high = y;
                } else {
                    strokes.push(Ridge {
                        x,
                        low: y,
                        high: y,
                        rows: 1,
                    });
                }
            }
        }
    }
    let min_rows = (strip.width + 2.).max(4.); // A ridge extends beyond the pen caps.
    strokes.retain(|s| s.high - s.low >= 3 && s.rows as f64 >= min_rows);
    strokes.sort_by(|a, b| a.x.total_cmp(&b.x));
    // Consecutive ridges must meet at a common painted level.
    let mut enter = left;
    let mut path = Vec::new();
    let ends = |r: &Ridge, y: f64| {
        let (lo, hi) = (r.low as f64, r.high as f64);
        if (y - lo).abs() < (y - hi).abs() {
            [lo, hi]
        } else {
            [hi, lo]
        }
    };
    let tolerance = (strip.width * 2. + 2.).max(4.); // Adjacent ridges must meet within their pen footprints.
    for (j, ridge) in strokes.iter().enumerate() {
        let x = ridge.x;
        let [a, b] = ends(ridge, enter);
        let next = strokes.get(j + 1);
        let edge = next.map_or(right, |r| ends(r, b)[0]);
        if (enter - a).abs() > tolerance || (b - edge).abs() > tolerance {
            return None;
        }
        let exit = if next.is_some() {
            (b + edge) / 2.
        } else {
            right
        };
        path.extend([
            [x + strip.drift * enter, enter],
            [x + strip.drift * exit, exit],
        ]);
        enter = exit;
    }
    (!path.is_empty()).then_some(path)
}
