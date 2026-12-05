use crate::{
    Error, RgbImage,
    region::{Quad, Region, pixel_range},
};
use image::Rgb;
use rstar::{PointDistance, primitives::Line};
use serde::{Deserialize, Serialize};

/// Brush radius and centerline in source image coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EraseStroke {
    pub radius: f64,
    pub points: Vec<[f64; 2]>,
}

impl EraseStroke {
    pub(crate) fn validate(&self) -> Result<(), Error> {
        if self.radius.is_finite()
            && self.radius > 0.
            && !self.points.is_empty()
            && self.points.iter().flatten().all(|v| v.is_finite())
        {
            Ok(())
        } else {
            Err(Error::Values(
                "У штриха ластика должны быть точки и положительный конечный радиус",
            ))
        }
    }
}

/// Paint pixel centers within the brush with the background measured on the original area.
pub fn erase_strokes(
    image: &RgbImage,
    area: &Quad,
    strokes: &[EraseStroke],
) -> Result<RgbImage, Error> {
    let background = Rgb(Region::new(image, area)?
        .background
        .map(|v| v.round() as u8));
    let mut copy = image.clone();
    for stroke in strokes {
        stroke.validate()?;
        let r = stroke.radius;
        let mut a = stroke.points[0];
        for &b in &stroke.points {
            let line = Line::new(a, b);
            let xs = pixel_range((a[0].min(b[0]) - r, a[0].max(b[0]) + r), image.width());
            let ys = pixel_range((a[1].min(b[1]) - r, a[1].max(b[1]) + r), image.height());
            for y in ys {
                for x in xs.clone() {
                    if line.distance_2(&[f64::from(x) + 0.5, f64::from(y) + 0.5]) <= r * r {
                        copy.put_pixel(x, y, background);
                    }
                }
            }
            a = b;
        }
    }
    Ok(copy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Frame, Settings};
    use anyhow::Result;

    #[test]
    fn two_brush_caps_remove_a_same_color_annotation_without_changing_the_curve() -> Result<()> {
        let im = RgbImage::from_fn(120, 70, |x, y| {
            if ((5..65).contains(&x) && y == 40) || ((78..112).contains(&x) && y == 25) {
                Rgb([20, 40, 180])
            } else {
                Rgb([244, 245, 242])
            }
        });
        let area = [[0., 0.], [120., 0.], [120., 70.], [0., 70.]];
        let frame = Frame::new(area[3], area[2], area[0])?;
        let trace = |image| Settings::default().trace(image, &frame, &area);
        assert!(trace(&im)?.parts.iter().flatten().any(|p| p[0] > 80.));
        let stroke = EraseStroke {
            radius: 2.5,
            points: vec![[78.5, 25.5], [111.5, 25.5]],
        };
        let clean = erase_strokes(&im, &area, &[stroke])?;
        assert_eq!(clean.get_pixel(80, 25).0, [244, 245, 242]);
        assert!(trace(&clean)?.parts.iter().flatten().all(|p| p[0] < 66.));
        for (x, y, p) in im.enumerate_pixels() {
            if y != 25 || !(78..112).contains(&x) {
                assert_eq!(clean.get_pixel(x, y), p);
            }
        }
        let dot = EraseStroke {
            radius: 0.5,
            points: vec![[12.5, 40.5]],
        };
        let with_dot = erase_strokes(&im, &area, &[dot])?;
        assert_eq!(with_dot.get_pixel(12, 40).0, [244, 245, 242]);
        assert_eq!(with_dot.get_pixel(13, 40), im.get_pixel(13, 40));
        Ok(())
    }
}
