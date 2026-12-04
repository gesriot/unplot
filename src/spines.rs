// A plot spine is a narrow band parallel to one of the measured axes.
use crate::{Frame, region::Region};

const SLICES: usize = 64; // Spread the observations along the whole side.
const SEARCH_DEPTH: usize = 11; // Allow for click error and a blurred flank.
const CORE_INK: u8 = 18; // A frame core must stand out from scan noise.
const FLANK_INK: u8 = 8; // Its antialiased inner flank can be fainter.
const FIT_RADIUS: f64 = 1.25; // Raster phase shifts the center between slices.
const MIN_SLICES: usize = 3; // A single corner cannot establish a side.
const COLOR_SLOP: u8 = 18; // Distinct pigment remains visible over a neutral frame.
const MAX_INTERIOR_NOISE: f64 = 30.; // Faint interior noise cannot disqualify a level.

#[derive(Clone, Copy)]
struct Side {
    center: f64,
    inner: f64,
    depth: u8,
}

fn measure_side(
    range: [f64; 2],
    along: [f64; 2],
    high: usize,
    sample: impl Fn(f64, f64) -> Option<(f64, u8)>,
) -> Option<Side> {
    let edge = range[high];
    let sign = if high == 0 { 1. } else { -1. };
    let length = (along[1] - along[0]).max(1.);
    let mut hits = Vec::new();
    let mut visible = [f64::INFINITY; SLICES];
    for (i, first) in visible.iter_mut().enumerate() {
        let pos = along[0] + length * (i as f64 + 0.5) / SLICES as f64;
        let profile: [_; SEARCH_DEPTH + 1] = std::array::from_fn(|j| {
            sample(edge + sign * j as f64, pos)
                .map_or((f64::INFINITY, 0), |(q, ink)| ((q - edge) * sign, ink))
        });
        *first = profile
            .iter()
            .find(|p| p.0.is_finite())
            .map_or(f64::INFINITY, |p| p.0);
        let Some(start) = profile.iter().position(|p| p.1 >= CORE_INK) else {
            continue;
        };
        let Some(end) = profile[start..].iter().position(|p| p.1 < FLANK_INK) else {
            continue;
        };
        let ridge = &profile[start..start + end];
        let mass: f64 = ridge.iter().map(|p| f64::from(p.1)).sum();
        hits.push((
            Side {
                center: ridge.iter().map(|p| p.0 * f64::from(p.1)).sum::<f64>() / mass,
                inner: ridge[end - 1].0,
                depth: ridge.iter().map(|p| p.1).max().unwrap_or(0),
            },
            ridge[0].0 == *first,
        ));
    }
    // Compare support with the portion of the side inside the search polygon.
    let mut best = None;
    let mut best_score = 0.;
    for (candidate, _) in &hits {
        let center = candidate.center;
        let mut votes = 0;
        let mut clipped = 0;
        let mut ink = 0.;
        for (h, cut) in hits
            .iter()
            .filter(|(h, _)| (h.center - center).abs() <= FIT_RADIUS)
        {
            votes += 1;
            clipped += usize::from(*cut);
            ink += f64::from(h.depth);
        }
        let observable = visible.iter().filter(|&&q| center >= q - 0.5).count();
        let min_visible = (observable * 3).div_ceil(4); // A side persists across most exposed slices.
        let min_clipped = SLICES / 6; // Clipping can leave only a short fragment at the border.
        let exposed = votes >= min_visible || clipped * 2 >= votes && votes >= min_clipped;
        let score = ink / (votes as f64).sqrt();
        if votes >= MIN_SLICES && exposed && score > best_score {
            best_score = score;
            best = Some(center);
        }
    }
    let center = best?;
    hits.retain(|(h, _)| (h.center - center).abs() <= FIT_RADIUS);
    let mid = hits.len() / 2;
    let (_, (middle, _), _) =
        hits.select_nth_unstable_by(mid, |a, b| a.0.inner.total_cmp(&b.0.inner));
    let inner = middle.inner + 0.5;
    let (_, (median, _), _) = hits.select_nth_unstable_by_key(mid, |(h, _)| h.depth);
    Some(Side {
        center,
        inner,
        depth: median.depth,
    })
}

pub(crate) struct Spines {
    bounds: [[f64; 2]; 2],
    sides: [[Option<Side>; 2]; 2],
}

impl Spines {
    pub(crate) fn new(
        region: &Region<'_>,
        frame: &Frame,
        bounds: [[f64; 2]; 2],
        ruling: impl Fn(usize, f64, u8) -> bool,
    ) -> Self {
        let bg = region.background.map(|v| v.round() as u8);
        let short = bounds
            .iter()
            .any(|r| r[1] - r[0] < 2. * SEARCH_DEPTH as f64);
        let sides = std::array::from_fn(|axis| {
            std::array::from_fn(|hi| {
                if short {
                    return None;
                }
                let range = bounds[axis];
                let side = measure_side(range, bounds[1 - axis], hi, |q, p| {
                    let [s, t] = if axis == 0 { [q, p] } else { [p, q] };
                    let (x, y, rgb) = region.nearest(frame, s, t)?;
                    let st = frame.to_axes([f64::from(x) + 0.5, f64::from(y) + 0.5]);
                    Some((st[axis], (0..3).map(|c| rgb[c].abs_diff(bg[c])).max()?))
                })?;
                // A spine in a small plot must stay within a tenth of its span.
                let edge_width = ((range[1] - range[0]) / 10.).clamp(3., SEARCH_DEPTH as f64 - 1.);
                let q = range[hi] + if hi == 0 { side.center } else { -side.center };
                (side.center < edge_width && !ruling(axis, q, side.depth)).then_some(side)
            })
        });
        Self { bounds, sides }
    }

    pub(crate) fn restore_level(&mut self, contrast: f64) -> bool {
        let mut restored = false;
        for side in &mut self.sides[1] {
            // An isolated horizontal side can itself be the only visible stroke.
            if side.is_some_and(|s| contrast < (f64::from(s.depth) / 3.).min(MAX_INTERIOR_NOISE)) {
                *side = None;
                restored = true;
            }
        }
        restored
    }

    pub(crate) fn outside(&self, st: [f64; 2], chroma: u8) -> bool {
        if chroma > COLOR_SLOP {
            return false;
        }
        self.sides.iter().enumerate().any(|(axis, pair)| {
            let [lo, hi] = self.bounds[axis];
            pair.iter()
                .zip([st[axis] - lo, hi - st[axis]])
                .any(|(side, d)| side.is_some_and(|s| d <= s.inner))
        })
    }
}
