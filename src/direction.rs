// Long, narrow ink ridges provide a second observation of the clicked direction.
use crate::{Frame, region::Region};

const MIN_FIT_SHARE: f64 = 0.25; // A quarter of the scans must support the fitted slope.
const FIT_SPREAD: f64 = 9.; // Votes confined to a small neighborhood cannot establish a direction.
// A few dozen separated scanlines resolve small drifts at plot scale.
const SCANS: usize = 48;
// Ignore near-background noise and broad patches when locating thin ridges.
const MIN_DEPTH: u8 = 18;
const MAX_WIDTH: usize = 7;
// Two clicks can introduce opposite errors, amplified at the ends of the plot.
const MAX_DRIFT: i32 = 7;
// Centroids of antialiased ridges scatter by roughly a source pixel.
const FIT_RADIUS: f64 = 1.5;
const BIN_MARGIN: usize = MAX_DRIFT as usize + 1;
// A fifth of the scanlines must vote near the same transverse coordinate.
const MIN_BIN_SHARE: f64 = 0.2;

struct Ridges {
    points: Vec<[f64; 2]>,
    bins: Vec<f64>,
    length: f64,
    scans: usize,
}

impl Ridges {
    fn sample(region: &Region<'_>, vertical: bool) -> Self {
        let (along, across) = if vertical {
            (&region.ys, &region.xs)
        } else {
            (&region.xs, &region.ys)
        };
        let step = along.len().div_ceil(SCANS).max(1);
        let mid = (f64::from(along.start) + f64::from(along.end)) / 2.;
        let bg = region.background.map(|v| v.round() as u8);
        let mut points = Vec::new();
        let scans = along.len().div_ceil(step);
        for p in along.clone().step_by(step) {
            let row = across.clone().map(|q| {
                let (x, y) = if vertical { (q, p) } else { (p, q) };
                let coverage = if region.rows[(y - region.ys.start) as usize].contains(&x) {
                    let rgb = region.image.get_pixel(x, y).0;
                    let ink = (0..3).map(|c| rgb[c].abs_diff(bg[c])).max().unwrap_or(0);
                    if ink >= MIN_DEPTH {
                        f64::from(ink) / 256.
                    } else {
                        0.
                    }
                } else {
                    0.
                };
                (i64::from(q - across.start), coverage)
            });
            let along_center = f64::from(p) + 0.5 - mid;
            points.extend(
                crate::profile::lobes(row)
                    .into_iter()
                    .filter(|l| l.pixels <= MAX_WIDTH)
                    .map(|l| [along_center, l.center + 0.5]),
            );
        }
        let length = along.len() as f64;
        // The dominant image axis has a slope of at most one.
        Self {
            points,
            bins: vec![0.; across.len() + along.len() + 2 * BIN_MARGIN + 2],
            length,
            scans,
        }
    }

    fn project(&mut self, slope: f64) -> f64 {
        self.bins.fill(0.);
        for &[p, q] in &self.points {
            let at = q - slope * p + self.length / 2. + BIN_MARGIN as f64;
            let i = at.floor() as usize;
            if i + 1 >= self.bins.len() {
                continue;
            }
            let f = at - i as f64;
            self.bins[i] += 1. - f;
            self.bins[i + 1] += f;
        }
        // Only ridges visible across several scan lines can set the direction.
        let threshold = self.scans as f64 * MIN_BIN_SHARE;
        self.bins
            .iter()
            .filter(|&&v| v > threshold)
            .map(|&v| v * v)
            .sum()
    }

    fn slopes(&mut self, slope: f64, sign: f64, estimates: &mut Vec<(f64, f64)>) {
        self.project(slope);
        for (i, b) in self.bins.windows(3).enumerate() {
            if b[1] < self.scans as f64 * MIN_BIN_SHARE || b[1] < b[0] || b[1] <= b[2] {
                continue;
            }
            let center = (i + 1) as f64 - self.length / 2. - BIN_MARGIN as f64;
            let (mut n, mut x, mut y, mut xx, mut xy) = (0., 0., 0., 0., 0.);
            for &[p, q] in &self.points {
                let residual = q - slope * p - center;
                if residual.abs() > FIT_RADIUS {
                    continue;
                }
                n += 1.;
                x += p;
                y += residual;
                xx += p * p;
                xy += p * residual;
            }
            // Fit the slope only if the contributing samples span the plot.
            let variance = xx - x * x / n;
            if n >= self.scans as f64 * MIN_FIT_SHARE
                && variance / n > (self.length / FIT_SPREAD).powi(2)
            {
                estimates.push((sign * (slope + (xy - x * y / n) / variance), variance));
            }
        }
    }
}

pub(crate) fn measured_frame(region: &Region<'_>, frame: Frame) -> Frame {
    let horizontal = frame.u[0].abs() >= frame.u[1].abs();
    let e = if horizontal { frame.u } else { frame.v };
    let clicked = e[1] / e[0];
    let length = region.xs.len().max(region.ys.len()) as f64;
    let mut rows = Ridges::sample(region, false);
    let mut cols = Ridges::sample(region, true);
    let mut best = (0., clicked);
    for i in -MAX_DRIFT..=MAX_DRIFT {
        let slope = clicked + f64::from(i) / length;
        let score = rows.project(slope) + cols.project(-slope);
        if score > best.0 {
            best = (score, slope);
        }
    }
    let mut estimates = Vec::new();
    rows.slopes(best.1, 1., &mut estimates);
    cols.slopes(-best.1, -1., &mut estimates);
    estimates.retain(|(s, _)| (s - clicked).abs() * length <= f64::from(MAX_DRIFT));
    if estimates.len() < 2 {
        return frame;
    }
    estimates.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let half = estimates.iter().map(|v| v.1).sum::<f64>() / 2.;
    let mut weight = 0.;
    let mut slope = estimates
        .into_iter()
        .find_map(|(s, w)| {
            weight += w;
            (weight >= half).then_some(s)
        })
        .unwrap_or(clicked);
    const AXIAL_DRIFT: f64 = 0.35; // A subpixel shift is compatible with a horizontal ridge.
    if slope.abs() * length < AXIAL_DRIFT {
        slope = 0.;
    }
    let norm = 1_f64.hypot(slope);
    let axis = [1. / norm, slope / norm];
    let perp = [-axis[1], axis[0]];
    let orient = |a: [f64; 2], b: [f64; 2]| {
        let sign = (a[0] * b[0] + a[1] * b[1]).signum();
        a.map(|v| v * sign)
    };
    let [u, v] = if horizontal {
        [axis, perp]
    } else {
        [perp, axis]
    };
    Frame {
        u: orient(u, frame.u),
        v: orient(v, frame.v),
        ..frame
    }
}
