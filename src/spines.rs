// A plot spine is a narrow ridge with limited drift from the measured axis.
use crate::{Frame, region::Region};

const SLICES: usize = 64; // Spread the observations along the whole side.
const MAX_DRIFT: i32 = 7; // Click errors can tilt a straight border by several pixels end to end.
const SEARCH_DEPTH: usize = 11; // Allow for click error and a blurred flank.
const CORE_INK: u8 = 18; // A frame core must stand out from scan noise.
const FLANK_INK: u8 = 8; // Its antialiased inner flank can be fainter.
const FIT_RADIUS: f64 = 1.25; // Raster phase shifts the center between slices.
const MIN_SLICES: usize = 3; // A single corner cannot establish a side.
const COLOR_SLOP: u8 = 18; // Distinct pigment remains visible over a neutral frame.
const MAX_INTERIOR_NOISE: f64 = 30.; // Faint interior noise cannot disqualify a level.

#[derive(Clone, Copy)]
struct Side {
    drift: f64,
    center: f64,
    inner: f64,
    depth: u8,
}

struct Slice {
    along: f64,
    center: f64,
    inner: f64,
    depth: u8,
    clipped: bool,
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
        hits.push(Slice {
            along: (i as f64 + 0.5) / SLICES as f64 - 0.5,
            center: ridge.iter().map(|p| p.0 * f64::from(p.1)).sum::<f64>() / mass,
            inner: ridge[end - 1].0,
            depth: ridge.iter().map(|p| p.1).max().unwrap_or(0),
            clipped: ridge[0].0 == *first,
        });
    }
    // Compare support with the portion of the side inside the search polygon.
    let mut best = None;
    let mut best_score = 0.;
    for candidate in &hits {
        for slope in -MAX_DRIFT..=MAX_DRIFT {
            let slope = f64::from(slope);
            let center = candidate.center - candidate.along * slope;
            let mut votes = 0;
            let mut clipped = 0;
            let mut ink = 0.;
            for h in &hits {
                if (h.center - center - h.along * slope).abs() <= FIT_RADIUS {
                    votes += 1;
                    clipped += usize::from(h.clipped);
                    ink += f64::from(h.depth);
                }
            }
            if votes < MIN_SLICES {
                continue;
            }
            let observable = visible
                .iter()
                .enumerate()
                .filter(|(i, q)| {
                    center + ((*i as f64 + 0.5) / SLICES as f64 - 0.5) * slope >= **q - 0.5
                })
                .count();
            let exposed =
                votes * 4 >= observable * 3 || clipped * 2 >= votes && votes >= SLICES / 6;
            let score = ink / (votes as f64).sqrt();
            if exposed
                && (score > best_score
                    || score == best_score
                        && best.is_some_and(|(_, d): (f64, f64)| slope.abs() < d.abs()))
            {
                best_score = score;
                best = Some((center, slope));
            }
        }
    }
    let (center, drift) = best?;
    hits.retain(|h| (h.center - center - h.along * drift).abs() <= FIT_RADIUS);
    // The vote tolerates quantization. Fit the slope of the supporting centers.
    let n = hits.len() as f64;
    let z = hits.iter().map(|h| h.along).sum::<f64>() / n;
    let q = hits.iter().map(|h| h.center).sum::<f64>() / n;
    let covariance = hits
        .iter()
        .map(|h| (h.along - z) * (h.center - q))
        .sum::<f64>();
    let variance = hits.iter().map(|h| (h.along - z).powi(2)).sum::<f64>();
    let drift = (covariance / variance.max(f64::EPSILON))
        .clamp(-f64::from(MAX_DRIFT), f64::from(MAX_DRIFT));
    let center = q - drift * z;
    for h in &mut hits {
        h.inner -= h.along * drift;
    }
    let mid = hits.len() / 2;
    let (_, middle, _) = hits.select_nth_unstable_by(mid, |a, b| a.inner.total_cmp(&b.inner));
    let inner = middle.inner + 0.5;
    let (_, median, _) = hits.select_nth_unstable_by_key(mid, |h| h.depth);
    Some(Side {
        center,
        drift,
        inner,
        depth: median.depth,
    })
}

pub(crate) struct Spines {
    bounds: [[f64; 2]; 2],
    sides: [[Option<Side>; 2]; 2],
    confirmed: [bool; 2],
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
        const CORNER_SLOP: u8 = 48; // Rasterization can change the shade between two adjoining sides.
        const DARK_SPINE: u8 = 80; // Dark perpendicular strokes of different intensity can share a frame.
        let confirmed = sides[1].map(|s| {
            s.is_some_and(|s| {
                sides[0].iter().flatten().any(|t| {
                    t.depth.abs_diff(s.depth) <= CORNER_SLOP || t.depth.min(s.depth) >= DARK_SPINE
                })
            })
        });
        Self {
            bounds,
            sides,
            confirmed,
        }
    }

    pub(crate) fn restore_level(&mut self, contrast: f64) -> bool {
        let mut restored = false;
        for (side, confirmed) in self.sides[1].iter_mut().zip(self.confirmed) {
            // An isolated horizontal side can itself be the only visible stroke.
            if !confirmed
                && side
                    .is_some_and(|s| contrast < (f64::from(s.depth) / 3.).min(MAX_INTERIOR_NOISE))
            {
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
            let [a, b] = self.bounds[1 - axis];
            let z = (st[1 - axis] - a) / (b - a).max(1.) - 0.5;
            let [lo, hi] = self.bounds[axis];
            pair.iter()
                .zip([st[axis] - lo, hi - st[axis]])
                .any(|(side, d)| side.is_some_and(|s| d <= s.inner + s.drift * z))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use image::{Rgb, RgbImage};

    fn borders(image: &RgbImage) -> Result<Spines> {
        let (w, h) = (f64::from(image.width()), f64::from(image.height()));
        let area = [[0., 0.], [w, 0.], [w, h], [0., h]];
        let region = Region::new(image, &area)?;
        let frame = Frame::new(area[0], area[1], area[3])?;
        Ok(Spines::new(
            &region,
            &frame,
            [[0., w], [0., h]],
            |_, _, _| false,
        ))
    }

    #[test]
    fn adjoining_sides_survive_a_faint_interior() -> Result<()> {
        let image = RgbImage::from_fn(96, 64, |x, y| {
            Rgb([if x == 3 || y == 3 { 72 } else { 249 }; 3])
        });
        let mut frame = borders(&image)?;
        frame.restore_level(8.);
        assert!(frame.outside([45.5, 3.5], 0));
        assert!(!frame.outside([45.5, 12.5], 0));
        Ok(())
    }

    #[test]
    fn slanted_border_keeps_ink_on_its_inner_side() -> Result<()> {
        let image = RgbImage::from_fn(96, 64, |x, y| {
            Rgb([if y == 2 + x / 16 { 50 } else { 255 }; 3])
        });
        let frame = borders(&image)?;
        for x in [8, 40, 88] {
            let y = f64::from(2 + x / 16) + 0.5;
            assert!(frame.outside([f64::from(x) + 0.5, y], 0), "x={x} y={y}");
            assert!(!frame.outside([f64::from(x) + 0.5, y + 2.], 0));
        }
        Ok(())
    }
}
