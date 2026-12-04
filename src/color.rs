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
        let a = (dot / self.norm2).min(1.);
        let residual2: f32 = (0..3).map(|i| (d[i] - a * self.direction[i]).powi(2)).sum();
        a * (-(residual2.sqrt() / self.tolerance).powi(2)).exp()
    }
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
