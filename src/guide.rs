//! A pixel-space tube around an ordered set of clicks.
use crate::{Error, Frame};
use rstar::{PointDistance, RTree, primitives::Line};
use serde::{Deserialize, Serialize};

type Point = [f64; 2];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Guide {
    pub points: Vec<Point>,
    /// Euclidean half-width in image pixels.
    pub width: f64,
}

fn mix(a: Point, b: Point, t: f64) -> Point {
    std::array::from_fn(|i| a[i] + t * (b[i] - a[i]))
}

fn flatten([a, b, c, d]: [Point; 4], out: &mut Vec<Point>) {
    let chord = Line::new(a, d);
    if chord.distance_2(&b).max(chord.distance_2(&c)) <= 0.2_f64.powi(2) {
        out.push(d);
        return;
    }
    let (ab, bc, cd) = (mix(a, b, 0.5), mix(b, c, 0.5), mix(c, d, 0.5));
    let (p, q) = (mix(ab, bc, 0.5), mix(bc, cd, 0.5));
    let mid = mix(p, q, 0.5);
    flatten([a, ab, p, mid], out);
    flatten([mid, q, cd, d], out);
}

impl Guide {
    pub(crate) fn validate(&self) -> Result<(), Error> {
        if !(5..=15).contains(&self.points.len()) || !self.width.is_finite() || self.width <= 0. {
            return Err(Error::Values(
                "Для направляющей нужны 5–15 точек и положительная полуширина",
            ));
        }
        if self
            .points
            .iter()
            .flatten()
            .any(|v| !(0.0..=f64::from(u32::MAX)).contains(&v.abs()))
            || self.points.windows(2).any(|w| w[0] == w[1])
        {
            return Err(Error::Values(
                "Проверьте координаты направляющей: соседние точки должны различаться",
            ));
        }
        Ok(())
    }

    /// Centripetal Catmull–Rom, flattened to chords within 0.2 px of each cubic.
    pub fn polyline(&self) -> Result<Vec<Point>, Error> {
        self.validate()?;
        let points = &self.points;
        let mut path = vec![points[0]];
        for (i, pair) in points.windows(2).enumerate() {
            let (a, b) = (pair[0], pair[1]);
            let before = if i > 0 { points[i - 1] } else { mix(a, b, -1.) };
            let after = points.get(i + 2).copied().unwrap_or_else(|| mix(b, a, -1.));
            // Parameter increments are square roots of Euclidean chord lengths.
            let dt = |a: Point, b: Point| (a[0] - b[0]).hypot(a[1] - b[1]).sqrt();
            let (l, m, r) = (dt(before, a), dt(a, b), dt(b, after));
            let control = |p: Point, q: Point, neighbour: Point, h: f64| {
                // Reflection can round back onto the endpoint for adjacent floats.
                if h == 0. {
                    return mix(p, q, 1. / 3.);
                }
                std::array::from_fn(|k| {
                    p[k] + ((p[k] - neighbour[k]) * (m / h) * m + (q[k] - p[k]) * h)
                        / (3. * (h + m))
                })
            };
            flatten(
                [a, control(a, b, before, l), control(b, a, after, r), b],
                &mut path,
            );
        }
        Ok(path)
    }
    /// Chords in the sampling frame, continued horizontally to the given X limits.
    pub fn centerline(&self, frame: &Frame, [first, last]: [f64; 2]) -> Result<Vec<Point>, Error> {
        let mut knots: Vec<_> = self
            .polyline()?
            .into_iter()
            .map(|p| frame.to_axes(p))
            .collect();
        if knots[0][0] > knots[knots.len() - 1][0] {
            knots.reverse();
        }
        let a = knots[0];
        let b = knots[knots.len() - 1];
        knots.insert(0, [a[0].min(first), a[1]]);
        knots.push([b[0].max(last), b[1]]);
        Ok(knots)
    }
}

pub(crate) struct Band {
    first: i64,
    slices: Vec<Vec<[f64; 2]>>,
    center: RTree<Line<Point>>,
    width: f64,
}

impl Band {
    pub(crate) fn new(guide: &Guide, frame: &Frame, first: i64, last: i64) -> Result<Self, Error> {
        let knots = guide.centerline(frame, [first as f64, last as f64])?;
        let mut slices = vec![Vec::new(); (last - first + 1).max(0) as usize];
        let mut lines = Vec::new();
        let w = guide.width;
        for pair in knots.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len = dx.hypot(dy);
            if len == 0. {
                continue;
            }
            lines.push(Line::new(a, b));
            let (nx, ny) = (-dy / len * w, dx / len * w);
            let rect = [
                [a[0] + nx, a[1] + ny],
                [b[0] + nx, b[1] + ny],
                [b[0] - nx, b[1] - ny],
                [a[0] - nx, a[1] - ny],
            ];
            let left = (a[0].min(b[0]) - w).ceil() as i64;
            let right = (a[0].max(b[0]) + w).floor() as i64;
            for x in first.max(left)..=last.min(right) {
                let s = x as f64;
                let (mut lo, mut hi) = crate::region::span(&rect, 0, s);
                for [cx, cy] in [a, b] {
                    let d = (s - cx).abs();
                    if d <= w {
                        let half = w * (1. - (d / w).powi(2)).sqrt();
                        lo = lo.min(cy - half);
                        hi = hi.max(cy + half);
                    }
                }
                if lo <= hi {
                    slices[(x - first) as usize].push([lo, hi]);
                }
            }
        }
        for spans in &mut slices {
            spans.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
            spans.dedup_by(|next, prev| {
                if next[0] > prev[1] {
                    return false;
                }
                prev[1] = prev[1].max(next[1]);
                true
            });
        }
        Ok(Self {
            first,
            slices,
            center: RTree::bulk_load(lines),
            width: w,
        })
    }

    fn slices(&self, s: i64) -> &[[f64; 2]] {
        self.slices
            .get((s - self.first) as usize)
            .map_or(&[], Vec::as_slice)
    }

    pub(crate) fn bounds(&self, s: i64) -> (f64, f64) {
        let spans = self.slices(s);
        spans
            .first()
            .zip(spans.last())
            .map_or((f64::INFINITY, f64::NEG_INFINITY), |(a, b)| (a[0], b[1]))
    }

    pub(crate) fn contains(&self, s: i64, t: i64) -> bool {
        self.slices(s)
            .iter()
            .any(|p| p[0] <= t as f64 && t as f64 <= p[1])
    }

    pub(crate) fn distance(&self, p: Point) -> f64 {
        self.center
            .nearest_neighbor(&p)
            .map_or(f64::INFINITY, |line| line.distance_2(&p).sqrt())
    }

    pub(crate) fn penalty(&self, p: Point) -> f64 {
        0.35 * (self.distance(p) / self.width).min(1.)
    }

    pub(crate) fn permits_join(&self, a: Point, b: Point) -> bool {
        let n = (a[0] - b[0]).hypot(a[1] - b[1]).ceil() as usize;
        (0..=n).all(|i| self.distance(mix(a, b, i as f64 / n.max(1) as f64)) <= self.width)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RgbImage, Settings};
    use anyhow::Result;
    use image::Rgb;

    #[test]
    fn uneven_knots_interpolate_in_order_without_a_loop() -> Result<()> {
        let mut g = Guide {
            points: vec![[0., 0.], [30., 0.], [30.2, 0.1], [31., 35.], [90., 40.]],
            width: 5.,
        };
        let line = g.polyline()?;
        let mut tail = &line[..];
        for p in &g.points {
            let i = tail
                .iter()
                .position(|q| q == p)
                .expect("each click is a spline knot");
            tail = &tail[i + 1..];
        }
        let side = |a: Point, b: Point, c: Point| {
            (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
        };
        for (i, a) in line.windows(2).enumerate() {
            for b in line.windows(2).skip(i + 2) {
                assert!(
                    side(a[0], a[1], b[0]) * side(a[0], a[1], b[1]) >= 0.
                        || side(b[0], b[1], a[0]) * side(b[0], b[1], a[1]) >= 0.
                );
            }
        }
        g.points[2] = g.points[1];
        assert!(g.polyline().is_err());
        Ok(())
    }

    #[test]
    fn column_intervals_match_euclidean_distance_at_a_fold() -> Result<()> {
        let f = Frame::new([0., 0.], [1., 0.], [0., 1.])?;
        let g = Guide {
            points: vec![[6., 8.], [32., 9.], [23., 25.], [26., 34.], [48., 36.]],
            width: 3.2,
        };
        let b = Band::new(&g, &f, 0, 55)?;
        assert!(b.slices(26).len() > 1);
        for x in 0..56 {
            for y in 0..46 {
                let d = b.distance([x as f64, y as f64]);
                if (d - g.width).abs() > 1e-8 {
                    assert_eq!(b.contains(x, y), d < g.width);
                }
            }
        }
        assert!(b.contains(0, 8) && b.contains(55, 36));
        Ok(())
    }

    #[test]
    fn same_color_obstacles_are_excluded_and_a_true_gap_stays_open() -> Result<()> {
        let im = RgbImage::from_fn(128, 80, |x, y| {
            let curve = (5..123).contains(&x) && !(53..80).contains(&x) && y == 26;
            let other = (5..124).contains(&x) && (53..56).contains(&y);
            let label = (53..80).contains(&x) && (y == 41 || (x % 7 == 0 && (34..41).contains(&y)));
            Rgb(if curve || other || label {
                [19, 48, 182]
            } else {
                [255; 3]
            })
        });
        let area = [[0., 0.], [128., 0.], [128., 80.], [0., 80.]];
        let f = Frame::new(area[0], area[1], area[3])?;
        let g = Guide {
            points: vec![[8., 28.], [35., 24.], [70., 27.], [86., 25.], [117., 26.]],
            width: 5.,
        };
        let t = Settings::default().trace_with_guide(&im, &f, &area, Some(&g))?;
        assert_eq!(t.parts.len(), 2);
        assert!(t.parts.iter().flatten().all(|p| (p[1] - 26.5).abs() < 1.));
        assert!(t.parts[0].first().unwrap()[0] < 7. && t.parts[1].last().unwrap()[0] > 120.);
        Ok(())
    }

    #[test]
    fn vertical_step_inside_rotated_tube_keeps_both_levels() -> Result<()> {
        let f = Frame::new([22., 20.], [115., 46.], [2., 100.])?;
        let points = [
            [2., 18.],
            [34., 18.],
            [46., 18.],
            [46., 30.],
            [46., 43.],
            [62., 43.],
            [95., 43.],
        ];
        let g = Guide {
            points: points.map(|p| f.to_pixel(p)).to_vec(),
            width: 8.,
        };
        let im = RgbImage::from_fn(140, 106, |x, y| {
            let p = f.to_axes([f64::from(x) + 0.5, f64::from(y) + 0.5]);
            let d = points
                .windows(2)
                .map(|e| Line::new(e[0], e[1]).distance_2(&p))
                .fold(f64::INFINITY, f64::min);
            Rgb(if d <= 2. { [25, 55, 180] } else { [255; 3] })
        });
        let area = [[0., 0.], [99., 0.], [99., 58.], [0., 58.]].map(|p| f.to_pixel(p));
        let t = Settings::default().trace_with_guide(&im, &f, &area, Some(&g))?;
        assert_eq!(t.parts.len(), 1);
        let p = &t.parts[0];
        assert!(f.to_axes(p[0])[0] < 5. && f.to_axes(*p.last().unwrap())[0] > 92.);
        for y in [18., 26., 35., 43.] {
            let at = f.to_pixel([46., y]);
            assert!(
                p.windows(2)
                    .any(|e| Line::new(e[0], e[1]).distance_2(&at) < 4.)
            );
        }
        Ok(())
    }
}
