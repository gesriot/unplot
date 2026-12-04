use std::ops::Range;

use crate::{
    Error, Frame, RgbImage,
    color::{Histogram, Mixture},
    path,
    profile::{line_width, runs},
};

#[derive(Debug, Clone, Copy)]
pub struct TraceParams {
    /// Stroke color in 8-bit sRGB.
    pub line_color: [u8; 3],
    /// Residual color distance in 8-bit sRGB units.
    pub color_tolerance: f32,
    /// Minimum membership of a pixel that can extend a run.
    pub weak_threshold: f32,
    /// At least one pixel in each run must reach this membership.
    pub strong_threshold: f32,
    /// Cost per pixel of separation between successive runs.
    pub jump_penalty: f64,
    /// Cost per column spent in the gap state.
    pub gap_penalty: f64,
    /// Cost to enter or leave the gap state.
    pub gap_open: f64,
}

impl Default for TraceParams {
    fn default() -> Self {
        Self {
            line_color: [0, 0, 0],
            color_tolerance: 96.,
            weak_threshold: 0.24,
            strong_threshold: 0.28,
            jump_penalty: 2.,
            gap_penalty: 0.25,
            gap_open: 6.,
        }
    }
}

#[derive(Debug)]
#[non_exhaustive]
pub struct Trace {
    /// Separate polylines, in the original image's pixel coordinates.
    pub parts: Vec<Vec<[f64; 2]>>,
    pub background: [f64; 3],
    pub line_color: [u8; 3],
    /// Estimated line width in pixels, zero if the selected path is empty.
    pub width: f64,
}

type Quad = [[f64; 2]; 4];

fn convex(area: &Quad) -> bool {
    let mut turns = [0.; 4];
    for (i, turn) in turns.iter_mut().enumerate() {
        let [a, b, c] = [area[i], area[(i + 1) % 4], area[(i + 2) % 4]];
        *turn = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
    }
    turns.iter().all(|v| v.is_finite())
        && (turns.iter().all(|v| *v > 0.) || turns.iter().all(|v| *v < 0.))
}

fn extent(area: &Quad, axis: usize) -> (f64, f64) {
    area.iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
            (lo.min(p[axis]), hi.max(p[axis]))
        })
}

// Intersect the convex search area with a row or column, including its boundary.
fn span(area: &Quad, axis: usize, at: f64) -> (f64, f64) {
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    let other = 1 - axis;
    for i in 0..4 {
        let (a, b) = (area[i], area[(i + 1) % 4]);
        if at < a[axis].min(b[axis]) || at > a[axis].max(b[axis]) {
            continue;
        }
        if a[axis] == b[axis] {
            lo = lo.min(a[other]).min(b[other]);
            hi = hi.max(a[other]).max(b[other]);
        } else {
            let v = a[other] + (at - a[axis]) / (b[axis] - a[axis]) * (b[other] - a[other]);
            lo = lo.min(v);
            hi = hi.max(v);
        }
    }
    (lo, hi)
}

fn pixel_range((lo, hi): (f64, f64), limit: u32) -> Range<u32> {
    let start = (lo - 0.5).ceil() as u32;
    let end = ((hi - 0.5).floor() + 1.) as u32;
    start.min(limit)..end.min(limit)
}

struct AlphaMap {
    x: u32,
    y: u32,
    width: usize,
    height: usize,
    values: Vec<f32>,
}

impl AlphaMap {
    fn build(
        image: &RgbImage,
        area: &Quad,
        params: &TraceParams,
    ) -> Result<(Self, [f64; 3]), Error> {
        let xs = pixel_range(extent(area, 0), image.width());
        let ys = pixel_range(extent(area, 1), image.height());
        let (width, height) = (xs.len(), ys.len());
        let mut histogram = Histogram::new();
        let mut rows = Vec::with_capacity(height);
        for y in ys.clone() {
            let row = pixel_range(span(area, 1, f64::from(y) + 0.5), image.width());
            for x in row.clone() {
                histogram.add(image.get_pixel(x, y).0);
            }
            rows.push(row);
        }
        let bg = histogram.background().ok_or(Error::InvalidArea)?;
        let mixture = Mixture::new(bg, params.line_color, params.color_tolerance);
        let mut values = vec![0.; width * height];
        for ((y, row), dst) in ys.clone().zip(rows).zip(values.chunks_exact_mut(width)) {
            for x in row {
                dst[(x - xs.start) as usize] = mixture.alpha(image.get_pixel(x, y).0);
            }
        }
        Ok((
            Self {
                x: xs.start,
                y: ys.start,
                width,
                height,
                values,
            },
            bg,
        ))
    }

    fn get(&self, x: i64, y: i64) -> f32 {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return 0.;
        }
        self.values[y as usize * self.width + x as usize]
    }

    // Coordinates are relative to the center of the first source pixel.
    fn bilinear(&self, x: f64, y: f64) -> f32 {
        let (i, j) = (x.floor() as i64, y.floor() as i64);
        let (fx, fy) = ((x - i as f64) as f32, (y - j as f64) as f32);
        let top = self.get(i, j) * (1. - fx) + self.get(i + 1, j) * fx;
        let bottom = self.get(i, j + 1) * (1. - fx) + self.get(i + 1, j + 1) * fx;
        top * (1. - fy) + bottom * fy
    }
}

/// Trace one specified line color inside a convex quadrilateral in boundary order.
pub fn trace(
    image: &RgbImage,
    frame: &Frame,
    area: &[[f64; 2]; 4],
    params: &TraceParams,
) -> Result<Trace, Error> {
    if !(params.color_tolerance.is_finite()
        && params.color_tolerance > 0.
        && params.weak_threshold > 0.
        && params.weak_threshold <= params.strong_threshold
        && params.strong_threshold <= 1.
        && [params.jump_penalty, params.gap_penalty, params.gap_open]
            .iter()
            .all(|v| v.is_finite() && *v >= 0.))
    {
        return Err(Error::InvalidTraceParams);
    }
    if !convex(area) {
        return Err(Error::InvalidArea);
    }
    let (map, background) = AlphaMap::build(image, area, params)?;
    let mut lattice = *frame;
    lattice.origin = [f64::from(map.x) + 0.5, f64::from(map.y) + 0.5];
    let direct = lattice.u[1].abs() <= 1e-12;
    if direct {
        lattice.u = [lattice.u[0].signum(), 0.];
        lattice.v = [0., lattice.v[1].signum()];
    }
    let polygon = area.map(|p| lattice.to_axes(p));
    let x = f64::from(map.x);
    let y = f64::from(map.y);
    let right = x + map.width as f64;
    let bottom = y + map.height as f64;
    let bounds = [[x, y], [right, y], [right, bottom], [x, bottom]].map(|p| lattice.to_axes(p));
    let (s0, s1) = extent(&polygon, 0);
    let (b0, b1) = extent(&bounds, 0);
    let first = s0.max(b0).ceil() as i64;
    let sample = |s: i64, t: i64| {
        if direct {
            map.get(s * lattice.u[0] as i64, t * lattice.v[1] as i64)
        } else {
            let x = s as f64 * lattice.u[0] + t as f64 * lattice.v[0];
            let y = s as f64 * lattice.u[1] + t as f64 * lattice.v[1];
            map.bilinear(x, y)
        }
    };
    let mut columns = Vec::new();
    for s in first..=s1.min(b1).floor() as i64 {
        let (lo, hi) = span(&polygon, 0, s as f64);
        let (b_lo, b_hi) = span(&bounds, 0, s as f64);
        let ts = lo.max(b_lo).ceil() as i64..=hi.min(b_hi).floor() as i64;
        let column = runs(ts.map(|t| (t, sample(s, t))), params);
        columns.push(column);
    }
    let selected = path::viterbi(&columns, params);
    let width = line_width(&selected, first, sample, params);
    let parts = path::polylines(&selected, first, &lattice, width);
    Ok(Trace {
        parts,
        background,
        line_color: params.line_color,
        width,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use image::Rgb;

    const BLUE: [u8; 3] = [0, 0, 255];
    const AREA: Quad = [[0., 0.], [32., 0.], [32., 24.], [0., 24.]];

    fn params() -> TraceParams {
        TraceParams {
            line_color: BLUE,
            ..Default::default()
        }
    }
    fn frame() -> Result<Frame> {
        Ok(Frame::new([1.2, 21.3], [19.7, 21.3], [4., 0.])?)
    }

    #[test]
    fn horizontal_line_and_distant_blob() -> Result<()> {
        let mut im = RgbImage::from_pixel(32, 24, Rgb([255; 3]));
        for x in 0..32 {
            im.put_pixel(x, 16, Rgb(BLUE));
        }
        for y in 1..7 {
            for x in 8..15 {
                im.put_pixel(x, y, Rgb(BLUE));
            }
        }
        let result = trace(&im, &frame()?, &AREA, &params())?;
        let expected: Vec<_> = (0..32).map(|x| [f64::from(x) + 0.5, 16.5]).collect();
        assert_eq!(result.parts, [expected]);
        assert_eq!(result.width, 1.);
        assert_eq!(result.background, [255.; 3]);
        Ok(())
    }

    #[test]
    fn soft_line_uses_both_edges_of_weak_run() -> Result<()> {
        let mut im = RgbImage::from_pixel(32, 24, Rgb([255; 3]));
        for x in 0..32 {
            for (y, c) in [(9, 192), (10, 125), (11, 188)] {
                im.put_pixel(x, y, Rgb([c, c, 255]));
            }
        }
        let result = trace(&im, &frame()?, &AREA, &params())?;
        let expected = (9.5 * 63. + 10.5 * 130. + 11.5 * 67.) / 260.;
        assert_eq!(result.parts.len(), 1);
        assert_eq!(result.parts[0].len(), 32);
        assert!(
            result.parts[0]
                .iter()
                .all(|p| (p[1] - expected).abs() < 1e-6)
        );
        Ok(())
    }

    #[test]
    fn vertical_step_order_follows_neighbors() -> Result<()> {
        for (left, right) in [(4, 17), (17, 4)] {
            let mut im = RgbImage::from_pixel(32, 24, Rgb([255; 3]));
            for x in 0..32 {
                im.put_pixel(x, if x < 14 { left } else { right }, Rgb(BLUE));
            }
            for y in 4..=17 {
                im.put_pixel(14, y, Rgb(BLUE));
            }
            let r = trace(&im, &frame()?, &AREA, &params())?;
            assert_eq!(r.parts.len(), 1);
            assert_eq!(r.parts[0].len(), 33);
            assert_eq!(
                r.parts[0][14..16],
                [
                    [14.5, f64::from(left) + 0.5],
                    [14.5, f64::from(right) + 0.5]
                ]
            );
        }
        Ok(())
    }

    #[test]
    fn rotated_slices_follow_axis_and_use_only_search_polygon() -> Result<()> {
        let frame = Frame::new([8.5, 12.5], [20.5, 17.5], [9., 1.])?;
        let area = [[0., -3.], [24., -3.], [24., 3.], [0., 3.]].map(|p| frame.to_pixel(p));
        let im = RgbImage::from_fn(44, 32, |x, y| {
            let [_, t] = frame.to_axes([f64::from(x) + 0.5, f64::from(y) + 0.5]);
            if t.abs() > 3. {
                return Rgb(BLUE);
            }
            let gray = (255. * t.abs().min(1.)).round() as u8;
            Rgb([gray, gray, 255])
        });
        let r = trace(&im, &frame, &area, &params())?;
        assert_eq!(r.background, [255.; 3]);
        assert_eq!(r.parts.len(), 1);
        assert!(r.parts[0].len() >= 23);
        for points in r.parts[0].windows(2) {
            let p = frame.to_axes(points[0]);
            let q = frame.to_axes(points[1]);
            assert!((q[0] - p[0] - 1.).abs() < 1e-9);
            assert!(p[1].abs() < 0.25);
        }
        Ok(())
    }

    #[test]
    fn thick_stroke_and_reversed_x_use_the_original_pixel_grid() -> Result<()> {
        let image = RgbImage::from_fn(32, 24, |_, y| {
            Rgb(if (8..17).contains(&y) { BLUE } else { [255; 3] })
        });
        let frame = Frame::new([23.1, 20.5], [1., 20.5], [5., 1.])?;
        let found = trace(&image, &frame, &AREA, &params())?;
        let expected: Vec<_> = (0..32).rev().map(|x| [f64::from(x) + 0.5, 12.5]).collect();
        assert_eq!(found.parts, [expected]);
        assert_eq!(found.width, 9.);
        Ok(())
    }

    #[test]
    fn rejects_empty_search_area_and_invalid_thresholds() -> Result<()> {
        let image = RgbImage::new(32, 24);
        for area in [[[1., 2.]; 4], AREA.map(|[x, y]| [x - 32., y])] {
            assert!(matches!(
                trace(&image, &frame()?, &area, &params()),
                Err(Error::InvalidArea)
            ));
        }
        let p = TraceParams {
            strong_threshold: f32::NAN,
            ..params()
        };
        assert!(matches!(
            trace(&image, &frame()?, &AREA, &p),
            Err(Error::InvalidTraceParams)
        ));
        Ok(())
    }

    #[test]
    fn missing_columns_split_the_curve_and_blank_images_stay_empty() -> Result<()> {
        let mut im = RgbImage::from_pixel(32, 24, Rgb([255; 3]));
        let blank = trace(&im, &frame()?, &AREA, &params())?;
        assert!(blank.parts.is_empty());
        for x in (0..14).chain(18..32) {
            im.put_pixel(x, 12, Rgb(BLUE));
        }
        let r = trace(&im, &frame()?, &AREA, &params())?;
        assert_eq!(r.parts.iter().map(Vec::len).collect::<Vec<_>>(), [14, 14]);
        Ok(())
    }
}
