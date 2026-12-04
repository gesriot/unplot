// A vertical pen stroke leaves a stationary optical flank over many rows.
// Two close steps can share one solid band; its two outer flanks still vote
// for their respective centers. Horizontal levels connect successive limbs.
use crate::profile::Run;

type Point = [f64; 2];

fn edges(
    runs: &[Run],
    first: i64,
    width: f64,
    sample: &impl Fn(i64, i64) -> f32,
    drift: f64,
) -> Vec<f64> {
    let mut out = Vec::new();
    let low = runs
        .iter()
        .map(|r| r.start.ceil() as i64)
        .min()
        .unwrap_or(0);
    let high = runs
        .iter()
        .map(|r| r.end.floor() as i64)
        .max()
        .unwrap_or(-1);
    for y in low..=high {
        let mut i = 0;
        while i < runs.len() {
            let inside = |j: usize| runs[j].start <= y as f64 && y as f64 <= runs[j].end;
            if !inside(i) {
                i += 1;
                continue;
            }
            let left = i;
            i += 1;
            while i < runs.len() && inside(i) {
                i += 1;
            }
            let lo = first + left as i64;
            let hi = first + i as i64 - 1;
            let mut mass = 0.;
            let mut moment = 0.;
            for j in lo - 1..=hi + 1 {
                let w = f64::from(sample(j, y));
                mass += w;
                moment += w * (j - lo) as f64;
            }
            if mass <= 0. {
                continue;
            }
            let x = lo as f64 + moment / mass - drift * y as f64;
            let excess = (mass - width).max(0.);
            if excess < 0.65 {
                out.push(x);
            } else {
                out.push(x - excess / 2.);
                out.push(x + excess / 2.);
            }
        }
    }
    out
}

pub(crate) fn fit(
    part: &mut Vec<Point>,
    runs: &[Run],
    first: i64,
    right: Option<f64>,
    width: f64,
    sample: &impl Fn(i64, i64) -> f32,
    drift: f64,
) -> bool {
    let evidence = edges(runs, first, width, sample, drift);
    if evidence.is_empty() {
        return false;
    }
    let min = evidence.iter().copied().fold(f64::INFINITY, f64::min);
    let bucket = |x: f64| ((x - min) * 5.).round() as usize;
    let mut bins = vec![0_u32; bucket(evidence.iter().copied().fold(min, f64::max)) + 1];
    // A triangular kernel combines subpixel estimates straddling a bin edge.
    for e in &evidence {
        let i = bucket(*e);
        for j in i.saturating_sub(3)..=(i + 3).min(bins.len() - 1) {
            bins[j] += (4 - i.abs_diff(j)) as u32;
        }
    }
    let mut peaks: Vec<_> = (0..bins.len())
        .filter(|&i| {
            bins[i] >= 10
                && (i == 0 || bins[i - 1] < bins[i])
                && (i + 1 == bins.len() || bins[i + 1] <= bins[i])
        })
        .collect();
    peaks.sort_by_key(|&i| std::cmp::Reverse(bins[i]));
    let mut centers = Vec::new();
    for i in peaks {
        let x = min + i as f64 / 5.;
        if centers.iter().all(|&c: &f64| (c - x).abs() >= 0.9) {
            centers.push(x);
        }
    }
    // When two wide footprints touch, neither individual center need be
    // visible along their overlap. Leave a possible crossing in such a gap.
    for (j, r) in runs.iter().enumerate() {
        let x = first as f64 + j as f64 - drift * r.center;
        if centers.iter().all(|c| (x - c).abs() > 1.15) {
            centers.push(x);
        }
    }
    centers.sort_unstable_by(f64::total_cmp);
    if centers.is_empty() || centers.len() > 160 {
        return false;
    }
    let (Some(left), Some(right)) = (part.last().map(|p| p[1]), right) else {
        return false;
    };
    let lower = runs
        .iter()
        .map(|r| r.start)
        .fold(left.min(right), f64::min)
        .floor() as i64;
    let upper = runs
        .iter()
        .map(|r| r.end)
        .fold(left.max(right), f64::max)
        .ceil() as i64;
    let n = centers.len();
    let mut balance = vec![0_i64; n];
    let mut best = vec![0_i64; n];
    let mut levels = vec![lower as f64; n];
    let radius = width.max(0.75) / 2.;
    // At each ordinate a step toggles which side of the scanline the curve
    // occupies. The outer plateaus fix the parity, even for merged strokes.
    let mut previous_crossing = vec![false; n];
    for t in lower..=upper {
        let y = t as f64;
        let mut gain = vec![0.; n];
        let mut prev = vec![[None; 2]; n];
        let mut score = vec![[f64::NEG_INFINITY; 2]; n];
        let footprint =
            |x: f64, c: f64| ((x + 0.5).min(c + radius) - (x - 0.5).max(c - radius)).clamp(0., 1.);
        let center = |j: usize| centers[j] + drift * y;
        let overlap = |i: usize, j: usize| {
            let a = center(i);
            let b = center(j);
            let mut sum = 0.;
            for s in (b - radius - 0.5).ceil() as i64..=(a + radius + 0.5).floor() as i64 {
                let pigment = f64::from(sample(s, t));
                let w = footprint(s as f64, a).min(footprint(s as f64, b));
                sum += w * (2. * pigment - w);
            }
            sum
        };
        let mut distant = [(f64::NEG_INFINITY, 0_usize); 2];
        let mut next_distant = 0;
        for j in 0..n {
            let c = center(j);
            for s in (c - radius - 0.5).ceil() as i64..=(c + radius + 0.5).floor() as i64 {
                let w = footprint(s as f64, c);
                let a = f64::from(sample(s, t));
                gain[j] += w * (2. * a - w);
            }
            // Extra centers need measurable independent pigment.
            gain[j] -= if previous_crossing[j] { 0.10 } else { 0.26 } * width.max(1.);
            score[j][1] = gain[j];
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
                if value + gain[j] > score[j][1 - k] {
                    score[j][1 - k] = value + gain[j];
                    prev[j][1 - k] = Some(parent);
                }
            }
        }
        let required = usize::from((left > y) != (right > y));
        let mut end = None;
        let mut maximum = if required == 0 { 0. } else { f64::NEG_INFINITY };
        for (j, sc) in score.iter().enumerate() {
            if sc[required] > maximum {
                maximum = sc[required];
                end = Some(j);
            }
        }
        let mut k = required;
        let mut crossing = vec![false; n];
        while let Some(j) = end {
            crossing[j] = true;
            end = prev[j][k];
            k = 1 - k;
        }
        previous_crossing.copy_from_slice(&crossing);
        let mut above = left > y;
        for j in 0..n - 1 {
            above ^= crossing[j];
            balance[j] += if above { 1 } else { -1 };
            if balance[j] > best[j] {
                best[j] = balance[j];
                levels[j] = y + 0.5;
            }
        }
    }
    for j in 0..n - 1 {
        let y = levels[j];
        let x0 = centers[j] + drift * y;
        let x1 = centers[j + 1] + drift * y;
        let mut value = y;
        let mut distance = (width + 1.).max(2.);
        for (i, r) in runs.iter().enumerate() {
            let x = first as f64 + i as f64;
            if x < x0 - width || x > x1 + width {
                continue;
            }
            for end in [r.lo + width / 2., r.hi - width / 2.] {
                let d = (end - y).abs() + 0.12 * (x - x.clamp(x0, x1)).abs();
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
    let mut windows = Vec::with_capacity(runs.len());
    for (j, r) in runs.iter().enumerate() {
        let x = first as f64 + j as f64 - drift * r.center;
        let lo = centers.partition_point(|c| *c < x - radius - 0.18);
        let hi = centers.partition_point(|c| *c < x + radius + 0.18);
        windows.push((lo, hi, r.lo + width / 2., r.hi - width / 2.));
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
                0.15 * (v - prior[j]).abs()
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
    for (j, &x) in centers.iter().enumerate() {
        let exit = levels[j];
        if (exit - enter).abs() < 0.65 {
            continue;
        }
        part.extend([[x + drift * enter, enter], [x + drift * exit, exit]]);
        enter = exit;
    }
    (left - right).abs() > 0.65 || levels.iter().any(|v| (v - left).abs() > 0.65)
}
