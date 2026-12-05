use crate::{ChartError, Family};
use ab_glyph::{Font, FontRef, OutlinedGlyph, PxScaleFont, ScaleFont, point};
use tiny_skia::Pixmap;

pub(crate) struct Face(PxScaleFont<FontRef<'static>>);

impl Face {
    pub(crate) fn new(family: Family, bold: bool, pt: f32, dpi: f32) -> Self {
        let bytes: &[u8] = match (family, bold) {
            (Family::Sans, false) => include_bytes!("../fonts/LiberationSans-Regular.ttf"),
            (Family::Sans, true) => include_bytes!("../fonts/LiberationSans-Bold.ttf"),
            (Family::Serif, false) => include_bytes!("../fonts/LiberationSerif-Regular.ttf"),
            (Family::Serif, true) => include_bytes!("../fonts/LiberationSerif-Bold.ttf"),
        };
        let font = FontRef::try_from_slice(bytes).expect("embedded Liberation font is valid");
        let scale = font
            .pt_to_px_scale(pt * dpi / 96.)
            .expect("embedded font has an em size");
        Self(font.into_scaled(scale))
    }

    pub(crate) fn height(&self) -> f32 {
        self.0.height()
    }

    pub(crate) fn caption(&self, text: &str) -> Result<Caption, ChartError> {
        let mut result = Caption::default();
        for line in text.lines() {
            let mut outlines = Vec::new();
            let (mut pen, mut left, mut right) = (0_f32, 0_f32, 0_f32);
            let (mut top, mut bottom) = (0_f32, self.height().ceil());
            let mut previous = None;
            for c in line.chars() {
                let mut face = self.0.clone();
                let mut id = face.glyph_id(c);
                let mut baseline = self.0.ascent();
                if id.0 == 0 {
                    let Some(i) = "⁰¹²³⁴⁵⁶⁷⁸⁹⁻".chars().position(|s| s == c)
                    else {
                        return Err(ChartError::Glyph(c));
                    };
                    face.scale = (self.height() * 0.68).into();
                    id = face.glyph_id(if i == 10 {
                        '−'
                    } else {
                        char::from(b'0' + i as u8)
                    });
                    baseline -= self.height() * 0.34;
                }
                if let Some(prev) = previous {
                    pen += face.kern(prev, id);
                }
                let mut glyph = id.with_scale(face.scale);
                glyph.position = point(pen, baseline);
                if let Some(outline) = face.outline_glyph(glyph) {
                    let b = outline.px_bounds();
                    left = left.min(b.min.x);
                    right = right.max(b.max.x);
                    top = top.min(b.min.y);
                    bottom = bottom.max(b.max.y);
                    outlines.push(outline);
                }
                pen += face.h_advance(id);
                previous = Some(id);
            }
            let width = right.max(pen).ceil() - left;
            result.width = result.width.max(width);
            result.lines.push(Line {
                outlines,
                left,
                width,
                top: result.height - top,
            });
            result.height += bottom - top;
        }
        Ok(result)
    }
}

struct Line {
    outlines: Vec<OutlinedGlyph>,
    left: f32,
    width: f32,
    top: f32,
}

#[derive(Default)]
pub(crate) struct Caption {
    lines: Vec<Line>,
    pub(crate) width: f32,
    pub(crate) height: f32,
}

impl Caption {
    /// Draw about the center of the measured box. Rotation is a quarter turn to the left.
    pub(crate) fn draw(&self, image: &mut Pixmap, cx: f32, cy: f32, rotate: bool) {
        let w = image.width() as i32;
        let h = image.height() as i32;
        let pixels = image.data_mut();
        for line in &self.lines {
            for outline in &line.outlines {
                let b = outline.px_bounds();
                let x0 = b.min.x - line.left - line.width * 0.5;
                let y0 = b.min.y + line.top - self.height * 0.5;
                let (x, y) = if rotate {
                    (cx + y0, cy - x0 - 1.)
                } else {
                    (cx + x0, cy + y0)
                };
                let (x, y) = (x.round() as i32, y.round() as i32);
                outline.draw(|i, j, coverage| {
                    let (col, row) = if rotate {
                        (x + j as i32, y - i as i32)
                    } else {
                        (x + i as i32, y + j as i32)
                    };
                    if (0..w).contains(&col) && (0..h).contains(&row) {
                        let at = 4 * (row as usize * w as usize + col as usize);
                        for channel in &mut pixels[at..at + 3] {
                            *channel = (f32::from(*channel) * (1. - coverage) + 32. * coverage)
                                .round() as u8;
                        }
                    }
                });
            }
        }
    }
}
