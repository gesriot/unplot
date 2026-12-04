pub(crate) struct Histogram {
    bins: Vec<[u64; 4]>,
}

impl Histogram {
    pub(crate) fn new() -> Self {
        Self {
            bins: vec![[0; 4]; 4096],
        }
    }

    pub(crate) fn add(&mut self, rgb: [u8; 3]) {
        let [r, g, b] = rgb.map(usize::from);
        let bin = &mut self.bins[(r >> 4) * 256 + (g >> 4) * 16 + (b >> 4)];
        bin[0] += 1;
        bin[1] += r as u64;
        bin[2] += g as u64;
        bin[3] += b as u64;
    }

    pub(crate) fn background(&self) -> Option<[f64; 3]> {
        let &[count, r, g, b] = self.bins.iter().max_by_key(|bin| bin[0])?;
        (count != 0).then(|| [r, g, b].map(|v| v as f64 / count as f64))
    }
}

pub(crate) struct Mixture {
    background: [f32; 3],
    direction: [f32; 3],
    norm2: f32,
    tolerance: f32,
}

impl Mixture {
    pub(crate) fn new(background: [f64; 3], color: [u8; 3], tolerance: f32) -> Self {
        let background = background.map(|v| v as f32);
        let direction = std::array::from_fn(|i| f32::from(color[i]) - background[i]);
        let norm2 = direction.iter().map(|v| v * v).sum();
        Self {
            background,
            direction,
            norm2,
            tolerance,
        }
    }

    pub(crate) fn alpha(&self, pixel: [u8; 3]) -> f32 {
        let d: [f32; 3] = std::array::from_fn(|i| f32::from(pixel[i]) - self.background[i]);
        let dot: f32 = (0..3).map(|i| d[i] * self.direction[i]).sum();
        if dot <= 0. {
            return 0.;
        }
        // A pale measured core can have darker pixels of the same hue at a
        // bend. Saturate membership without treating that extra ink as off-hue.
        let a = dot / self.norm2;
        let residual2: f32 = (0..3).map(|i| (d[i] - a * self.direction[i]).powi(2)).sum();
        a.min(1.) * (-(residual2.sqrt() / self.tolerance).powi(2)).exp()
    }
}

// Sampling at most 192 columns keeps thin curves represented on wide charts.
const SAMPLE_COLUMNS: f64 = 192.;
// Below ten RGB levels many apparent strokes are just background noise.
const BACKGROUND_SLOP: f32 = 10.;
// A hue vote needs more chroma than an explicit hint, which already fixes direction.
const VOTE_CHROMA: f32 = 6.;
const HINT_CHROMA: f32 = 3.;
// Neutral ink allows eight levels of RGB scatter plus 8% of its measured contrast.
const NEUTRAL_SCATTER: f32 = 8.;
const NEUTRAL_REL_SCATTER: f32 = 0.08;
const MIN_GRAY_CONTRAST: f32 = 12.; // Keep a neutral core above the noise floor.
// Antialiasing preserves hue direction; JPEG permits about 41 degrees of scatter.
const HUE_COSINE: f32 = 0.75;
// A real stroke usually spans at least a quarter of the sampled plot columns.
const MIN_COVERAGE_DIVISOR: usize = 4;
// A 40% darker neutral core can outweigh faint color acquired at grid crossings.
const DARK_CORE_RATIO: f32 = 1.4;
const MAX_TINT_CHROMA: f32 = 48.;
// The upper-middle decile range favors solid cores and omits isolated dark marks.
const CORE_LOW_PERCENT: usize = 75;
const CORE_HIGH_PERCENT: usize = 90;
// A changing signal should have at least half the prominence of a straight
// alternative; 36 levels suffice even next to a black axis.
const VISIBLE_VOTE_CONTRAST: f32 = 36.;
const MIN_TYPICAL_PEAK: f32 = 0.1; // Keep thresholds above tiny residual mixtures.

#[derive(Clone, Copy, Default)]
struct Ink {
    rgb: [u8; 3],
    contrast: f32,
    chroma: f32,
    hue: [f32; 3],
}

impl Ink {
    fn new(rgb: [u8; 3], bg: [f32; 3]) -> Self {
        let delta: [f32; 3] = std::array::from_fn(|i| f32::from(rgb[i]) - bg[i]);
        let [r, g, b] = delta;
        let chroma = r.max(g).max(b) - r.min(g).min(b);
        let mean = (r + g + b) / 3.;
        let hue = delta.map(|v| v - mean);
        let length = hue.iter().map(|v| v * v).sum::<f32>().sqrt().max(1.);
        Self {
            rgb,
            contrast: r.abs().max(g.abs()).max(b.abs()),
            chroma,
            hue: hue.map(|v| v / length),
        }
    }
    // A dark, weakly colored signal can stand out more strongly than a tinted grid.
    fn prominence(self) -> f32 {
        self.chroma * self.contrast.sqrt()
    }

    fn agrees(self, other: Self) -> bool {
        (0..3).map(|i| self.hue[i] * other.hue[i]).sum::<f32>() > HUE_COSINE
    }
}

// One vote per sampled column keeps long vertical rules and compact labels
// from dominating the color histogram. Hue is independent of background dilution.
pub(crate) fn stroke(
    region: &crate::region::Region<'_>,
    frame: &crate::Frame,
    guides: &crate::guides::Guides,
    params: &crate::TraceParams,
    include_levels: bool,
) -> Option<([u8; 3], f32)> {
    let background = region.background;
    let bg = background.map(|v| v as f32);
    let hint = params.line_color.map(|rgb| Ink::new(rgb, bg));
    let mut colors = Vec::new();
    let mut neutral = Vec::new();
    let mut all_colors = Vec::new();
    let mut all_neutral = Vec::new();
    let mut sampled = 0;
    let mut clear_columns = 0;
    let [[s0, s1], [t0, t1]] = region.bounds(frame);
    let step = ((s1 - s0 + 1.) / SAMPLE_COLUMNS).ceil().max(1.) as usize;
    for s in (s0.ceil() as i64..=s1.floor() as i64).step_by(step) {
        let mut color = Ink::default();
        let mut gray = Ink::default();
        let mut flat_color = Ink::default();
        let mut flat_gray = Ink::default();
        let mut inside = false;
        for t in t0.ceil() as i64..=t1.floor() as i64 {
            let Some((x, y, rgb)) = region.nearest(frame, s as f64, t as f64) else {
                continue;
            };
            inside = true;
            if (0..3).all(|i| (f32::from(rgb[i]) - bg[i]).abs() < BACKGROUND_SLOP)
                || guides.is_ruling(x, y, rgb)
            {
                continue;
            }
            let ink = Ink::new(rgb, bg);
            let (color, gray) = if guides.straight_vote(x, y) {
                (&mut flat_color, &mut flat_gray)
            } else {
                (&mut color, &mut gray)
            };
            if ink.chroma >= VOTE_CHROMA
                && ink.prominence() > color.prominence()
                && hint.is_none_or(|h| h.chroma < HINT_CHROMA || h.agrees(ink))
            {
                *color = ink;
            }
            if ink.chroma < NEUTRAL_SCATTER + NEUTRAL_REL_SCATTER * ink.contrast
                && ink.contrast > gray.contrast
            {
                *gray = ink;
            }
        }
        // Compression halos around a constant level are too faint to establish
        // a second curve. Count columns with visible ink away from the ridge.
        let strongest = flat_color.contrast.max(flat_gray.contrast);
        if color.contrast.max(gray.contrast)
            >= MIN_GRAY_CONTRAST.max((strongest / 2.).min(VISIBLE_VOTE_CONTRAST))
        {
            clear_columns += 1;
        }
        // Keep one vote per column also for a genuinely constant signal.
        all_colors.push(if color.prominence() >= flat_color.prominence() {
            color
        } else {
            flat_color
        });
        all_neutral.push(if gray.contrast >= flat_gray.contrast {
            gray
        } else {
            flat_gray
        });
        sampled += usize::from(inside);
        if color.chroma >= VOTE_CHROMA {
            colors.push(color);
        }
        if gray.contrast >= MIN_GRAY_CONTRAST {
            neutral.push(gray);
        }
    }
    let min_votes = sampled.div_ceil(MIN_COVERAGE_DIVISOR).max(1);
    // Prefer changing ordinates across the plot. A lone constant level still
    // supplies the stroke when no coherent alternative spans enough columns.
    if include_levels || clear_columns < min_votes {
        colors = all_colors
            .into_iter()
            .filter(|v| v.chroma >= VOTE_CHROMA)
            .collect();
        neutral = all_neutral
            .into_iter()
            .filter(|v| v.contrast >= MIN_GRAY_CONTRAST)
            .collect();
    }
    // A nominal or eyedropper hue can guide selection even after JPEG has
    // reduced the chroma. Otherwise choose the most frequent hue direction.
    let colored_hint = hint.filter(|h| h.chroma >= HINT_CHROMA);
    let hue = colored_hint.or_else(|| {
        colors
            .iter()
            .copied()
            .max_by_key(|a| colors.iter().filter(|b| a.agrees(**b)).count())
    });
    if let Some(h) = hue {
        colors.retain(|c| h.agrees(*c));
    }
    if let Some(h) = colored_hint
        && colors.len() < min_votes
    {
        // A JPEG stroke may retain only a few RGB levels of its original hue.
        if neutral.len() < min_votes
            || neutral
                .iter()
                .filter(|c| c.chroma >= 1. && h.agrees(**c))
                .count()
                < min_votes.div_ceil(2)
        {
            return None;
        }
    }
    // A black stroke antialiased over a tinted grid acquires a faint hue.
    // Keep it neutral if the darker neutral core persists across the image.
    let darker_core = hint.is_none()
        && colors.len() >= min_votes
        && neutral.len() >= min_votes
        && neutral.len() * 2 >= colors.len()
        && {
            let ci = colors.len() * 3 / 4;
            let ni = neutral.len() / 2;
            let c = colors
                .select_nth_unstable_by(ci, |a, b| a.contrast.total_cmp(&b.contrast))
                .1;
            let n = neutral
                .select_nth_unstable_by(ni, |a, b| a.contrast.total_cmp(&b.contrast))
                .1;
            n.contrast > DARK_CORE_RATIO * c.contrast && c.chroma < MAX_TINT_CHROMA
        };
    let mut votes = if !darker_core
        && colors.len() >= min_votes
        && hint.is_none_or(|h| h.chroma >= HINT_CHROMA)
    {
        colors
    } else {
        neutral
    };
    if votes.len() < min_votes {
        return None;
    }
    votes.sort_unstable_by(|a, b| a.contrast.total_cmp(&b.contrast));
    let sample = &votes[votes.len() * CORE_LOW_PERCENT / 100
        ..=(votes.len() * CORE_HIGH_PERCENT / 100).min(votes.len() - 1)];
    let color = std::array::from_fn(|i| {
        (sample.iter().map(|v| u32::from(v.rgb[i])).sum::<u32>() as f32 / sample.len() as f32)
            .round() as u8
    });
    let mixture = Mixture::new(background, color, params.color_tolerance);
    let mut peaks: Vec<_> = votes.iter().map(|v| mixture.alpha(v.rgb)).collect();
    let n = peaks.len() / 2;
    let peak = *peaks.select_nth_unstable_by(n, f32::total_cmp).1;
    Some((color, peak.max(MIN_TYPICAL_PEAK)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixture_in_srgb_penalizes_off_color_pixels() {
        let m = Mixture::new([255.; 3], [0, 0, 255], 22.);
        assert_eq!(m.alpha([255; 3]), 0.);
        assert_eq!(m.alpha([0, 0, 255]), 1.);
        assert!((m.alpha([128, 128, 255]) - 127. / 255.).abs() < 1e-6);
        assert!(m.alpha([128; 3]) < 1e-6);
        assert_eq!(Mixture::new([255.; 3], [255; 3], 22.).alpha([0; 3]), 0.);
    }
}
