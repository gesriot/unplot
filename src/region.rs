use crate::{Error, Frame, RgbImage, color::Histogram};
use std::ops::Range;

pub(crate) type Quad = [[f64; 2]; 4];

fn convex(area: &Quad) -> bool {
    let mut turns = [0.; 4];
    for (i, turn) in turns.iter_mut().enumerate() {
        let [a, b, c] = [area[i], area[(i + 1) % 4], area[(i + 2) % 4]];
        *turn = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
    }
    turns.iter().all(|v| v.is_finite())
        && (turns.iter().all(|v| *v > 0.) || turns.iter().all(|v| *v < 0.))
}

pub(crate) fn extent(area: &Quad, axis: usize) -> (f64, f64) {
    area.iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
            (lo.min(p[axis]), hi.max(p[axis]))
        })
}

// Intersect the convex search area with a row or column, including its boundary.
pub(crate) fn span(area: &Quad, axis: usize, at: f64) -> (f64, f64) {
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

pub(crate) struct Region<'a> {
    pub(crate) image: &'a RgbImage,
    pub(crate) xs: Range<u32>,
    pub(crate) ys: Range<u32>,
    pub(crate) rows: Vec<Range<u32>>,
    pub(crate) background: [f64; 3],
}

impl<'a> Region<'a> {
    pub(crate) fn new(image: &'a RgbImage, area: &Quad) -> Result<Self, Error> {
        if !convex(area) {
            return Err(Error::InvalidArea);
        }
        let xs = pixel_range(extent(area, 0), image.width());
        let ys = pixel_range(extent(area, 1), image.height());
        let mut histogram = Histogram::new();
        let mut rows = Vec::with_capacity(ys.len());
        for y in ys.clone() {
            let row = pixel_range(span(area, 1, f64::from(y) + 0.5), image.width());
            for x in row.clone() {
                histogram.add(image.get_pixel(x, y).0);
            }
            rows.push(row);
        }
        let background = histogram.background().ok_or(Error::InvalidArea)?;
        Ok(Self {
            image,
            xs,
            ys,
            rows,
            background,
        })
    }

    pub(crate) fn bounds(&self, frame: &Frame) -> [[f64; 2]; 2] {
        let mut bounds = [[f64::INFINITY, f64::NEG_INFINITY]; 2];
        for (y, row) in self
            .ys
            .clone()
            .zip(&self.rows)
            .filter(|(_, r)| !r.is_empty())
        {
            for x in [row.start, row.end - 1] {
                let point = frame.to_axes([f64::from(x) + 0.5, f64::from(y) + 0.5]);
                for (range, value) in bounds.iter_mut().zip(point) {
                    range[0] = range[0].min(value);
                    range[1] = range[1].max(value);
                }
            }
        }
        bounds
    }

    pub(crate) fn nearest(&self, frame: &Frame, s: f64, t: f64) -> Option<(u32, u32, [u8; 3])> {
        let [x, y] = frame.to_pixel([s, t]);
        let (x, y) = (x.floor() as i64, y.floor() as i64);
        let row = self.rows.get((y - i64::from(self.ys.start)) as usize)?;
        if x < 0 || !row.contains(&(x as u32)) {
            return None;
        }
        Some((
            x as u32,
            y as u32,
            self.image.get_pixel(x as u32, y as u32).0,
        ))
    }
}
