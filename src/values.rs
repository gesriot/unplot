use crate::{Error, Frame};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum Scale {
    #[default]
    Linear,
    Log,
}

impl Scale {
    /// Validate a single entered mark before the other end of the axis is known.
    pub fn validate_value(self, format: ValueFormat, value: f64) -> Result<(), Error> {
        if self == Self::Log && (format != ValueFormat::Number || value <= 0.) {
            return Err(Error::Values(
                "Для логарифмической шкалы нужны положительные числа",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum ValueFormat {
    Number,
    Time,
    DateTime,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AxisInput {
    pub values: [String; 2],
    #[serde(default)]
    pub scale: Scale,
}

fn field(s: &str, width: usize, range: std::ops::RangeInclusive<i64>) -> Option<i64> {
    let n = s.parse().ok()?;
    (s.len() == width && s.bytes().all(|c| c.is_ascii_digit()) && range.contains(&n)).then_some(n)
}

fn clock(s: &str) -> Option<f64> {
    let (hh, rest) = s.split_once(':')?;
    let (mm, sec) = rest.split_once(':').unwrap_or((rest, "00"));
    let h = field(hh, 2, 0..=23)?;
    let m = field(mm, 2, 0..=59)?;
    let (integer, fraction) = sec.split_once(['.', ',']).unwrap_or((sec, "0"));
    let sec = field(integer, 2, 0..=59)?;
    if fraction.is_empty() || !fraction.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((h * 3600 + m * 60 + sec) as f64 + format!("0.{fraction}").parse::<f64>().ok()?)
}

fn year_start(year: i64) -> i64 {
    let y = year - 1;
    365 * y + y / 4 - y / 100 + y / 400
}

fn month_days(y: i64, m: i64) -> i64 {
    match m {
        2 => 28 + i64::from(year_start(y + 1) - year_start(y) == 366),
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn day_number(date: &str) -> Option<i64> {
    let (year, rest) = date.split_once('-')?;
    let (month, day) = rest.split_once('-')?;
    let y = field(year, 4, 1..=9999)?;
    let m = field(month, 2, 1..=12)?;
    let d = field(day, 2, 1..=month_days(y, m))?;
    let before: i64 = (1..m).map(|i| month_days(y, i)).sum();
    Some(year_start(y) - year_start(1970) + before + d - 1)
}

fn date_text(days: i64) -> Result<String, Error> {
    if !(-year_start(1970)..year_start(10000) - year_start(1970)).contains(&days) {
        return Err(Error::Values("Дата за пределами годов 0001–9999"));
    }
    let day = days + year_start(1970);
    // The average Gregorian year places this estimate within one year of the date.
    let guess = day * 400 / 146097 + 1;
    let year = (guess - 1..=guess + 1)
        .find(|&y| day < year_start(y + 1))
        .expect("neighboring years bracket the civil day");
    let mut d = day - year_start(year) + 1;
    let mut m = 1;
    while d > month_days(year, m) {
        d -= month_days(year, m);
        m += 1;
    }
    Ok(format!("{year:04}-{m:02}-{d:02}"))
}

impl ValueFormat {
    /// Numeric values, seconds since midnight, or civil seconds since 1970-01-01.
    pub fn parse(input: &str) -> Result<(Self, f64), Error> {
        let s = input.trim();
        if s.is_empty() {
            return Err(Error::Values("Введите значение оси"));
        }
        let value = if let Some((date, time)) = s.split_once(' ') {
            day_number(date)
                .zip(clock(time))
                .map(|(d, t)| (Self::DateTime, d as f64 * 86400. + t))
        } else if s.contains(':') {
            clock(s).map(|v| (Self::Time, v))
        } else {
            s.replace(',', ".")
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .map(|v| (Self::Number, v))
        };
        value.ok_or_else(|| Error::AxisValue(input.to_owned()))
    }

    /// Round to an absolute resolution in value units. Zero preserves available precision.
    pub fn text(self, value: f64, resolution: f64) -> Result<String, Error> {
        if !value.is_finite() || !resolution.is_finite() || resolution < 0. {
            return Err(Error::Values("Значение вне числового диапазона"));
        }
        if self == Self::Number {
            if value.abs() <= resolution * 0.5 {
                return Ok("0".into());
            }
            let precision = (value.abs().log10().floor() - resolution.log10())
                .ceil()
                .clamp(0., 16.) as usize;
            let rounded = format!("{value:.precision$e}")
                .parse::<f64>()
                .expect("formatted float parses as a float");
            let n = if rounded.is_finite() { rounded } else { value };
            return Ok(if (1e-5..1e15).contains(&n.abs()) {
                n.to_string()
            } else {
                format!("{n:e}")
            });
        }
        let value = if self == Self::Time {
            value.rem_euclid(86400.)
        } else {
            value
        };
        let precision = (-resolution.log10()).ceil().clamp(0., 15.) as usize;
        let fraction = format!("{:.*}", precision, value - value.floor());
        let whole = (value.floor() as i64).saturating_add(i64::from(fraction.starts_with('1')));
        let t = whole.rem_euclid(86400);
        let prefix = if self == Self::DateTime {
            format!("{} ", date_text(whole.div_euclid(86400))?)
        } else {
            String::new()
        };
        let tail = fraction[1..].trim_end_matches('0').trim_end_matches('.');
        Ok(format!(
            "{prefix}{:02}:{:02}:{:02}{tail}",
            t / 3600,
            t / 60 % 60,
            t % 60
        ))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Axis {
    pub format: ValueFormat,
    scale: Scale,
    start: f64,
    end: f64,
    span: f64,
    delta: f64,
}

// Subtraction of two logarithms loses precision on closely spaced marks.
fn log_ratio(a: f64, b: f64) -> f64 {
    let r = (a - b) / b;
    if r.abs() < 0.5 {
        r.ln_1p()
    } else {
        a.ln() - b.ln()
    }
}

impl Axis {
    /// Build one calibrated axis from its two labels and length in image pixels.
    pub fn new(input: &AxisInput, span: f64) -> Result<Self, Error> {
        let (format, start) = ValueFormat::parse(&input.values[0])?;
        let (last, mut end) = ValueFormat::parse(&input.values[1])?;
        if format != last {
            return Err(Error::Values("У начала и конца оси разные форматы"));
        }
        if format == ValueFormat::Time && end < start {
            end += 86400.;
        }
        input.scale.validate_value(format, start)?;
        input.scale.validate_value(last, end)?;
        let delta = match input.scale {
            Scale::Linear => end - start,
            Scale::Log => log_ratio(end, start),
        };
        if !span.is_finite() || span <= 0. || !delta.is_finite() || delta == 0. {
            return Err(Error::Values("У оси нулевой или недопустимый диапазон"));
        }
        Ok(Self {
            format,
            scale: input.scale,
            start,
            end,
            span,
            delta,
        })
    }

    pub fn value(&self, position: f64) -> f64 {
        if position == 0. {
            return self.start;
        }
        if position == self.span {
            return self.end;
        }
        let f = position / self.span;
        match self.scale {
            Scale::Linear => f.mul_add(self.delta, self.start),
            Scale::Log if self.delta.abs() < 0.5 => {
                (f * self.delta).exp_m1().mul_add(self.start, self.start)
            }
            Scale::Log => f.mul_add(self.delta, self.start.ln()).exp(),
        }
    }

    pub fn position(&self, value: f64) -> Result<f64, Error> {
        // A clock reading carries no day. Use the occurrence nearest the marked interval.
        let value = if self.format == ValueFormat::Time && (0.0..86400.).contains(&value) {
            let days = ((self.start.midpoint(self.end) - value) / 86400.).round();
            value + days * 86400.
        } else {
            value
        };
        let d = match self.scale {
            Scale::Linear => value - self.start,
            Scale::Log => log_ratio(value, self.start),
        };
        let p = d / self.delta * self.span;
        p.is_finite()
            .then_some(p)
            .ok_or(Error::Values("Значение вне области шкалы"))
    }

    pub(crate) fn resolution(&self, value: f64) -> f64 {
        let step = self.delta.abs() / self.span * 0.01;
        if self.scale == Scale::Log {
            value * -(-step).exp_m1()
        } else {
            step
        }
    }

    pub fn text(&self, value: f64) -> Result<String, Error> {
        if self.scale == Scale::Log && value <= 0. {
            return Err(Error::Values("Значение вне области логарифмической шкалы"));
        }
        self.format.text(value, self.resolution(value))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Calibration {
    pub frame: Frame,
    pub x: Axis,
    pub y: Axis,
}
impl Calibration {
    /// Marks in O, X, Y order. Only the perpendicular projection of the Y mark sets its scale.
    pub fn new(
        [o, x, y]: [[f64; 2]; 3],
        horizontal: &AxisInput,
        vertical: &AxisInput,
    ) -> Result<Self, Error> {
        let frame = Frame::new(o, x, y)?;
        Ok(Self {
            frame,
            x: Axis::new(horizontal, frame.to_axes(x)[0])?,
            y: Axis::new(vertical, frame.to_axes(y)[1])?,
        })
    }
    pub fn values(&self, pixel: [f64; 2]) -> [f64; 2] {
        let [s, t] = self.frame.to_axes(pixel);
        [self.x.value(s), self.y.value(t)]
    }
    pub fn pixel(&self, [x, y]: [f64; 2]) -> Result<[f64; 2], Error> {
        Ok(self
            .frame
            .to_pixel([self.x.position(x)?, self.y.position(y)?]))
    }
    pub fn search_area(&self, inset: f64) -> Result<[[f64; 2]; 4], Error> {
        let (x, y) = (self.x.span, self.y.span);
        if !(0.0..x.min(y)).contains(&inset) {
            return Err(Error::InvalidArea);
        }
        Ok([[inset, inset], [x, inset], [x, y], [inset, y]].map(|p| self.frame.to_pixel(p)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    fn axis(a: &str, b: &str, scale: Scale) -> AxisInput {
        AxisInput {
            values: [a.to_owned(), b.to_owned()],
            scale,
        }
    }

    #[test]
    fn user_labels_and_invalid_inputs() -> Result<()> {
        for (s, f, v) in [
            ("1e-3", ValueFormat::Number, 0.001),
            ("-0,5", ValueFormat::Number, -0.5),
            ("11:49", ValueFormat::Time, 42540.),
            ("11:49:05.2", ValueFormat::Time, 42545.2),
            ("1969-12-31 23:59:59.75", ValueFormat::DateTime, -0.25),
            ("2000-02-29 00:00:00", ValueFormat::DateTime, 951782400.),
        ] {
            assert_eq!(ValueFormat::parse(s)?, (f, v));
        }
        for s in [
            "",
            ":",
            "1,2.3",
            "NaN",
            "inf",
            "24:00",
            "11:60",
            "11:49:60",
            "12:00:00.",
            "11:49:05Z",
            "1900-02-29 00:00",
            "2026-11-31 00:00",
            "0000-01-01 00:00",
            "1:2:3:4",
        ] {
            assert!(ValueFormat::parse(s).is_err(), "{s}");
        }
        for s in [
            "0001-01-01 00:00:00",
            "1582-10-10 12:34:56",
            "1900-03-01 00:00:00",
            "2000-02-29 23:59:59.5",
            "9999-12-31 23:59:59",
        ] {
            let (f, v) = ValueFormat::parse(s)?;
            assert_eq!(f.text(v, 0.)?, s);
        }
        Ok(())
    }
    #[test]
    fn rotated_marks_project_y_and_export_to_subpixel_accuracy() -> Result<()> {
        let c = Calibration::new(
            [[5., 5.], [65., 85.], [-28., 49.]],
            &axis("1000", "1", Scale::Log),
            &axis("-0,5", "4.5", Scale::Linear),
        )?;
        assert_eq!(c.values([5., 5.]), [1000., -0.5]);
        assert_eq!(c.values([-28., 49.])[1], 4.5);
        assert!((c.x.value(100. / 3.) - 100.).abs() < 1e-10);
        for s in [-20., 0., 3.7, 65., 100., 130.] {
            let original = c.frame.to_pixel([s, 7.25]);
            let values = c.values(original);
            let pixel = c.pixel(values)?;
            assert!((pixel[0] - original[0]).hypot(pixel[1] - original[1]) < 1e-10);
            for (axis, v) in [(&c.x, values[0]), (&c.y, values[1])] {
                let (_, w) = ValueFormat::parse(&axis.text(v)?)?;
                assert!((axis.position(v)? - axis.position(w)?).abs() <= 0.01);
            }
        }
        assert!(c.pixel([0., 0.]).is_err());
        let corners = c.search_area(2.)?.map(|p| c.frame.to_axes(p));
        assert!((corners[0][0] - 2.).abs() < 1e-12 && (corners[2][1] - 52.8).abs() < 1e-10);
        for input in [
            axis("0", "1", Scale::Log),
            axis("-1", "2", Scale::Log),
            axis("11:49", "11:50", Scale::Log),
            axis("11:49", "1", Scale::Linear),
            axis("2", "2", Scale::Linear),
        ] {
            assert!(Axis::new(&input, 10.).is_err());
        }
        Ok(())
    }
    #[test]
    fn midnight_and_calendar_rollover() -> Result<()> {
        let t = Axis::new(&axis("23:59", "00:01", Scale::Linear), 120.)?;
        assert_eq!(t.text(t.value(60.))?, "00:00:00");
        assert_eq!(t.value(120.) - t.value(0.), 120.);
        assert_eq!(t.position(ValueFormat::parse("00:01")?.1)?, 120.);
        assert!((t.position(ValueFormat::parse("00:01:05")?.1)? - 125.).abs() < 1e-10);
        let early = Axis::new(&axis("00:01", "00:02", Scale::Linear), 60.)?;
        assert!((early.position(ValueFormat::parse("23:59:59")?.1)? + 61.).abs() < 1e-10);
        let d = Axis::new(
            &axis(
                "2024-02-28 23:59:59.5",
                "2024-03-01 00:00:00.5",
                Scale::Linear,
            ),
            86401.,
        )?;
        assert_eq!(d.text(d.value(0.75))?, "2024-02-29 00:00:00.25");
        assert_eq!(
            ValueFormat::DateTime.text(-0.0001, 0.01)?,
            "1970-01-01 00:00:00"
        );
        Ok(())
    }
}
