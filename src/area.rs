use crate::{
    Calibration, Error, Frame, RgbImage,
    region::{Quad, extent},
};

type Point = [f64; 2];

fn coordinates(axis: usize, normal: f64, along: f64) -> Point {
    if axis == 0 {
        [normal, along]
    } else {
        [along, normal]
    }
}

fn light(pixel: &image::Rgb<u8>) -> i16 {
    (i16::from(pixel[0]) + 2 * i16::from(pixel[1]) + i16::from(pixel[2])) / 4
}

struct Scan<'a> {
    image: &'a RgbImage,
    frame: &'a Frame,
    axis: usize,
    paper: i16,
}

impl Scan<'_> {
    fn ink(&self, normal: f64, along: f64) -> i16 {
        let [x, y] = self.frame.to_pixel(coordinates(self.axis, normal, along));
        if x < 0. || y < 0. {
            return 0;
        }
        self.image
            .get_pixel_checked(x as u32, y as u32)
            .map_or(0, |p| (light(p) - self.paper).abs())
    }

    // Sample profiles across the span between the perpendicular calibration marks.
    // Votes from adjacent bins tolerate rasterization and slightly imperfect clicks.
    fn rulings(&self, edges: (f64, f64), span: f64) -> Vec<f64> {
        const SAMPLES: usize = 40;
        let phase = self.frame.to_axes([0.5, 0.5])[self.axis].fract();
        let start = (edges.0 - phase).floor() + phase;
        let n = (edges.1 - start).ceil() as usize + 1;
        let mut weight = vec![0.; n];
        let mut support = vec![0; n];
        let mut votes = vec![0; n];
        let mut row = vec![0; n];
        for j in 0..SAMPLES {
            let along = span * (j as f64 + 0.5) / SAMPLES as f64;
            for (i, value) in row.iter_mut().enumerate() {
                *value = self.ink(start + i as f64, along);
            }
            for (i, w) in row.windows(7).enumerate() {
                let flank = w[0].max(w[6]);
                let contrast = w[3] - flank;
                if contrast >= 16 {
                    support[i + 3] += 1;
                    weight[i + 3] += f64::from(contrast);
                }
                if w[2].max(w[3]).max(w[4]) - flank >= 16 {
                    votes[i + 3] += 1;
                }
            }
        }
        for (w, hits) in weight.iter_mut().zip(support) {
            if hits < SAMPLES / 3 {
                *w = 0.;
            }
        }
        let mut lines = Vec::new();
        let mut i = 0;
        while i < n {
            if votes[i] < SAMPLES * 2 / 3 || weight[i] == 0. {
                i += 1;
                continue;
            }
            let first = i;
            while i < n && votes[i] >= SAMPLES * 2 / 3 && weight[i] > 0. {
                i += 1;
            }
            let w = &weight[first..i];
            let total: f64 = w.iter().sum();
            if w.len() <= 12 {
                lines.push(
                    start
                        + first as f64
                        + w.iter().enumerate().map(|(j, s)| j as f64 * s).sum::<f64>() / total,
                );
            }
        }
        lines
    }

    // Does the crossing line end here? Probe a narrow strip to either side of
    // the crossing, beyond the width of a tick or the antialiasing fringe.
    fn crosses(&self, line: f64, at: f64, sign: f64) -> bool {
        (6..28)
            .filter(|i| {
                let p = at + sign * f64::from(*i);
                let a = self.ink(line - 4., p);
                let b = self.ink(line + 4., p);
                (-1..=1).any(|j| {
                    let v = self.ink(line + f64::from(j), p);
                    v - a.max(b) >= 16
                })
            })
            .count()
            >= 14
    }
}

impl Calibration {
    /// Outermost plot rulings, inset by two pixels. Missing sides extend to the image boundary.
    pub fn frame_area(&self, image: &RgbImage) -> Result<Quad, Error> {
        if image.width() == 0 || image.height() == 0 {
            return Err(Error::InvalidArea);
        }
        let (w, h) = (f64::from(image.width()), f64::from(image.height()));
        let picture = [[0., 0.], [w, 0.], [w, h], [0., h]].map(|p| self.frame.to_axes(p));
        let span = self.frame.to_axes(self.search_area(0.)?[2]);
        // Measure paper inside the marks so a bright slit between two dark strokes
        // does not become a third ruling. This also works for light ink on dark paper.
        let mut samples: [i16; 49] = std::array::from_fn(|i| {
            let p = [i % 7, i / 7].map(|n| (n as f64 + 0.5) / 7.);
            let [x, y] = self.frame.to_pixel([p[0] * span[0], p[1] * span[1]]);
            light(image.get_pixel(x.clamp(0., w - 1.) as u32, y.clamp(0., h - 1.) as u32))
        });
        samples.select_nth_unstable(24);
        let scans = [0, 1].map(|axis| Scan {
            image,
            paper: samples[24],
            frame: &self.frame,
            axis,
        });
        let lines = [0, 1].map(|axis| scans[axis].rulings(extent(&picture, axis), span[1 - axis]));
        let mut bounds = [[0.; 2]; 2];
        for axis in 0..2 {
            let (lo, hi) = extent(&picture, axis);
            for (end, sign, limit) in [(0, 1., lo), (1, -1., hi)] {
                let mark = if end == 0 { 0. } else { span[axis] };
                let is_frame = |&&at: &&f64| {
                    if sign * (at - mark) > 2. {
                        return false;
                    }
                    let cross = &scans[1 - axis];
                    let mut inside = 0;
                    let mut ending = 0;
                    for &p in &lines[1 - axis] {
                        if cross.crosses(p, at, sign) {
                            inside += 1;
                            if !cross.crosses(p, at, -sign) {
                                ending += 1;
                            }
                        }
                    }
                    ending > 0 && 2 * ending > inside
                };
                let found = if end == 0 {
                    lines[axis].iter().find(is_frame)
                } else {
                    lines[axis].iter().rev().find(is_frame)
                };
                bounds[axis][end] = found.map_or(limit, |at| at + sign * 2.);
            }
            if bounds[axis][0] >= bounds[axis][1] {
                return Err(Error::InvalidArea);
            }
        }
        let [[l, r], [b, t]] = bounds;
        Ok([[l, b], [r, b], [r, t], [l, t]].map(|p| self.frame.to_pixel(p)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AxisInput, Scale};
    use anyhow::Result;
    use image::Rgb;

    fn chart(angle: f64, complete: bool) -> Result<(Calibration, RgbImage)> {
        let (s, c) = angle.to_radians().sin_cos();
        let pixel = |x: f64, y: f64| [120.5 + c * x + s * y, 100.5 + s * x - c * y];
        let axis = AxisInput {
            values: ["0".into(), "1".into()],
            scale: Scale::Linear,
        };
        let cal = Calibration::new(
            [pixel(-42., -28.), pixel(46., -28.), pixel(-42., 31.)],
            &axis,
            &axis,
        )?;
        let image = RgbImage::from_fn(245, 200, |x, y| {
            let x = f64::from(x) - 120.;
            let y = f64::from(y) - 100.;
            let (x, y) = (x * c + y * s, x * s - y * c);
            let inside = x >= -90.6 && y >= -67.6 && (!complete || (x <= 90.6 && y <= 67.6));
            let mut rgb = [253; 3];
            if inside {
                if (x + 70.).abs() < 0.55 || (y - 55.).abs() < 0.55 {
                    rgb = [120; 3];
                }
                if (y + 47.).abs() < 0.65 && x < 78. {
                    rgb = [12; 3];
                }
                if (x - 75.).abs() < 0.6 && (y as i32) % 6 < 3 {
                    rgb = [180; 3];
                }
                if (x + 90.).abs() < 0.66
                    || (y + 67.).abs() < 0.66
                    || complete && ((x - 90.).abs() < 0.66 || (y - 67.).abs() < 0.66)
                {
                    rgb = [0; 3];
                }
            }
            Rgb(rgb)
        });
        Ok((cal, image))
    }

    #[test]
    fn full_frame_surrounds_dark_grid_and_long_plateau_even_when_rotated() -> Result<()> {
        for angle in [0., 3., -12.] {
            let (c, im) = chart(angle, true)?;
            let q = c.frame_area(&im)?.map(|p| c.frame.to_axes(p));
            for (p, expected) in
                q.into_iter()
                    .zip([[-46., -37.], [130., -37.], [130., 93.], [-46., 93.]])
            {
                assert!(
                    (p[0] - expected[0]).abs() < 0.8 && (p[1] - expected[1]).abs() < 0.8,
                    "{angle}: {p:?}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn a_narrow_paper_gap_separates_the_frame_from_a_parallel_stroke() -> Result<()> {
        for offset in 4..=7 {
            let (c, mut im) = chart(0., true)?;
            for y in 34..168 {
                im.put_pixel(30, y, Rgb([95; 3]));
                im.put_pixel(31, y, Rgb([195; 3]));
                im.put_pixel(30 + offset, y, Rgb([170; 3]));
                im.put_pixel(31 + offset, y, Rgb([127; 3]));
            }
            let q = c.frame_area(&im)?;
            assert!((q[0][0] - 32.5).abs() < 1., "{offset}: {q:?}");
        }
        Ok(())
    }

    #[test]
    fn missing_sides_extend_to_image_edges_past_grid_and_plateau() -> Result<()> {
        let (c, im) = chart(0., false)?;
        let q = c.frame_area(&im)?;
        assert_eq!(q, [[32.5, 165.5], [245., 165.5], [245., 0.], [32.5, 0.]]);
        Ok(())
    }
}
