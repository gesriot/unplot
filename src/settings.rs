use crate::{Error, Frame, Output, OutputMode, RgbImage, Trace, TraceParams};

/// Tracing and presentation controls in image pixels.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct Settings {
    /// Color, membership thresholds and continuity of the selected stroke.
    #[serde(flatten)]
    pub params: TraceParams,
    /// Override the measured pen thickness in pixels.
    pub line_width: Option<f64>,
    /// Remove detached parts confined to this radius from their first point.
    pub speck_radius: f64,
    /// Optional gap limit between already selected stroke ends, in pixels.
    pub end_gap_px: Option<f64>,
    /// Representation of the measured curve.
    pub output: OutputMode,
    /// Quadratic smoothing window in columns, zero or an odd number of at least three.
    pub smooth_window: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            params: TraceParams::default(),
            line_width: None,
            end_gap_px: None,
            speck_radius: 5.,
            output: OutputMode::Auto,
            smooth_window: 0,
        }
    }
}

impl Settings {
    pub(crate) fn check_path(&self, max_width: f64) -> Result<(), Error> {
        let p = &self.params;
        if !p.color_tolerance.is_finite() || p.color_tolerance <= 0. {
            return Err(Error::Values(
                "Допуск цвета должен быть положительным числом",
            ));
        }
        if self.line_width.is_some_and(|w| !(w > 0. && w <= max_width)) {
            return Err(Error::Values(
                "Толщина линии должна быть положительной и не больше диагонали изображения",
            ));
        }
        if !(p.weak_threshold > 0.
            && p.weak_threshold <= p.strong_threshold
            && p.strong_threshold <= 1.)
        {
            return Err(Error::Values(
                "Порог должен быть больше нуля и не больше единицы, слабый порог не может превышать сильный",
            ));
        }
        if !self.speck_radius.is_finite() || self.speck_radius < 0. {
            return Err(Error::Values(
                "Радиус пятна должен быть конечным и неотрицательным",
            ));
        }
        if !p.max_gap_px.is_finite() || p.max_gap_px < 0. {
            return Err(Error::Values(
                "Длина разрыва должна быть конечной и неотрицательной",
            ));
        }
        if ![
            p.jump_penalty,
            p.gap_penalty,
            p.gap_open,
            p.max_gap_widths,
            self.end_gap_px.unwrap_or(0.),
        ]
        .iter()
        .all(|v| v.is_finite() && *v >= 0.)
        {
            return Err(Error::InvalidTraceParams);
        }
        Ok(())
    }

    /// Measure the path and its stroke profiles inside the search area.
    pub fn trace(
        &self,
        image: &RgbImage,
        frame: &Frame,
        area: &[[f64; 2]; 4],
    ) -> Result<Trace, Error> {
        self.trace_with_guide(image, frame, area, None)
    }

    /// Restrict pigment and path selection to an optional guide in source pixels.
    pub fn trace_with_guide(
        &self,
        image: &RgbImage,
        frame: &Frame,
        area: &[[f64; 2]; 4],
        guide: Option<&crate::Guide>,
    ) -> Result<Trace, Error> {
        crate::trace::trace_with(image, frame, area, self, guide)
    }

    /// Present an existing trace using the selected mode and smoothing window.
    pub fn output(&self, traced: &Trace, frame: &Frame) -> Result<Output, Error> {
        traced.output_smoothed(frame, self.output, self.smooth_window)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum Preset {
    #[default]
    Auto,
    Smooth,
    Steps,
    Noisy,
    Dashed,
    Scan,
}

impl Preset {
    /// Starting controls for this kind of image.
    pub fn settings(self) -> Settings {
        let mut s = Settings::default();
        match self {
            Self::Auto => {}
            Self::Smooth => {
                s.output = OutputMode::Simplified(crate::DEFAULT_TOLERANCE);
                s.smooth_window = 5;
                s.params.color_tolerance = 36.;
            }
            Self::Steps => s.output = OutputMode::Steps,
            Self::Noisy => s.output = OutputMode::Envelope,
            Self::Dashed => {
                s.output = OutputMode::Columns;
                s.params.color_tolerance = 36.;
                s.end_gap_px = Some(16.);
            }
            Self::Scan => s.output = OutputMode::Simplified(crate::DEFAULT_TOLERANCE),
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use image::Rgb;
    const BLUE: Rgb<u8> = Rgb([20, 30, 220]);

    fn draw(width: u32, height: u32, pixel: impl Fn(u32, u32) -> bool) -> RgbImage {
        RgbImage::from_fn(width, height, |x, y| {
            if pixel(x, y) { BLUE } else { Rgb([255; 3]) }
        })
    }
    fn scan(im: &RgbImage, s: &Settings) -> Result<(Frame, Trace)> {
        let (w, h) = (f64::from(im.width()), f64::from(im.height()));
        let area = [[0., 0.], [w, 0.], [w, h], [0., h]];
        let f = Frame::new(area[0], area[1], area[3])?;
        let t = s.trace(im, &f, &area)?;
        Ok((f, t))
    }
    #[test]
    fn defaults_and_explicit_three_pixel_pen_keep_the_measured_path() -> Result<()> {
        let im = draw(100, 48, |x, y| {
            (7..92).contains(&x) && (20..23).contains(&y)
        });
        let mut s = Settings::default();
        assert_eq!(s, Preset::Auto.settings());
        let (f, t) = scan(&im, &s)?;
        let old = crate::trace(
            &im,
            &f,
            &[[0., 0.], [100., 0.], [100., 48.], [0., 48.]],
            &s.params,
        )?;
        assert_eq!(
            (t.width, &t.parts, &t.filled),
            (3., &old.parts, &old.filled)
        );
        assert_eq!(
            s.output(&t, &f)?.parts,
            old.output(&f, OutputMode::Auto)?.parts
        );
        s.line_width = Some(3.);
        assert_eq!(scan(&im, &s)?.1.parts, t.parts);
        for w in [0., -1., f64::NAN, f64::INFINITY] {
            s.line_width = Some(w);
            assert!(scan(&im, &s).is_err());
        }
        Ok(())
    }
    #[test]
    fn detached_four_pixel_spot_uses_the_requested_radius() -> Result<()> {
        let im = draw(100, 48, |x, y| {
            ((5..55).contains(&x) && y == 10) || ((77..81).contains(&x) && (25..29).contains(&y))
        });
        let mut s = Settings {
            speck_radius: 1.,
            ..Default::default()
        };
        let (f, t) = scan(&im, &s)?;
        assert_eq!(t.parts.len(), 2);
        assert_eq!(t.output(&f, OutputMode::Envelope)?.parts.len(), 4);
        s.speck_radius = 7.;
        let t = scan(&im, &s)?.1;
        assert_eq!(t.parts.len(), 1);
        assert_eq!(t.output(&f, OutputMode::Envelope)?.parts.len(), 2);
        Ok(())
    }
    #[test]
    fn sixteen_blank_columns_join_in_the_dashed_preset() -> Result<()> {
        for pen in [1, 3] {
            let im = draw(112, 48, |x, y| {
                (20..20 + pen).contains(&y) && (6..102).contains(&x) && (x - 6) % 38 < 22
            });
            let (_, a) = scan(&im, &Settings::default())?;
            let (f, b) = scan(&im, &Preset::Dashed.settings())?;
            assert!(a.parts.len() > 1);
            assert_eq!(b.parts.len(), 1);
            let mut disabled = Preset::Dashed.settings();
            disabled.params.max_gap_px = 0.;
            let (_, separate) = scan(&im, &disabled)?;
            assert!(separate.parts.len() > 1 && separate.filled.is_empty());
            assert!(!b.filled.is_empty());
            let out = b.output(&f, OutputMode::Envelope)?;
            assert_eq!(out.parts.len(), 2);
            assert!(
                out.parts[0]
                    .windows(2)
                    .all(|w| (w[1][0] - w[0][0] - 1.).abs() < 1e-8)
            );
        }
        Ok(())
    }
    #[test]
    fn envelope_follows_ink_extents_of_a_two_column_square_wave() -> Result<()> {
        // One rising or falling side per column, with quiet tails to measure the pen.
        let mut im = draw(120, 50, |x, y| (6..112).contains(&x) && y == 23);
        for x in 35..85 {
            let y = |x| if x % 2 == 0 { 18_u32 } else { 28_u32 };
            for row in y(x).min(y(x + 1))..=y(x).max(y(x + 1)) {
                im.put_pixel(x, row, BLUE);
            }
        }
        let (f, t) = scan(&im, &Settings::default())?;
        let out = t.output(&f, OutputMode::Envelope)?;
        assert_eq!(out.parts.len(), 2);
        let mut checked = [0; 2];
        for (&lo, &hi) in out.parts[0].iter().zip(&out.parts[1]) {
            if (40. ..80.).contains(&lo[0]) {
                assert!((lo[1] - 18.5).abs() < 1. && (hi[1] - 28.5).abs() < 1.);
                checked[0] += 1;
            } else if (10. ..30.).contains(&lo[0]) {
                assert!(hi[1] - lo[1] <= 0.5);
                checked[1] += 1;
            }
        }
        assert_eq!(checked, [40, 20]);
        assert_eq!(
            out.parts,
            t.output_smoothed(&f, OutputMode::Envelope, 9)?.parts
        );
        Ok(())
    }
}
