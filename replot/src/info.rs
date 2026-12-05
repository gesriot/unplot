use crate::{Kind, Row, Table};
use unplot::ValueFormat;

fn format_name(format: ValueFormat) -> &'static str {
    match format {
        ValueFormat::Number => "число",
        ValueFormat::Time => "время суток",
        ValueFormat::DateTime => "дата и время",
        _ => "неизвестный формат",
    }
}

impl Table {
    /// Minimum and maximum data values for X and Y, including unwrapped clock times.
    pub fn bounds(&self) -> [[f64; 2]; 2] {
        let mut x = [f64::INFINITY, f64::NEG_INFINITY];
        let mut y = x;
        for &row in self.parts.iter().flatten() {
            let (a, b, c, d) = match row {
                Row::Point { x, y } => (x, x, y, y),
                Row::Envelope { x, min, max } => (x, x, min, max),
                Row::Level { start, end, value } => (start.min(end), start.max(end), value, value),
            };
            x = [x[0].min(a), x[1].max(b)];
            y = [y[0].min(c), y[1].max(d)];
        }
        [x, y]
    }

    /// Labels and values shared by the command and the window.
    pub fn info(&self) -> Result<Vec<(&'static str, String)>, unplot::Error> {
        let [x, y] = self.bounds();
        let rows: usize = self.parts.iter().map(Vec::len).sum();
        let range =
            |values: [f64; 2], format: ValueFormat, resolution| -> Result<String, unplot::Error> {
                let mut labels = Vec::new();
                for value in values {
                    let mut text = format.text(value, resolution)?;
                    if self.decimal == Some(',') {
                        text = text.replace('.', ",");
                    }
                    if format == ValueFormat::DateTime {
                        text = crate::range::russian_date(&text);
                    }
                    if format == ValueFormat::Time {
                        let day = (value / 86_400.).floor();
                        if day != 0. {
                            text.push_str(&format!(" ({day:+.0} сут.)"));
                        }
                    }
                    labels.push(text);
                }
                Ok(labels.join(" – "))
            };
        Ok(vec![
            (
                "Вид таблицы",
                match self.kind {
                    Kind::Points => "точки",
                    Kind::Envelope => "огибающая",
                    Kind::Levels => "уровни",
                }
                .into(),
            ),
            (
                "Разделитель",
                match self.separator {
                    ',' => "запятая",
                    ';' => "точка с запятой",
                    _ => "табуляция",
                }
                .into(),
            ),
            (
                "Десятичный знак",
                match self.decimal {
                    Some('.') => "точка",
                    Some(',') => "запятая",
                    _ => "не указан",
                }
                .into(),
            ),
            ("Частей", self.parts.len().to_string()),
            (
                if self.kind == Kind::Levels {
                    "Уровней"
                } else {
                    "Точек"
                },
                rows.to_string(),
            ),
            ("Формат X", format_name(self.x_format).into()),
            (
                "Диапазон X",
                range(x, self.x_format, self.clock_resolution[0])?,
            ),
            ("Формат Y", format_name(self.y_format).into()),
            (
                "Диапазон Y",
                range(y, self.y_format, self.clock_resolution[1])?,
            ),
        ])
    }
}
