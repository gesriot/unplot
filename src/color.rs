/// Select the strongest RGB contrast in a clipped 5 by 5 neighborhood.
pub fn sample_line_color(
    image: &crate::RgbImage,
    [x, y]: [u32; 2],
    background: [f64; 3],
) -> Option<[u8; 3]> {
    if x >= image.width() || y >= image.height() {
        return None;
    }
    let distance = |rgb: [u8; 3]| {
        (0..3)
            .map(|i| (f64::from(rgb[i]) - background[i]).powi(2))
            .sum::<f64>()
    };
    let mut best = image.get_pixel(x, y).0;
    let mut score = distance(best);
    for j in y.saturating_sub(2)..=y.saturating_add(2).min(image.height() - 1) {
        for i in x.saturating_sub(2)..=x.saturating_add(2).min(image.width() - 1) {
            let rgb = image.get_pixel(i, j).0;
            let d = distance(rgb);
            if d > score {
                best = rgb;
                score = d;
            }
        }
    }
    Some(best)
}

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
        let [r, g, b] = rgb.map(|v| usize::from(v >> 4));
        let bin = &mut self.bins[r * 256 + g * 16 + b];
        bin[0] += 1;
        for (sum, c) in bin[1..].iter_mut().zip(rgb) {
            *sum += u64::from(c);
        }
    }

    pub(crate) fn background(&self) -> Option<[f64; 3]> {
        let &[count, r, g, b] = self.bins.iter().max_by_key(|bin| bin[0])?;
        (count != 0).then(|| [r, g, b].map(|v| v as f64 / count as f64))
    }
}

pub(crate) fn contrast(bg: [f64; 3], rgb: [u8; 3]) -> f64 {
    (0..3)
        .map(|c| (bg[c] - f64::from(rgb[c])).abs())
        .fold(0., f64::max)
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
        self.membership(pixel, f32::INFINITY).0
    }

    /// Membership and strength along the background-to-stroke color segment.
    /// For an exterior pixel the segment ends at the strongest observed interior ink.
    pub(crate) fn membership(&self, pixel: [u8; 3], limit: f32) -> (f32, f32) {
        let d: [f32; 3] = std::array::from_fn(|i| f32::from(pixel[i]) - self.background[i]);
        let dot: f32 = (0..3).map(|i| d[i] * self.direction[i]).sum();
        if dot <= 0. {
            return (0., 0.);
        }
        // A pale measured core can have darker pixels of the same hue at a
        // bend. Saturate membership without treating that extra ink as off-hue.
        let a = dot / self.norm2;
        let projection = a.min(limit);
        let residual2: f32 = (0..3)
            .map(|i| (d[i] - projection * self.direction[i]).powi(2))
            .sum();
        (
            a.min(1.) * (-(residual2.sqrt() / self.tolerance).powi(2)).exp(),
            a,
        )
    }
}

// Sampling at most 192 columns keeps thin curves represented on wide charts.
const SAMPLE_COLUMNS: f64 = 192.;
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
// The upper-middle decile range favors solid cores and omits isolated dark marks.
const CORE_LOW_PERCENT: usize = 75;
const CORE_HIGH_PERCENT: usize = 90;
// A changing signal should have at least half the prominence of a straight
// alternative; 36 levels suffice even next to a black axis.
const VISIBLE_VOTE_CONTRAST: f32 = 36.;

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
    band: Option<&crate::guide::Band>,
) -> Option<([u8; 3], f32)> {
    let background = region.background;
    let bg = background.map(|v| v as f32);
    const PAPER_NOISE: f32 = 10.; // Small deviations from paper can be scan noise.
    let hint = params.line_color.map(|rgb| Ink::new(rgb, bg));
    let mut columns = Vec::new();
    let mut sampled = 0;
    let mut clear_columns = 0;
    let [[s0, s1], [t0, t1]] = region.bounds(frame);
    let step = ((s1 - s0 + 1.) / SAMPLE_COLUMNS).ceil().max(1.) as usize;
    for s in (s0.ceil() as i64..=s1.floor() as i64).step_by(step) {
        let mut votes = [[Ink::default(); 2]; 2];
        let mut inside = false;
        let (lo, hi) = band.map_or((t0, t1), |b| b.bounds(s));
        for t in lo.max(t0).ceil() as i64..=hi.min(t1).floor() as i64 {
            if band.is_some_and(|b| !b.contains(s, t)) {
                continue;
            }
            let Some((x, y, rgb)) = region.nearest(frame, s as f64, t as f64) else {
                continue;
            };
            inside = true;
            if (0..3).all(|c| (f32::from(rgb[c]) - bg[c]).abs() < PAPER_NOISE)
                || guides.is_ruling(x, y, rgb)
            {
                continue;
            }
            let ink = Ink::new(rgb, bg);
            let [color, gray] = &mut votes[usize::from(guides.straight_vote(x, y))];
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
        let [[color, gray], [flat_color, flat_gray]] = votes;
        let strongest = flat_color.contrast.max(flat_gray.contrast);
        if color.contrast.max(gray.contrast)
            >= MIN_GRAY_CONTRAST.max((strongest / 2.).min(VISIBLE_VOTE_CONTRAST))
        {
            clear_columns += 1;
        }
        sampled += usize::from(inside);
        columns.push(votes);
    }
    let min_votes = sampled.div_ceil(MIN_COVERAGE_DIVISOR).max(1);
    // Count plateau ink on the second vote or when little ink remains away from straight lines.
    let use_levels = include_levels || clear_columns < min_votes;
    let mut colors = Vec::new();
    let mut neutral = Vec::new();
    for [[mut color, mut gray], [flat_color, flat_gray]] in columns {
        if use_levels && flat_color.prominence() > color.prominence() {
            color = flat_color;
        }
        if use_levels && flat_gray.contrast > gray.contrast {
            gray = flat_gray;
        }
        if color.chroma >= VOTE_CHROMA {
            colors.push(color);
        }
        if gray.contrast >= MIN_GRAY_CONTRAST {
            neutral.push(gray);
        }
    }
    // The most frequent hue direction is shared by the visible stroke cores.
    let hue = colors
        .iter()
        .copied()
        .max_by_key(|a| colors.iter().filter(|b| a.agrees(**b)).count());
    if let Some(h) = hue {
        colors.retain(|c| h.agrees(*c));
    }
    // A black stroke antialiased over a tinted grid acquires a faint hue.
    // Keep it neutral if the darker neutral core persists across the image.
    let darker_core = hint.is_none()
        && colors.len() >= min_votes
        && neutral.len() >= min_votes
        && neutral.len() * 2 >= colors.len()
        && {
            let quantile = |v: &mut [Ink], i| {
                v.select_nth_unstable_by(i, |a, b| a.contrast.total_cmp(&b.contrast))
                    .1
                    .contrast
            };
            let ci = colors.len() * 3 / 4;
            let ni = neutral.len() / 2;
            quantile(&mut neutral, ni) > DARK_CORE_RATIO * quantile(&mut colors, ci)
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
    Some((color, peak))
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

    #[test]
    fn sampled_pixel_uses_background_and_clips_at_the_edge() {
        let mut image =
            crate::RgbImage::from_raw(6, 5, vec![250; 90]).expect("buffer matches 6 by 5 RGB");
        image.get_pixel_mut(3, 2).0 = [10, 20, 180];
        image.get_pixel_mut(0, 0).0 = [0; 3];
        assert_eq!(
            sample_line_color(&image, [4, 0], [250.; 3]),
            Some([10, 20, 180])
        );
        assert_eq!(sample_line_color(&image, [0, 1], [250.; 3]), Some([0; 3]));
        assert_eq!(sample_line_color(&image, [0, 1], [0.; 3]), Some([250; 3]));
        assert_eq!(sample_line_color(&image, [6, 3], [0.; 3]), None);
    }
}
