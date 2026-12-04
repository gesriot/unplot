use crate::Error;

/// Orthonormal axes in image pixels; the second axis points towards the Y mark.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub(crate) origin: [f64; 2],
    pub(crate) u: [f64; 2],
    pub(crate) v: [f64; 2],
}

impl Frame {
    pub fn new(origin: [f64; 2], x_max: [f64; 2], y_max: [f64; 2]) -> Result<Self, Error> {
        let dx = x_max[0] - origin[0];
        let dy = x_max[1] - origin[1];
        let length = dx.hypot(dy);
        let u = [dx / length, dy / length];
        let y = [y_max[0] - origin[0], y_max[1] - origin[1]];
        let side = -u[1] * y[0] + u[0] * y[1];
        if !length.is_finite() || !side.is_finite() || side.abs() <= 1e-12 * y[0].hypot(y[1]) {
            return Err(Error::InvalidFrame);
        }
        let v = [-u[1] * side.signum(), u[0] * side.signum()];
        Ok(Self { origin, u, v })
    }

    pub fn to_axes(&self, point: [f64; 2]) -> [f64; 2] {
        let dx = point[0] - self.origin[0];
        let dy = point[1] - self.origin[1];
        [
            dx * self.u[0] + dy * self.u[1],
            dx * self.v[0] + dy * self.v[1],
        ]
    }

    pub fn to_pixel(&self, [s, t]: [f64; 2]) -> [f64; 2] {
        [
            self.origin[0] + self.u[0] * s + self.v[0] * t,
            self.origin[1] + self.u[1] * s + self.v[1] * t,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    #[test]
    fn rotated_axes_round_trip_and_choose_y_side() -> Result<()> {
        for (y_mark, expected_t) in [([9., 2.], 5.), ([3., 6.], -5.)] {
            let frame = Frame::new([5., 5.], [8., 9.], y_mark)?;
            let [s, t] = frame.to_axes([9., 2.]);
            assert!(s.abs() < 1e-12 && (t - expected_t).abs() < 1e-12);
            let p = frame.to_pixel(frame.to_axes([2.25, 8.5]));
            assert!((p[0] - 2.25).abs() < 1e-12 && (p[1] - 8.5).abs() < 1e-12);
        }
        Ok(())
    }

    #[test]
    fn rejects_coincident_and_collinear_marks() {
        for (x, y) in [
            ([0., 0.], [0., 1.]),
            ([2., 3.], [0., 0.]),
            ([2., 3.], [-4., -6.]),
        ] {
            assert!(matches!(
                Frame::new([0., 0.], x, y),
                Err(Error::InvalidFrame)
            ));
        }
    }
}
