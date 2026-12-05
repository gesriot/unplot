use thiserror::Error;
use unplot::ValueFormat;

const DAY: f64 = 86_400.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Points,
    Envelope,
    Levels,
}

impl Kind {
    fn header(self) -> &'static [&'static str] {
        match self {
            Self::Points => &["Значение X", "Значение Y"],
            Self::Envelope => &["Значение X", "Минимум Y", "Максимум Y"],
            Self::Levels => &["Начало", "Конец", "Длительность", "Значение"],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Row {
    Point { x: f64, y: f64 },
    Envelope { x: f64, min: f64, max: f64 },
    Level { start: f64, end: f64, value: f64 },
}

#[derive(Debug)]
pub struct Table {
    pub kind: Kind,
    pub separator: char,
    /// Integer-only clipboard tables carry no decimal mark.
    pub decimal: Option<char>,
    pub x_format: ValueFormat,
    pub y_format: ValueFormat,
    pub parts: Vec<Vec<Row>>,
    pub(crate) clock_resolution: [f64; 2],
}

#[derive(Debug, Error)]
pub enum TableError {
    #[error("Строка {line}, столбец {column}: {reason}")]
    Structure {
        line: usize,
        column: usize,
        reason: &'static str,
    },
    #[error("Строка {line}, столбец {column}: {source}")]
    Value {
        line: usize,
        column: usize,
        #[source]
        source: unplot::Error,
    },
}

fn error(line: usize, column: usize, reason: &'static str) -> TableError {
    TableError::Structure {
        line,
        column,
        reason,
    }
}

fn header(line: &str) -> Result<(Kind, char), TableError> {
    let separator = line
        .chars()
        .find(|c| matches!(c, ',' | ';' | '\t'))
        .unwrap_or(',');
    let fields: Vec<_> = line.split(separator).collect();
    let mut matched = 0;
    for kind in [Kind::Points, Kind::Envelope, Kind::Levels] {
        if fields == kind.header() {
            return Ok((kind, separator));
        }
        matched = matched.max(
            fields
                .iter()
                .zip(kind.header())
                .take_while(|(a, b)| a == b)
                .count(),
        );
    }
    Err(error(1, matched + 1, "Неизвестный заголовок таблицы"))
}

// Size of the last printed place. The exporter omits trailing fractional zeros.
fn written_step(text: &str) -> f64 {
    let (mantissa, exponent) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
    let power = exponent.parse::<i32>().unwrap_or(0);
    let decimals = mantissa
        .split_once(['.', ','])
        .map_or(0, |(_, tail)| tail.len() as i32);
    let zeros = if decimals == 0 && !text.contains(':') {
        mantissa
            .trim_start_matches(['+', '-'])
            .trim_start_matches('0')
            .chars()
            .rev()
            .take_while(|&c| c == '0')
            .count() as i32
    } else {
        0
    };
    10_f64.powi(power.saturating_add(zeros).saturating_sub(decimals))
}

// Numeric ends on a linear scale share the duration's resolution. On a log scale
// it grows with the coordinate; duration uses the finer end. Each printed digit
// bounds the rounding step, even if the other fields end in omitted zeros.
fn duration_matches(fields: &[&str], numeric: bool, a: f64, b: f64, length: f64) -> bool {
    let mut steps = [0, 1, 2].map(|i| written_step(fields[i].trim()));
    // Unplot measures shelves at least one pixel wide and prints to 0.01 pixel.
    // Even after rounding, the duration covers at least 99 resolution units.
    let resolution_limit = length / 99.;
    if numeric {
        let values = [a, b, length];
        let shared = steps
            .iter()
            .zip(values)
            .filter(|(_, v)| *v != 0.)
            .map(|(&step, _)| step)
            .fold(resolution_limit, f64::min);
        for (i, step) in steps.iter_mut().enumerate() {
            if values[i] == 0. {
                // Zero may denote any magnitude up to half the export resolution.
                *step = (10. * shared).min(resolution_limit);
            } else if i < 2 && a > 0. && b > 0. && values[i] > a.min(b) {
                *step = step.min(10. * shared * (values[i] / a.min(b)));
            } else {
                *step = step.min(shared);
            }
        }
    } else {
        for step in &mut steps {
            *step = step.min(resolution_limit.max(1e-15));
        }
    }
    let tolerance = steps.iter().map(|step| step * 0.5).sum::<f64>()
        + 4. * f64::EPSILON * a.abs().max(b.abs()).max(length);
    let distance = (b - a).abs();
    length >= 0. && distance.is_finite() && (distance - length).abs() <= tolerance
}

#[derive(Default)]
struct AxisColumn {
    format: Option<ValueFormat>,
    previous_clock: Option<f64>,
    day: f64,
    clock_resolution: Option<f64>,
}

impl AxisColumn {
    fn read(
        &mut self,
        field: &str,
        line: usize,
        column: usize,
        decimal: &mut Option<char>,
    ) -> Result<f64, TableError> {
        let (format, value) = ValueFormat::parse(field).map_err(|source| TableError::Value {
            line,
            column,
            source,
        })?;
        if *self.format.get_or_insert(format) != format {
            return Err(error(
                line,
                column,
                "Формат значения отличается от формата оси",
            ));
        }
        if let Some(mark) = field.chars().find(|c| matches!(c, '.' | ','))
            && *decimal.get_or_insert(mark) != mark
        {
            return Err(error(line, column, "Другой десятичный знак"));
        }
        if format != ValueFormat::Number {
            let step = written_step(field.trim());
            self.clock_resolution = Some(self.clock_resolution.unwrap_or(step).min(step));
        }
        Ok(value)
    }

    fn clock(&mut self, value: f64, forward: bool) -> f64 {
        if self.format != Some(ValueFormat::Time) {
            return value;
        }
        if let Some(previous) = self.previous_clock.replace(value) {
            // Compare clock readings before adding the day to preserve equality at midnight.
            self.day += if forward {
                f64::from(value < previous)
            } else {
                ((previous - value) / DAY).round()
            };
        }
        value + self.day * DAY
    }
}

pub fn read_table(text: &str) -> Result<Table, TableError> {
    let mut lines = text.strip_prefix('\u{feff}').unwrap_or(text).lines();
    let first =
        lines
            .next()
            .filter(|line| !line.is_empty())
            .ok_or(error(1, 1, "Пустая таблица"))?;
    let (kind, separator) = header(first)?;
    let mut decimal = match separator {
        ',' => Some('.'),
        ';' => Some(','),
        _ => None,
    };
    let (mut x, mut y) = (AxisColumn::default(), AxisColumn::default());
    let mut duration = AxisColumn {
        format: Some(ValueFormat::Number),
        ..Default::default()
    };
    let mut parts = Vec::new();
    let mut part = Vec::new();
    let mut line_number = 1;
    for line in lines {
        line_number += 1;
        if line.is_empty() {
            if !part.is_empty() {
                parts.push(std::mem::take(&mut part));
            }
            continue;
        }
        let fields: Vec<_> = line.split(separator).collect();
        let width = kind.header().len();
        if fields.len() != width {
            return Err(error(
                line_number,
                width.min(fields.len()) + 1,
                "Неверное число столбцов",
            ));
        }
        let mut read = |axis: &mut AxisColumn, i: usize| {
            axis.read(fields[i], line_number, i + 1, &mut decimal)
        };
        let start = read(&mut x, 0)?;
        let start = x.clock(start, true);
        let row = match kind {
            Kind::Points => {
                let value = read(&mut y, 1)?;
                Row::Point {
                    x: start,
                    y: y.clock(value, false),
                }
            }
            Kind::Envelope => {
                let low = read(&mut y, 1)?;
                let min = y.clock(low, false);
                let high = read(&mut y, 2)?;
                let max = if y.format == Some(ValueFormat::Time) {
                    high + (y.day + f64::from(high < low)) * DAY
                } else {
                    high
                };
                if max < min {
                    return Err(error(line_number, 3, "Максимум Y меньше минимума"));
                }
                Row::Envelope { x: start, min, max }
            }
            Kind::Levels => {
                let end = read(&mut x, 1)?;
                let mut end = x.clock(end, true);
                let length = read(&mut duration, 2)?;
                if x.format == Some(ValueFormat::Time) {
                    // The duration also identifies complete days between equal clock readings.
                    let days = ((length - (end - start)) / DAY).round().max(0.);
                    x.day += days;
                    end += days * DAY;
                }
                if !duration_matches(
                    &fields,
                    x.format == Some(ValueFormat::Number),
                    start,
                    end,
                    length,
                ) {
                    return Err(error(
                        line_number,
                        3,
                        "Длительность не согласуется с началом и концом",
                    ));
                }
                let value = read(&mut y, 3)?;
                Row::Level {
                    start,
                    end,
                    value: y.clock(value, false),
                }
            }
        };
        part.push(row);
    }
    if !part.is_empty() {
        parts.push(part);
    }
    let (Some(x_format), Some(y_format)) = (x.format, y.format) else {
        return Err(error(line_number + 1, 1, "Пустая таблица"));
    };
    Ok(Table {
        kind,
        separator,
        decimal,
        x_format,
        y_format,
        parts,
        clock_resolution: [
            x.clock_resolution.unwrap_or(0.),
            y.clock_resolution.unwrap_or(0.),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    #[test]
    fn blank_lines_and_days() -> Result<()> {
        let table = read_table(
            "\u{feff}Значение X\tЗначение Y\r\n\r\n23:59:59,5\t23:59:59\r\n\r\n\r\n00:00:00,1\t00:00:02\r\n00:00:00,1\t00:00:01\r\n\r\n",
        )?;
        assert_eq!(
            table.parts,
            [
                vec![Row::Point {
                    x: 86399.5,
                    y: 86399.
                }],
                vec![
                    Row::Point {
                        x: 86400.1,
                        y: 86402.
                    },
                    Row::Point {
                        x: 86400.1,
                        y: 86401.
                    }
                ]
            ]
        );
        assert!(
            table
                .info()?
                .contains(&("Диапазон X", "23:59:59,5 – 00:00:00,1 (+1 сут.)".into()))
        );
        let band = read_table("Значение X,Минимум Y,Максимум Y\n0,23:59:59,00:00:02")?;
        assert_eq!(
            band.parts[0][0],
            Row::Envelope {
                x: 0.,
                min: 86399.,
                max: 86402.
            }
        );
        assert_eq!(read_table("Значение X\tЗначение Y\n1\t2")?.decimal, None);
        Ok(())
    }

    #[test]
    fn equal_fractional_clocks_stay_on_the_same_day() -> Result<()> {
        let table = read_table("Значение X,Значение Y\n23:00,0\n12:24:32.08,1\n12:24:32.08,2")?;
        assert_eq!(
            table.parts[0][2],
            Row::Point {
                x: 86400. + 44672.08,
                y: 2.
            }
        );
        Ok(())
    }

    #[test]
    fn reports_line_and_field() {
        for (text, line, column) in [
            ("", 1, 1),
            ("a,b\n1,2", 1, 1),
            ("Значение X,чужой", 1, 2),
            ("Значение X,Значение Y\n", 2, 1),
            ("Значение X,Значение Y\n4", 2, 2),
            ("Значение X,Значение Y\n4,2,6", 2, 3),
            ("Значение X,Значение Y\n4,NaN", 2, 2),
            ("Значение X,Значение Y\n4,2\n\n12:15,2", 4, 1),
            ("Значение X;Минимум Y;Максимум Y\n1;0;12:15", 2, 3),
            ("Значение X;Минимум Y;Максимум Y\n1;3;2", 2, 3),
            ("Начало;Конец;Длительность;Значение\n0;12:15;1;1", 2, 2),
            ("Начало;Конец;Длительность;Значение\n0;1;12:15;1", 2, 3),
            (
                "Начало;Конец;Длительность;Значение\n12:00;12:01;360;2",
                2,
                3,
            ),
            ("Начало;Конец;Длительность;Значение\n1;3;-2;2", 2, 3),
            ("Начало;Конец;Длительность;Значение\n0;1;2;4", 2, 3),
            (
                "Начало;Конец;Длительность;Значение\n00:00:00;00:00:01;2;4",
                2,
                3,
            ),
            (
                "Начало;Конец;Длительность;Значение\n1000000;1000000,5;5;2",
                2,
                3,
            ),
            ("Значение X\tЗначение Y\n0,1\t2\n0.2\t2", 3, 1),
        ] {
            let message = read_table(text).unwrap_err().to_string();
            assert!(
                message.starts_with(&format!("Строка {line}, столбец {column}:")),
                "{message}"
            );
        }
    }
}
