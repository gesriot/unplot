use crate::TraceParams;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Run {
    // Full pixel support for connectivity, then optical edges for the knees.
    pub(crate) start: f64,
    pub(crate) end: f64,
    pub(crate) lo: f64,
    pub(crate) hi: f64,
    pub(crate) mass: f64,
    pub(crate) peak: f32,
    pub(crate) center: f64,
}

// Occupied ordinate range across the selected column profiles.
pub(crate) fn envelope(runs: &[Run], edges: impl Fn(&Run) -> [f64; 2]) -> [f64; 2] {
    runs.iter()
        .map(edges)
        .fold([f64::INFINITY, f64::NEG_INFINITY], |[lo, hi], [a, b]| {
            [lo.min(a), hi.max(b)]
        })
}

// Selected adjacent column profiles and their source pigment in lattice coordinates.
#[derive(Clone, Copy)]
pub(crate) struct Strip<'a> {
    pub(crate) runs: &'a [Run],
    pub(crate) first: i64,
    pub(crate) width: f64,
    pub(crate) drift: f64,
    pub(crate) sample: &'a dyn Fn(i64, i64) -> f32,
}

impl Strip<'_> {
    pub(crate) fn section(&self, y: i64, pad: i64) -> impl Iterator<Item = (i64, f64)> + '_ {
        (-pad..self.runs.len() as i64 + pad).map(move |j| {
            let x = self.first + j;
            let near = self
                .runs
                .get(j as usize)
                .is_none_or(|r| r.start - 1. <= y as f64 && y as f64 <= r.end + 1.);
            let ink = if near { (self.sample)(x, y) } else { 0. };
            (x, f64::from(ink))
        })
    }
}

pub(crate) fn centroid(samples: impl Iterator<Item = (i64, f64)>) -> Option<(f64, f64)> {
    let (mut mass, mut moment) = (0., 0.);
    for (x, weight) in samples {
        mass += weight;
        moment += x as f64 * weight;
    }
    (mass > 0.).then(|| (moment / mass, mass))
}

pub(crate) struct Lobe {
    pub(crate) pixels: usize,
    pub(crate) center: f64,
    pub(crate) mass: f64,
    pub(crate) lo: f64,
    pub(crate) hi: f64,
}

// A horizontal section can cross both sides of a peak. Each connected footprint
// exposes its weighted center and the fractional coverage at its two flanks.
pub(crate) fn lobes(samples: impl Iterator<Item = (i64, f64)>) -> Vec<Lobe> {
    let mut result = Vec::new();
    let mut current = None;
    for (x, w) in samples.chain(std::iter::once((0, 0.))) {
        if w > 0. {
            let lobe = current.get_or_insert(Lobe {
                pixels: 0,
                center: 0.,
                mass: 0.,
                lo: x as f64 + 0.5 - w,
                hi: 0.,
            });
            lobe.pixels += 1;
            lobe.hi = x as f64 - 0.5 + w;
            lobe.mass += w;
            lobe.center += w * x as f64;
        } else if let Some(mut lobe) = current.take() {
            lobe.center /= lobe.mass;
            result.push(lobe);
        }
    }
    result
}

// Locate the half-height edge of the first rising flank. A second, stronger
// stroke at the far end of a vertical run must not move this edge.
fn edge_offset(flank: impl Iterator<Item = f32> + Clone) -> f64 {
    let mut peak = 0.;
    for a in flank.clone() {
        if a <= peak {
            break;
        }
        peak = a;
    }
    let half = peak / 2.;
    let mut previous = 0.;
    for (i, a) in flank.enumerate() {
        if a >= half {
            return i as f64 - 1. + f64::from((half - previous) / (a - previous));
        }
        previous = a;
    }
    unreachable!("a nonempty rising flank crosses its half-height")
}

pub(crate) fn runs(samples: impl Iterator<Item = (i64, f32)>, params: &TraceParams) -> Vec<Run> {
    let mut result = Vec::new();
    let mut weights = Vec::new();
    let mut first = 0;
    let (mut mass, mut moment, mut peak) = (0., 0., 0_f32);
    // The sentinel closes a run ending at the last sample.
    for (t, a) in samples.chain(std::iter::once((0, 0.))) {
        if a >= params.weak_threshold {
            if weights.is_empty() {
                first = t;
            }
            weights.push(a);
            mass += f64::from(a);
            moment += t as f64 * f64::from(a);
            peak = peak.max(a);
        } else if !weights.is_empty() {
            if peak >= params.strong_threshold {
                let last = first as f64 + (weights.len() - 1) as f64;
                result.push(Run {
                    start: first as f64 - 0.5,
                    end: last + 0.5,
                    lo: first as f64 + edge_offset(weights.iter().copied()),
                    hi: last - edge_offset(weights.iter().rev().copied()),
                    mass,
                    peak,
                    center: moment / mass,
                });
            }
            weights.clear();
            (mass, moment, peak) = (0., 0., 0.);
        }
    }
    result
}

const MIN_SHORT_DIVISOR: usize = 20; // Some short cross sections are needed for estimating the physical pen width.
pub(crate) const SHORT_PROFILE: f64 = 6.; // A short column offers a transverse estimate of the pen.
pub(crate) fn median(values: &mut [f64]) -> Option<f64> {
    let mid = values.len() / 2;
    (!values.is_empty()).then(|| *values.select_nth_unstable_by(mid, f64::total_cmp).1)
}

// Short profiles estimate pen width; tall profiles provide an upper bound.
fn profile_width(runs: impl Iterator<Item = Run>) -> Option<(f64, bool)> {
    let mut masses = Vec::new();
    let mut short = Vec::new();
    for run in runs {
        masses.push(run.mass);
        if run.hi - run.lo <= SHORT_PROFILE {
            short.push(run.mass);
        }
    }
    let enough_short = short.len() * MIN_SHORT_DIVISOR >= masses.len();
    let widths = if enough_short {
        &mut short
    } else {
        &mut masses
    };
    median(widths).map(|m| (m, enough_short))
}

pub(crate) fn line_width(
    selected: &[Option<Run>],
    first: i64,
    sample: impl Fn(i64, i64) -> f32,
    params: &TraceParams,
) -> f64 {
    let runs_in_path = selected.iter().flatten().copied();
    let Some((width, enough_short)) = profile_width(runs_in_path.clone()) else {
        return 0.;
    };
    if enough_short {
        return width;
    }
    // Dense or nearly vertical strokes can have no short column profiles.
    // Measure transverse profiles through the same selected pixels.
    let (lo, hi) = runs_in_path.fold((i64::MAX, i64::MIN), |(lo, hi), r| {
        (lo.min(r.start.ceil() as i64), hi.max(r.end.floor() as i64))
    });
    let horizontal = (lo..=hi).flat_map(|t| {
        let samples = selected.iter().enumerate().map(|(i, r)| {
            let s = first + i as i64;
            let a = if r.is_some_and(|r| r.start <= t as f64 && t as f64 <= r.end) {
                sample(s, t)
            } else {
                0.
            };
            (s, a)
        });
        runs(samples, params)
    });
    profile_width(horizontal).map_or(width, |(w, _)| width.min(w))
}
