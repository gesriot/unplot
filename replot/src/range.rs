use crate::ChartError;
use unplot::ValueFormat;

/// Format a date already validated and printed by the core.
pub(crate) fn russian_date(text: &str) -> String {
    let (date, time) = text.split_once(' ').unwrap_or((text, ""));
    let mut out = date.split('-').rev().collect::<Vec<_>>().join(".");
    if !time.is_empty() {
        out.push(' ');
        out.push_str(time);
    }
    out
}

fn bound(text: &str) -> Result<(ValueFormat, f64), unplot::Error> {
    if let Some((date, time)) = text.trim().split_once(' ')
        && let Some((day, rest)) = date.split_once('.')
        && let Some((month, year)) = rest.split_once('.')
    {
        return ValueFormat::parse(&format!("{year}-{month}-{day} {time}"));
    }
    ValueFormat::parse(text)
}

/// Numeric bounds also allow absolute, unwrapped seconds on temporal axes.
pub fn parse_range(
    pair: [&str; 2],
    format: ValueFormat,
    data: [f64; 2],
) -> Result<[f64; 2], ChartError> {
    let parse = |index: usize| {
        bound(pair[index]).map_err(|source| ChartError::RangeBound { index, source })
    };
    let (f, mut a) = parse(0)?;
    let (g, mut b) = parse(1)?;
    if f != g || (f != format && f != ValueFormat::Number) {
        return Err(ChartError::Settings(
            "Формат границ отличается от формата оси",
        ));
    }
    if f == ValueFormat::Time {
        const DAY: f64 = 86400.;
        if b < a {
            b += DAY;
        }
        if b < data[0] || a > data[1] {
            let shift = ((data[0].midpoint(data[1]) - a.midpoint(b)) / DAY).round() * DAY;
            a += shift;
            b += shift;
        }
    }
    if b <= a {
        return Err(ChartError::Settings(
            "Граница «до» должна быть больше границы «от»",
        ));
    }
    Ok([a, b])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_clock_and_calendar_ranges() -> anyhow::Result<()> {
        let data = [86340., 86520.];
        assert_eq!(
            parse_range(["-1,5", "2.5"], ValueFormat::Number, data)?,
            [-1.5, 2.5]
        );
        assert_eq!(
            parse_range(["23:59", "00:02"], ValueFormat::Time, data)?,
            data
        );
        assert_eq!(
            parse_range(["00:00", "00:02"], ValueFormat::Time, data)?,
            [86400., 86520.]
        );
        let range = parse_range(
            ["29.02.2024 23:59", "2024-03-01 00:01"],
            ValueFormat::DateTime,
            data,
        )?;
        assert_eq!(range[1] - range[0], 120.);
        for pair in [
            ["30.02.2024 23:59", "01.03.2024 00:01"],
            ["4", "3"],
            ["12:00", "2"],
        ] {
            assert!(parse_range(pair, ValueFormat::DateTime, data).is_err());
        }
        Ok(())
    }
}
