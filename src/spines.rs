// A plot spine is straight near the search boundary. Missing corners and a
// partly clipped side are common when the user places the axis marks by hand.
use crate::{Frame, region::Region};

const SLICES: usize = 64;
// Covers the dragged margin, the error at a distant corner and a blurred flank.
const SEARCH_DEPTH: usize = 11;
const MAX_DRIFT: f64 = 7.;
// Faint scan noise should not locate a side; its visible flanks can be weaker.
const CORE_INK: u8 = 18;
const FLANK_INK: u8 = 8;
// Raster centroids may bend by a pixel where a side enters the search area.
const FIT_RADIUS: f64 = 1.25;
const MAX_RIDGE_WIDTH: usize = 5;
// Resampling can give the vertical and horizontal spines different peak shades.
const CORNER_SHADE_SLOP: u8 = 48;
const DARK_SPINE: u8 = 80;

#[derive(Clone, Copy)]
struct Sample {
    along: f64,
    center: f64,
    inner: f64,
    depth: u8,
    clipped: bool,
}

#[derive(Clone, Copy)]
struct Side {
    support: usize,
    chroma: u8,
    center: f64,
    drift: f64,
    flank: f64,
    clipped: bool,
    depth: u8,
}

fn measure_side(
    range: [f64; 2],
    along: [f64; 2],
    high: bool,
    sample: impl Fn(f64, f64) -> Option<([f64; 2], u8)>,
) -> Option<Side> {
    let edge = range[usize::from(high)];
    let sign = if high { -1. } else { 1. };
    let length = (along[1] - along[0]).max(1.);
    let mut hits = Vec::new();
    let mut visible = [f64::INFINITY; SLICES];
    for (i, first_visible) in visible.iter_mut().enumerate() {
        let pos = along[0] + length * (i as f64 + 0.5) / SLICES as f64;
        let mut profile = [(0., 0_u8); SEARCH_DEPTH + 1];
        let mut first = None;
        let mut z = 0.;
        for (j, bin) in profile.iter_mut().enumerate() {
            if let Some(([q, p], depth)) = sample(edge + sign * j as f64, pos) {
                first.get_or_insert(j);
                *bin = ((q - edge) * sign, depth);
                z = (p - along[0]) / length - 0.5;
            }
        }
        // The outermost ink ridge is the side when data also approach the edge.
        if let Some(j) = first {
            *first_visible = profile[j].0;
        }
        let threshold = CORE_INK.max(profile.iter().map(|p| p.1).max().unwrap_or(0) / 3);
        let Some(start) = profile.iter().position(|&(_, v)| v >= threshold) else {
            continue;
        };
        let mut end = start + 1;
        while end < profile.len() && profile[end].1 >= FLANK_INK {
            end += 1;
        }
        if end == profile.len() || end - start > MAX_RIDGE_WIDTH {
            continue;
        }
        let ridge = &profile[start..end];
        let mass: f64 = ridge.iter().map(|&(_, v)| f64::from(v)).sum();
        let center = ridge.iter().map(|&(q, v)| q * f64::from(v)).sum::<f64>() / mass;
        hits.push(Sample {
            along: z,
            center,
            inner: profile[end - 1].0,
            depth: ridge.iter().map(|r| r.1).max().unwrap_or(0),
            clipped: first == Some(start),
        });
    }
    // Fit a straight ridge, letting the clicked direction drift across the plot.
    let mut best = (0., 0., 0_f64);
    for a in &hits {
        for drift in -(MAX_DRIFT as i32)..=MAX_DRIFT as i32 {
            let drift = f64::from(drift);
            let center = a.center - a.along * drift;
            let mut votes = 0;
            let mut ink = 0.;
            let mut clipped = 0;
            for h in &hits {
                if (h.center - center - h.along * drift).abs() <= FIT_RADIUS {
                    votes += 1;
                    ink += f64::from(h.depth);
                    clipped += usize::from(h.clipped);
                }
            }
            // A corner can expose only a few percent of a long side. Count
            // evidence relative to the span actually inside the search polygon.
            if votes < 3 {
                continue;
            }
            let observable = visible
                .iter()
                .enumerate()
                .filter(|&(i, q)| {
                    center + ((i as f64 + 0.5) / SLICES as f64 - 0.5) * drift >= *q - 0.5
                })
                .count();
            if votes * 4 < observable * 3 && (clipped * 2 < votes || votes < SLICES / 6) {
                continue;
            }
            let score = ink / (votes as f64).sqrt();
            if score > best.0 || (score == best.0 && drift.abs() < best.2.abs()) {
                best = (score, center, drift);
            }
        }
    }
    let (score, center, drift) = best;
    if score == 0. {
        return None;
    }
    hits.retain(|p| (p.center - center - p.along * drift).abs() <= FIT_RADIUS);
    let n = hits.len();
    let clipped_count = hits.iter().filter(|h| h.clipped).count();
    let n = n as f64;
    let z = hits.iter().map(|p| p.along).sum::<f64>() / n;
    let q = hits.iter().map(|p| p.center).sum::<f64>() / n;
    let covariance = hits
        .iter()
        .map(|p| (p.along - z) * (p.center - q))
        .sum::<f64>();
    let variance = hits.iter().map(|p| (p.along - z).powi(2)).sum::<f64>();
    let drift = (covariance / variance.max(f64::EPSILON)).clamp(-MAX_DRIFT, MAX_DRIFT);
    let center = q - drift * z;
    let mut flanks: Vec<_> = hits
        .iter()
        .map(|p| p.inner - center - p.along * drift)
        .collect();
    let rank = flanks.len() * 7 / 8;
    let flank = *flanks.select_nth_unstable_by(rank, f64::total_cmp).1 + 0.5;
    let mid = hits.len() / 2;
    let depth = hits.select_nth_unstable_by_key(mid, |p| p.depth).1.depth;
    Some(Side {
        support: hits.len(),
        chroma: 0,
        center,
        drift,
        flank,
        clipped: clipped_count * 3 >= hits.len(),
        depth,
    })
}

pub(crate) struct Spines {
    bounds: [[f64; 2]; 2],
    sides: [[Option<Side>; 2]; 2],
    uncertain_levels: [bool; 2],
}

impl Spines {
    pub(crate) fn new(
        region: &Region<'_>,
        frame: &Frame,
        bounds: [[f64; 2]; 2],
        ruling: impl Fn(usize, f64, u8) -> bool,
    ) -> Self {
        let bg = region.background.map(|v| v.round() as u8);
        let mut sides: [[Option<Side>; 2]; 2] = std::array::from_fn(|axis| {
            std::array::from_fn(|hi| {
                if bounds
                    .iter()
                    .any(|r| r[1] - r[0] < 2. * SEARCH_DEPTH as f64)
                {
                    return None;
                }
                let mut side = measure_side(bounds[axis], bounds[1 - axis], hi == 1, |q, p| {
                    let [s, t] = if axis == 0 { [q, p] } else { [p, q] };
                    let (x, y, rgb) = region.nearest(frame, s, t)?;
                    let st = frame.to_axes([f64::from(x) + 0.5, f64::from(y) + 0.5]);
                    let depth = (0..3).map(|c| rgb[c].abs_diff(bg[c])).max()?;
                    Some(([st[axis], st[1 - axis]], depth))
                })?;
                let mut colors = Vec::new();
                for j in 0..16 {
                    let z = (j as f64 + 0.5) / 16.;
                    let along = bounds[1 - axis];
                    let p = along[0] + z * (along[1] - along[0]);
                    let d = side.center + side.drift * (z - 0.5);
                    let q = bounds[axis][hi] + if hi == 0 { d } else { -d };
                    let [s, t] = if axis == 0 { [q, p] } else { [p, q] };
                    if let Some((_, _, rgb)) = region.nearest(frame, s, t) {
                        colors.push(rgb.iter().max()? - rgb.iter().min()?);
                    }
                }
                if !colors.is_empty() {
                    let n = colors.len() / 2;
                    side.chroma = *colors.select_nth_unstable(n).1;
                }
                Some(side)
            })
        });
        // In small regions limit the edge strip to a tenth of the plot span.
        let edge_width = bounds.map(|r| ((r[1] - r[0]) / 10.).clamp(3., SEARCH_DEPTH as f64 - 1.));
        let candidates = sides;
        let mut uncertain_levels = [false; 2];
        for (axis, pair) in sides.iter_mut().enumerate() {
            for (hi, side) in pair.iter_mut().enumerate() {
                // An isolated horizontal level with whitespace outside it can be data.
                // A perpendicular side of similar ink, or clipping, identifies the frame.
                if let Some(s) = side {
                    let near = s.center < edge_width[axis];
                    let crossing = candidates[1 - axis].iter().flatten().any(|t| {
                        t.center < edge_width[1 - axis]
                            && (s.depth.abs_diff(t.depth) <= CORNER_SHADE_SLOP
                                || t.depth.min(s.depth) >= DARK_SPINE)
                    });
                    let grid = ruling(
                        axis,
                        bounds[axis][hi] + if hi == 0 { s.center } else { -s.center },
                        s.depth,
                    );
                    if (s.clipped && (!grid || crossing)) || (near && crossing && !grid) {
                        continue;
                    }
                    if near && !grid {
                        // Test a lone horizontal side against the ink left inside it.
                        if axis == 1 {
                            uncertain_levels[hi] = true;
                        }
                    } else {
                        *side = None;
                    }
                }
            }
        }
        Self {
            bounds,
            sides,
            uncertain_levels,
        }
    }

    pub(crate) fn restore_level(&mut self, alternative_contrast: f64) -> bool {
        let mut restored = false;
        for (uncertain, side) in self.uncertain_levels.iter().zip(&mut self.sides[1]) {
            // Noise or a blank interior cannot disqualify a constant near the edge.
            if *uncertain
                && side.is_some_and(|s| alternative_contrast < (f64::from(s.depth) / 3.).min(30.))
            {
                *side = None;
                restored = true;
            }
        }
        restored
    }

    pub(crate) fn outside(&self, st: [f64; 2], chroma: u8) -> bool {
        for (axis, pair) in self.sides.iter().enumerate() {
            let along = self.bounds[1 - axis];
            let z = (st[1 - axis] - along[0]) / (along[1] - along[0]).max(1.) - 0.5;
            for (hi, side) in pair.iter().enumerate() {
                if let Some(side) = side {
                    let inside = if hi == 0 {
                        st[axis] - self.bounds[axis][0]
                    } else {
                        self.bounds[axis][1] - st[axis]
                    };
                    if inside <= side.center + side.drift * z + side.flank {
                        // Distinct pigment, especially a short colored limb beside a
                        // neutral frame, can remain visible within the fitted strip.
                        if chroma > side.chroma.saturating_add(18)
                            || (chroma > 32 && side.support < SLICES * 3 / 4)
                        {
                            continue;
                        }
                        return true;
                    }
                }
            }
        }
        false
    }
}
