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

// Prefer integrated coverage of short profiles. If they are rare, the
// median of all profiles is an upper bound on the physical stroke width.
fn profile_width(runs: impl Iterator<Item = Run>) -> Option<(f64, bool)> {
    let mut masses = Vec::new();
    let mut short = Vec::new();
    for run in runs {
        masses.push(run.mass);
        if run.hi - run.lo <= 6. {
            short.push(run.mass);
        }
    }
    if masses.is_empty() {
        return None;
    }
    let enough_short = short.len() * 20 >= masses.len();
    let values = if enough_short {
        &mut short
    } else {
        &mut masses
    };
    let mid = values.len() / 2;
    Some((
        *values.select_nth_unstable_by(mid, f64::total_cmp).1,
        enough_short,
    ))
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
