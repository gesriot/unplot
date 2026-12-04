// Rulings share a transverse ink profile and repeat at a regular spacing.
use crate::{Frame, region::Region, spines::Spines};
use std::ops::Range;

const SPINE_DEPTH_TOL: u8 = 16; // Grid and frame cores can differ slightly after rasterization.
// Eight stretches distinguish a whole ruling from a short level, glyph or legend.
const BLOCKS: usize = 8;
// Twelve samples per stretch include ink in typical dotted patterns.
const SAMPLES: usize = 12;
const DOT_CONTRAST_DIVISOR: u16 = 3; // A gap loses more than a third of the dot core contrast.
// The upper quartile detects dots without letting one crossing dominate a stretch.
const DOT_RANK: usize = SAMPLES * 3 / 4;
// Pixel noise and almost-black data are poor evidence for a background ruling.
const MIN_INK: u8 = 12;
const MAX_INK: u8 = 190;
// A calibration error can move the center by two source pixels across a ruling.
const DRIFT: usize = 2;
// Ordinary rulings are thin even after antialiasing and scan blur.
const MAX_WIDTH: usize = 6;
// A core plus half a pixel of flanks can register a transverse profile.
const MIN_PROFILE_WIDTH: f32 = 1.5;
// RGB variation allowed for quantization and mild noise in a measured ruling.
const SHADE_SLOP: u8 = 5;
// Family members have similar integrated ink even at different subpixel phases.
const MASS_REL_TOL: f32 = 0.10;
const MASS_ABS_TOL: f32 = 5.;
// A couple of pixels or 4% spacing variation allows for rasterization and drift.
const PITCH_REL_TOL: f64 = 0.04;
const PITCH_ABS_TOL: f64 = 2.;

#[derive(Clone, Copy, Default)]
struct Shade {
    rgb: [u8; 3],
    depth: u8,
}

impl Shade {
    fn new(rgb: [u8; 3], bg: [u8; 3]) -> Self {
        let depth = (0..3).map(|c| rgb[c].abs_diff(bg[c])).max().unwrap_or(0);
        Self { rgb, depth }
    }

    fn matches(self, rgb: [u8; 3], bg: [u8; 3], floor: u8) -> bool {
        if self.depth == 0 {
            return false;
        }
        let difference =
            |v: [u8; 3]| std::array::from_fn::<_, 3, _>(|c| i32::from(bg[c]) - i32::from(v[c]));
        let (ink, ref_ink) = (difference(rgb), difference(self.rgb));
        let channel = (0..3).max_by_key(|&c| ref_ink[c].abs()).unwrap_or(0);
        let depth = ink[channel] * ref_ink[channel].signum();
        // At a crossing a different hue is still data, even at equal brightness.
        (i32::from(floor.saturating_sub(SHADE_SLOP))
            ..=i32::from(self.depth) + i32::from(SHADE_SLOP))
            .contains(&depth)
            && (0..3).all(|c| {
                (ink[c] * i32::from(self.depth) - depth * ref_ink[c]).abs()
                    <= i32::from(SHADE_SLOP) * i32::from(self.depth)
            })
    }
}

struct Band {
    pixels: Range<usize>,
    center: f64,
    mass: [f32; 3],
    shade: Shade,
    member: bool,
}

impl Band {
    fn measure(profile: &[[Shade; BLOCKS]], pixels: Range<usize>, bg: [u8; 3]) -> Option<Self> {
        let mut coverage = vec![0u8; pixels.len()];
        let mut samples = [([0_f32; 3], Shade::default(), 0.); BLOCKS];
        for (k, (mass, peak, center)) in samples.iter_mut().enumerate() {
            let mut sum = 0.;
            for j in pixels.clone() {
                let s = profile[j][k];
                if s.depth < MIN_INK {
                    continue;
                }
                if s.depth > peak.depth {
                    *peak = s;
                }
                coverage[j - pixels.start] += 1;
                for c in 0..3 {
                    mass[c] += f32::from(bg[c]) - f32::from(s.rgb[c]);
                }
                *center += j as f64 * f64::from(s.depth);
                sum += f64::from(s.depth);
            }
            *center /= sum.max(1.);
        }
        // Crossings add ink. The lower quartile estimates the exposed ruling.
        samples.sort_unstable_by(|a, b| {
            let weight = |v: [f32; 3]| v.into_iter().map(f32::abs).sum::<f32>();
            weight(a.0).total_cmp(&weight(b.0))
        });
        let (mass, shade, center) = samples[BLOCKS / 4];
        let active = |&n: &u8| usize::from(n) >= BLOCKS / 2;
        let lo = coverage.iter().position(active)?;
        let hi = coverage.iter().rposition(active).unwrap_or(lo);
        let pixels = (pixels.start + lo).saturating_sub(DRIFT)
            ..(pixels.start + hi + 1 + DRIFT).min(profile.len());
        (MIN_INK..MAX_INK).contains(&shade.depth).then_some(Self {
            pixels,
            center,
            mass,
            shade,
            member: false,
        })
    }

    fn similar(&self, other: &Self) -> bool {
        self.mass
            .iter()
            .zip(other.mass)
            .all(|(&a, b)| (a - b).abs() <= MASS_ABS_TOL + MASS_REL_TOL * a.abs().min(b.abs()))
    }
}

struct Axis {
    first: i64,
    mask: Vec<(Shade, u8)>,
    profile: Vec<(u8, u8)>,
    straight: Vec<bool>,
    dots: Vec<(Shade, u8, bool)>,
    bands: Vec<Band>,
}

// Dash phase and the transverse width bound the distance to visible edge ink.
pub(crate) fn dot_edge_reach(width: f64) -> f64 {
    const EDGE_PHASE: f64 = 4.; // A dash can start after a short blank phase.
    EDGE_PHASE + width
}

fn dotted_profile(
    first: i64,
    count: usize,
    along: [f64; 2],
    sample: &impl Fn(f64, f64) -> Option<[u8; 3]>,
    bg: [u8; 3],
) -> Vec<(Shade, u8, bool)> {
    let span = along[1] - along[0];
    if span < (2 * SAMPLES) as f64 {
        return vec![(Shade::default(), 0, false); count];
    }
    // A dotted ruling alternates ink and paper almost from edge to edge.
    // Parallel horizontal rulings also share the phase of their dots.
    let margin = (0.01 * span).clamp(DRIFT as f64, SAMPLES as f64); // Keep phase samples clear of border ink.
    let mut dots = Vec::with_capacity(count);
    for i in 0..count {
        let mut cores = [Shade::default(); BLOCKS];
        let mut bits = 0_u128;
        let mut hits = 0;
        for (k, core) in cores.iter_mut().enumerate() {
            let start = along[0]
                + margin
                + (span - SAMPLES as f64 - 2. * margin).max(0.) * k as f64 / (BLOCKS - 1) as f64;
            let values: [Shade; SAMPLES] = std::array::from_fn(|j| {
                sample(first as f64 + i as f64, start + j as f64)
                    .map(|rgb| Shade::new(rgb, bg))
                    .unwrap_or_default()
            });
            let high = values
                .into_iter()
                .max_by_key(|s| s.depth)
                .unwrap_or_default();
            let low = values.iter().map(|v| v.depth).min().unwrap_or(0);
            let mid = low + (high.depth - low) / 2;
            let pattern = values.iter().enumerate().fold(0u128, |bits, (j, v)| {
                bits | (u128::from(v.depth > mid) << j)
            });
            let transitions = (pattern ^ (pattern >> 1)) & ((1 << (SAMPLES - 1)) - 1);
            if u16::from(high.depth - low) * DOT_CONTRAST_DIVISOR > u16::from(high.depth)
                && transitions.count_ones() >= 2
                && high.depth >= MIN_INK
            {
                *core = high;
                hits += 1;
                bits |= pattern << (k * SAMPLES);
            } else if k + 1 - hits > 1 {
                break;
            }
        }
        let (core, weakest) =
            if hits >= BLOCKS - 1 && cores[0].depth > 0 && cores[BLOCKS - 1].depth > 0 {
                cores.sort_unstable_by_key(|s| s.depth);
                (cores[BLOCKS - 2], cores[BLOCKS - hits].depth)
            } else {
                (Shade::default(), 0)
            };
        dots.push((core, weakest, bits));
    }
    let mut offset = first;
    for group in dots.chunk_by_mut(|a, b| (a.0.depth > 0) == (b.0.depth > 0)) {
        let reach = dot_edge_reach(group.len() as f64).floor() as usize;
        let wide = group.len() > MAX_WIDTH + DRIFT;
        for (i, candidate) in group.iter_mut().enumerate() {
            let (core, weakest, _) = *candidate;
            if core.depth == 0 {
                continue;
            }
            let q = (offset + i as i64) as f64;
            let touches = |edge, sign| {
                (0..=span.ceil() as usize)
                    .map(|d| sample(q, edge + sign * d as f64))
                    .skip_while(Option::is_none)
                    .take(reach + 1)
                    .flatten()
                    .any(|rgb| core.matches(rgb, bg, (weakest / 2).max(SHADE_SLOP + 1)))
            };
            if wide || !touches(along[0], 1.) || !touches(along[1], -1.) {
                *candidate = (Shade::default(), 0, 0);
            }
        }
        offset += group.len() as i64;
    }
    const PHASE_DIVISOR: u32 = 5; // Parallel dot patterns disagree on less than a fifth of ink samples.
    dots.iter()
        .enumerate()
        .map(|(i, &(core, weakest, bits))| {
            let parallel = core.depth > 0
                && dots.iter().enumerate().any(|(j, &(other, _, pattern))| {
                    i.abs_diff(j) > MAX_WIDTH
                        && other.depth > 0
                        && (bits ^ pattern).count_ones() * PHASE_DIVISOR
                            < (bits | pattern).count_ones()
                });
            (core, weakest, parallel)
        })
        .collect()
}

impl Axis {
    fn measure(
        range: [f64; 2],
        along: [f64; 2],
        sample: impl Fn(f64, f64) -> Option<[u8; 3]>,
        bg: [u8; 3],
        direct: bool,
    ) -> Self {
        let first = range[0].floor() as i64;
        let count = (range[1].ceil() as i64 - first + 1) as usize;
        let dots = dotted_profile(first, count, along, &sample, bg);
        let mut profile = vec![[Shade::default(); BLOCKS]; count];
        let mut transverse = vec![(0, 0); count];
        for (i, blocks) in profile.iter_mut().enumerate() {
            let mut lows = [0; BLOCKS];
            for (k, block) in blocks.iter_mut().enumerate() {
                let mut data = [Shade::default(); SAMPLES];
                for (j, d) in data.iter_mut().enumerate() {
                    let pos = along[0]
                        + (along[1] - along[0]) * ((k * SAMPLES + j) as f64 + 0.5)
                            / (BLOCKS * SAMPLES) as f64;
                    if let Some(rgb) = sample((first + i as i64) as f64, pos) {
                        *d = Shade::new(rgb, bg);
                    }
                }
                *block = *data.select_nth_unstable_by_key(DOT_RANK, |s| s.depth).1;
                if direct {
                    lows[k] = data[..DOT_RANK]
                        .select_nth_unstable_by_key(SAMPLES / 4, |s| s.depth)
                        .1
                        .depth;
                }
            }
            transverse[i].1 = *lows.select_nth_unstable(BLOCKS / 4).1;
        }
        // Search a narrow corridor around the calibrated direction in every stretch.
        let present: Vec<_> = (0..count)
            .map(|i| {
                let window = &profile[i.saturating_sub(DRIFT)..(i + DRIFT + 1).min(count)];
                let peaks: [u8; BLOCKS] =
                    std::array::from_fn(|k| window.iter().map(|b| b[k].depth).max().unwrap_or(0));
                peaks[0] >= MIN_INK
                    && peaks[BLOCKS - 1] >= MIN_INK
                    && peaks.iter().filter(|v| **v >= MIN_INK).count() >= BLOCKS - 1
            })
            .collect();
        let starts = (0..count).filter(|&i| present[i] && (i == 0 || !present[i - 1]));
        let ends = (1..=count).filter(|&i| present[i - 1] && (i == count || !present[i]));
        let mut bands: Vec<_> = starts
            .zip(ends)
            .filter_map(|(a, b)| {
                Band::measure(
                    &profile,
                    a.saturating_sub(DRIFT)..(b + DRIFT).min(count),
                    bg,
                )
            })
            .collect();
        // A ruling has same-ink neighbors at equal pitch; one missing tick is allowed.
        for b in 0..bands.len() {
            let mid = &bands[b];
            let prev = (0..b).rev().find(|&j| mid.similar(&bands[j]));
            let next = (b + 1..bands.len()).find(|&j| mid.similar(&bands[j]));
            if let (Some(a), Some(c)) = (prev, next) {
                let d1 = mid.center - bands[a].center;
                let d2 = bands[c].center - mid.center;
                let short = d1.min(d2);
                let long = d1.max(d2);
                if (long - short).abs().min((long - 2. * short).abs())
                    <= PITCH_ABS_TOL + PITCH_REL_TOL * short
                {
                    for j in [a, b, c] {
                        bands[j].member = true;
                    }
                }
            }
        }
        // For color voting even an isolated or partly covered straight stroke
        // is weak evidence. Broad occupied bands can instead be a dense signal.
        let mut straight = Vec::with_capacity(count);
        for (mut blocks, pixel) in profile.into_iter().zip(&mut transverse) {
            blocks.sort_unstable_by_key(|s| s.depth);
            let shade = blocks[BLOCKS / 2];
            pixel.0 = shade.depth; // White padding around a ruling can contain genuine curve ink.
            let matching = blocks
                .iter()
                .filter(|s| s.depth >= MIN_INK && shade.matches(s.rgb, bg, shade.depth / 2))
                .count();
            straight.push(matching >= BLOCKS / 2);
        }
        for run in straight.chunk_by_mut(|a, b| a == b) {
            if run.len() > MAX_WIDTH + DRIFT {
                run.fill(false);
            }
        }
        // Include the adjacent pixel where compression can tint the flank.
        let straight = (0..count)
            .map(|j| straight[j.saturating_sub(1)..(j + 2).min(count)].contains(&true))
            .collect();
        Self {
            first,
            profile: transverse,
            straight,
            dots,
            mask: vec![(Shade::default(), 0); count],
            bands,
        }
    }

    // If a curve covers a tick, its exposed grid on either side of an event
    // still has the ink measured at the neighboring ticks.
    fn underlying_ruling(&self, position: f64) -> Option<&Band> {
        let mut previous: Option<&Band> = None;
        for band in self.bands.iter().filter(|b| b.member) {
            if let Some(prev) = previous
                && band.similar(prev)
            {
                let pitch = band.center - prev.center;
                let steps = ((position - prev.center) / pitch).round();
                if (position - prev.center - steps * pitch).abs() <= PITCH_ABS_TOL
                    && (-1. ..=2.).contains(&steps)
                {
                    return Some(band);
                }
            }
            previous = Some(band);
        }
        None
    }

    fn paint(&mut self, other: &Self, vertical: bool, direct: bool, bg: [u8; 3]) {
        for (i, band) in self.bands.iter().enumerate() {
            // With few ticks, corroborate their ink using the other direction.
            let parallel = self
                .bands
                .iter()
                .enumerate()
                .any(|(j, b)| j != i && band.similar(b));
            let cross = parallel && other.bands.iter().any(|b| b.member && band.similar(b));
            // A single full-height guide cannot be a long horizontal data level.
            let isolated = vertical && self.bands.len() == 1 && other.bands.is_empty();
            let measured = band.member || cross || isolated;
            let template = if measured {
                Some(band)
            } else {
                self.underlying_ruling(band.center)
                    .filter(|g| g.shade.depth <= band.shade.depth)
            };
            if let Some(template) = template {
                let offset = (template.center - band.center).round() as isize;
                let mut core = template.shade;
                // Rotation redistributes ink across adjacent pixel centers. A
                // single core pixel can collect the whole transverse integral.
                if !direct && measured {
                    let ratio = template.mass.iter().map(|v| v.abs()).fold(0., f32::max)
                        / f32::from(core.depth);
                    let rgb = std::array::from_fn(|c| {
                        (f32::from(bg[c]) + ratio * (f32::from(core.rgb[c]) - f32::from(bg[c])))
                            .round() as u8
                    });
                    core = Shade::new(rgb, bg);
                }
                let resolved = template
                    .mass
                    .iter()
                    .any(|v| v.abs() >= MIN_PROFILE_WIDTH * f32::from(core.depth));
                let shift = if resolved { offset } else { 0 };
                for j in band.pixels.clone() {
                    let floor = if direct {
                        let Some(&(depth, floor)) = j
                            .checked_add_signed(shift)
                            .and_then(|i| self.profile.get(i))
                        else {
                            continue;
                        };
                        if depth < MIN_INK {
                            continue;
                        }
                        if measured || resolved { floor } else { 0 }
                    } else {
                        0
                    };
                    self.mask[j] = (core, floor);
                }
            }
        }
    }
    fn index(&self, q: f64) -> usize {
        (q.round() as i64 - self.first) as usize
    }
    fn at(&self, q: f64) -> (Shade, u8) {
        self.mask.get(self.index(q)).copied().unwrap_or_default()
    }
}

pub(crate) struct Guides {
    pub(crate) frame: Frame,
    pub(crate) spines: Spines,
    cols: Axis,
    rows: Axis,
    bg: [u8; 3],
}
impl Guides {
    pub(crate) fn new(region: &Region<'_>, frame: Frame) -> Self {
        let [s, t] = region.bounds(&frame);
        let bg = region.background.map(|v| v.round() as u8);
        let at = |s, t| region.nearest(&frame, s, t).map(|(_, _, rgb)| rgb);
        let direct = frame.u[0] == 0. || frame.u[1] == 0.;
        let mut cols = Axis::measure(s, t, at, bg, direct);
        let mut rows = Axis::measure(t, s, |t, s| at(s, t), bg, direct);
        cols.paint(&rows, true, direct, bg);
        rows.paint(&cols, false, direct, bg);
        Self {
            frame,
            spines: Spines::new(region, &frame, [s, t], |axis, q, depth| {
                let a = [&cols, &rows][axis];
                a.bands.iter().any(|b| {
                    b.member
                        && (b.center + a.first as f64 - q).abs() < 2.
                        && b.shade.depth.abs_diff(depth) < SPINE_DEPTH_TOL
                })
            }),
            cols,
            rows,
            bg,
        }
    }
    pub(crate) fn straight_vote(&self, x: u32, y: u32) -> bool {
        let st = self.frame.to_axes([f64::from(x) + 0.5, f64::from(y) + 0.5]);
        [&self.cols, &self.rows]
            .into_iter()
            .zip(st)
            .any(|(axis, q)| axis.straight.get(axis.index(q)).copied().unwrap_or(false))
    }
    // The unpaired horizontal candidate may itself be a constant dotted signal.
    pub(crate) fn dotted(&self, x: u32, y: u32, rgb: [u8; 3], min_depth: u8) -> (bool, bool) {
        let at = |a: &Axis, q: f64| {
            let j = a.index(q);
            let Some(&(shade, weakest, paired)) = a.dots.get(j) else {
                return (false, false);
            };
            let hit = weakest >= min_depth && shade.matches(rgb, self.bg, 0);
            (hit, hit && paired)
        };
        let [s, t] = self.frame.to_axes([f64::from(x) + 0.5, f64::from(y) + 0.5]);
        let (row, paired) = at(&self.rows, t);
        (at(&self.cols, s).0 || paired, row)
    }
    pub(crate) fn is_ruling(&self, x: u32, y: u32, rgb: [u8; 3]) -> bool {
        let [s, t] = self.frame.to_axes([f64::from(x) + 0.5, f64::from(y) + 0.5]);
        self.spines.outside(
            [s, t],
            rgb[0].max(rgb[1]).max(rgb[2]) - rgb[0].min(rgb[1]).min(rgb[2]),
        ) || [self.cols.at(s), self.rows.at(t)]
            .iter()
            .any(|(g, floor)| g.matches(rgb, self.bg, *floor))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use image::{Rgb, RgbImage};

    #[test]
    fn shade_variation_on_a_solid_stroke_is_not_a_dotted_ruling() -> Result<()> {
        let image = RgbImage::from_fn(100, 80, |x, y| {
            Rgb([match x {
                42 => {
                    if y % 4 < 2 {
                        100
                    } else {
                        116
                    }
                }
                75 if y % 4 < 2 => 100,
                _ => 255,
            }; 3])
        });
        let area = [[0., 0.], [100., 0.], [100., 80.], [0., 80.]];
        let region = Region::new(&image, &area)?;
        let mut frame = Frame::new(area[3], area[2], area[0])?;
        frame.origin = [50.5, 40.5];
        let guides = Guides::new(&region, frame);
        assert!(guides.dotted(75, 32, [100; 3], 12).0);
        assert!(!guides.dotted(42, 32, [100; 3], 12).0);
        Ok(())
    }
}
