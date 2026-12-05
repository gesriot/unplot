use crate::ChartError;
use unplot::ValueFormat;

pub(crate) struct Tick {
    pub(crate) value: f64,
    pub(crate) label: String,
}

pub(crate) struct Ticks {
    pub(crate) range: [f64; 2],
    pub(crate) items: Vec<Tick>,
    pub(crate) multiplier: String,
    log: bool,
}

impl Ticks {
    pub(crate) fn fraction(&self, value: f64) -> f64 {
        let [lo, hi] = self.range;
        if self.log {
            log_distance(value, lo) / log_distance(hi, lo)
        } else {
            (value - lo) / (hi - lo)
        }
    }
}

fn log_distance(value: f64, origin: f64) -> f64 {
    let delta = (value - origin) / origin;
    if delta.abs() < 0.5 {
        delta.ln_1p()
    } else {
        value.ln() - origin.ln()
    }
}

fn nice_step(raw: f64) -> f64 {
    let power = 10_f64.powf(raw.log10().floor());
    let ratio = raw / power;
    let mantissa = [1., 2., 5., 10.]
        .into_iter()
        .find(|v| ratio <= v * (1. + 1e-12))
        .unwrap_or(10.);
    mantissa * power
}

fn time_step(raw: f64) -> f64 {
    const STEPS: &[f64] = &[
        1., 2., 5., 10., 15., 30., 60., 120., 300., 600., 900., 1800., 3600., 7200., 10800.,
        21600., 43200., 86400.,
    ];
    if raw < 1. {
        nice_step(raw)
    } else {
        STEPS
            .iter()
            .copied()
            .find(|&s| s >= raw)
            .unwrap_or_else(|| nice_step(raw / 86400.) * 86400.)
    }
}

fn power_text(exp: i32) -> String {
    exp.to_string()
        .chars()
        .map(|c| match c {
            '-' => '⁻',
            '0' => '⁰',
            '1' => '¹',
            '2' => '²',
            '3' => '³',
            '4' => '⁴',
            '5' => '⁵',
            '6' => '⁶',
            '7' => '⁷',
            '8' => '⁸',
            _ => '⁹',
        })
        .collect()
}

fn number(v: f64, step: f64, comma: bool) -> String {
    let precision = (-step.log10() - 1e-10).ceil().max(0.) as usize;
    let v = if v.abs() < step * 0.000001 { 0. } else { v };
    let text = format!("{v:.precision$}").replace('-', "−");
    if comma { text.replace('.', ",") } else { text }
}

fn logarithmic(
    [a, b]: [f64; 2],
    count: usize,
    expand: bool,
    comma: bool,
) -> Result<Ticks, ChartError> {
    let low = a.log10().floor() as i32;
    let high = b.log10().ceil() as i32;
    let range = if expand {
        [10_f64.powi(low).min(a), 10_f64.powi(high).max(b)]
    } else {
        [a, b]
    };
    if range[0] <= 0. || !range[1].is_finite() {
        return Err(ChartError::Settings(
            "Логарифмический диапазон вне числовых пределов",
        ));
    }
    let stride = ((high - low) as usize).div_ceil(count).max(1) as i32;
    let mut items = Vec::new();
    for exp in low..=high {
        let decade = 10_f64.powi(exp);
        for m in [1., 2., 5.] {
            let value = m * decade;
            if value < range[0] || value > range[1] {
                continue;
            }
            let label = if m == 1. && exp.rem_euclid(stride) == 0 {
                format!("10{}", power_text(exp))
            } else {
                String::new()
            };
            items.push(Tick { value, label });
        }
    }
    // A manual interval can lie entirely between two powers of ten.
    if !items.iter().any(|tick| !tick.label.is_empty()) {
        for value in range {
            items.retain(|tick| tick.value != value);
            let label = ValueFormat::Number.text(value, 0.)?.replace('-', "−");
            items.push(Tick {
                value,
                label: if comma {
                    label.replace('.', ",")
                } else {
                    label
                },
            });
        }
        items.sort_by(|a, b| a.value.total_cmp(&b.value));
    }
    Ok(Ticks {
        range,
        items,
        multiplier: String::new(),
        log: true,
    })
}

pub(crate) struct AxisSpec {
    pub(crate) range: [f64; 2],
    pub(crate) format: ValueFormat,
    pub(crate) expand: bool,
    pub(crate) log: bool,
    pub(crate) multiplier: bool,
}

impl AxisSpec {
    pub(crate) fn new(
        data: [f64; 2],
        manual: Option<[f64; 2]>,
        format: ValueFormat,
        log: bool,
        y: bool,
        multiplier: bool,
    ) -> Result<Self, ChartError> {
        let mut range = manual.unwrap_or(data);
        if log && (format != ValueFormat::Number || data[0] <= 0. || range[0] <= 0.) {
            return Err(ChartError::Settings(
                "Для логарифмической шкалы нужны положительные числовые данные и границы",
            ));
        }
        if manual.is_none() && range[0] == range[1] {
            let v = range[0];
            if log {
                range = [v / 2., v * 2.];
            } else {
                let margin = if format == ValueFormat::Number && v != 0. {
                    v.abs() * 0.05
                } else {
                    1.
                };
                range = [v - margin, v + margin];
            }
        }
        if range[0] >= range[1] || !(range[1] - range[0]).is_finite() {
            return Err(ChartError::Settings(
                "Нужны две конечные возрастающие границы оси",
            ));
        }
        Ok(Self {
            range,
            format,
            log,
            expand: y && manual.is_none(),
            multiplier,
        })
    }

    pub(crate) fn ticks(&self, count: usize, comma: bool) -> Result<Ticks, ChartError> {
        if self.log {
            return logarithmic(self.range, count, self.expand, comma);
        }
        let numeric = self.format == ValueFormat::Number;
        let [a, b] = self.range;
        let raw = (b - a) / count as f64;
        let step = if numeric {
            nice_step(raw)
        } else {
            time_step(raw)
        };
        if step <= 0. || !step.is_finite() {
            return Err(ChartError::Settings("Шаг делений вне числовых пределов"));
        }
        let index = |v: f64| {
            let i = v / step;
            if (i - i.round()).abs() <= (4. * f64::EPSILON * i.abs()).min(1e-8) {
                i.round()
            } else {
                i
            }
        };
        let (lo, hi) = if self.expand {
            (index(a).floor(), index(b).ceil())
        } else {
            (index(a).ceil(), index(b).floor())
        };
        let range = if self.expand {
            [(lo * step).min(a), (hi * step).max(b)]
        } else {
            [a, b]
        };
        let peak = range[0].abs().max(range[1].abs());
        let exp = if numeric && self.multiplier && !(0.01..10000.).contains(&peak) {
            (peak.log10() / 3.).floor() as i32 * 3
        } else {
            0
        };
        let factor = 10_f64.powi(exp);
        if !range.iter().all(|n| n.is_finite())
            || factor == 0.
            || !lo.is_finite()
            || !hi.is_finite()
        {
            return Err(ChartError::Settings("Диапазон вне числовых пределов"));
        }
        let mut values = Vec::new();
        for i in 0..=(hi - lo).min(count as f64 + 2.) as i32 {
            let v = (lo + f64::from(i)) * step;
            if values.last() != Some(&v) {
                values.push(v);
            }
        }
        if values.is_empty() {
            values.push(a);
        }
        let mut items = Vec::new();
        let mut last_date = String::new();
        for value in values {
            let label = if numeric {
                number(value / factor, step / factor, comma)
            } else {
                let full = self.format.text(value, step.min(1.))?;
                let (date, clock) = full.split_once(' ').unwrap_or(("", &full));
                let clock = if step >= 60. { &clock[..5] } else { clock };
                let clock = if comma {
                    clock.replace('.', ",")
                } else {
                    clock.into()
                };
                let day = (value / 86400.).floor();
                let label = if self.format == ValueFormat::Time && b - a >= 86400. && day != 0. {
                    format!("{clock}\n({day:+.0} сут.)").replace('-', "−")
                } else if step >= 86400. && !date.is_empty() {
                    crate::range::russian_date(date)
                } else if !date.is_empty() && date != last_date {
                    format!("{clock}\n{}", crate::range::russian_date(date))
                } else {
                    clock
                };
                last_date = date.into();
                label
            };
            items.push(Tick { value, label });
        }
        Ok(Ticks {
            range,
            items,
            multiplier: if exp == 0 {
                String::new()
            } else {
                format!("× 10{}", power_text(exp))
            },
            log: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    #[test]
    fn decimal_places_multiplier_and_limits() -> Result<()> {
        assert_eq!(number(-0.2, 0.2, true), "−0,2");
        assert_eq!(number(1., 0.05, false), "1.00");
        let axis = AxisSpec::new(
            [0.00081, 0.00159],
            None,
            ValueFormat::Number,
            false,
            true,
            true,
        )?;
        let ticks = axis.ticks(4, true)?;
        assert_eq!(ticks.multiplier, "× 10⁻³");
        assert_eq!(
            ticks
                .items
                .iter()
                .map(|t| t.label.as_str())
                .collect::<Vec<_>>(),
            ["0,8", "1,0", "1,2", "1,4", "1,6"]
        );
        assert!(ticks.range[0] <= 0.00081 && ticks.range[1] >= 0.00159);
        let x = AxisSpec::new([-1.3, 4.1], None, ValueFormat::Number, false, false, false)?
            .ticks(6, false)?;
        assert_eq!(x.range, [-1.3, 4.1]);
        let big = AxisSpec::new([2e7, 6e7], None, ValueFormat::Number, false, true, true)?
            .ticks(4, true)?;
        assert_eq!(big.multiplier, "× 10⁶");
        Ok(())
    }

    #[test]
    fn clock_calendar_and_midnight() -> Result<()> {
        let axis = |range, format| AxisSpec::new(range, None, format, false, false, false);
        let times = axis([86340., 86520.], ValueFormat::Time)?.ticks(3, true)?;
        assert_eq!(
            times
                .items
                .iter()
                .map(|t| t.label.as_str())
                .collect::<Vec<_>>(),
            ["23:59", "00:00", "00:01", "00:02"]
        );
        let long = axis([0., 2. * 86400.], ValueFormat::Time)?.ticks(2, true)?;
        assert_eq!(long.items[1].label, "00:00\n(+1 сут.)");
        let t = ValueFormat::parse("2024-02-29 23:59:30")?.1;
        let dates = axis([t, t + 60.], ValueFormat::DateTime)?.ticks(4, true)?;
        assert_eq!(dates.items[0].label, "23:59:30\n29.02.2024");
        assert_eq!(dates.items[2].label, "00:00:00\n01.03.2024");
        assert_eq!(dates.items[3].label, "00:00:15");
        let days = axis([t, t + 4. * 86400.], ValueFormat::DateTime)?.ticks(4, true)?;
        assert_eq!(days.items[0].label, "01.03.2024");
        Ok(())
    }

    #[test]
    fn decades_and_minor_ticks() -> Result<()> {
        let t = logarithmic([0.1, 100.], 6, false, true)?;
        assert_eq!(
            t.items
                .iter()
                .filter(|t| !t.label.is_empty())
                .map(|t| t.value)
                .collect::<Vec<_>>(),
            [0.1, 1., 10., 100.]
        );
        assert!(t.items.iter().any(|t| t.value == 2. && t.label.is_empty()));
        assert!(t.items.iter().any(|t| t.value == 5. && t.label.is_empty()));
        assert!((t.fraction(1.) - 1. / 3.).abs() < 1e-12);
        assert!(AxisSpec::new([0., 1.], None, ValueFormat::Number, true, true, false).is_err());
        Ok(())
    }
}
