use serde::Deserialize;
use serde_json::{Value, json};
use unplot::{Axis, AxisInput, Calibration, Scale, ValueFormat};

type Point = [f64; 2];

#[derive(Deserialize)]
#[serde(tag = "cmd", rename_all = "lowercase")]
pub(crate) enum Message {
    Open,
    Paste,
    Calibrate { revision: u64, draft: Draft },
    Cursor { revision: u64, point: Point },
}

#[derive(Deserialize)]
pub(crate) struct Draft {
    points: [Option<Point>; 3],
    values: [String; 4],
    scales: [Scale; 2],
}

#[derive(Default)]
pub(crate) struct Axes {
    current: Option<(u64, Calibration)>,
}

impl Axes {
    pub(crate) fn update(&mut self, revision: u64, draft: Draft) -> Value {
        let mut kinds = [None; 4];
        let mut labels: [Option<String>; 4] = Default::default();
        let mut errors: [Option<String>; 4] = Default::default();
        for (i, raw) in draft.values.iter().enumerate() {
            let result = ValueFormat::parse(raw).and_then(|(format, value)| {
                kinds[i] = Some(match format {
                    ValueFormat::Number => "число",
                    ValueFormat::Time => "время",
                    ValueFormat::DateTime => "дата и время",
                    _ => "значение",
                });
                draft.scales[i % 2].validate_value(format, value)?;
                labels[i] = Some(format.text(value, 0.)?.replace('.', ","));
                Ok::<_, unplot::Error>(())
            });
            errors[i] = result.err().map(|e| e.to_string());
        }
        let [x0, y0, x, y] = draft.values;
        let [sx, sy] = draft.scales;
        let inputs = [
            AxisInput {
                values: [x0, x],
                scale: sx,
            },
            AxisInput {
                values: [y0, y],
                scale: sy,
            },
        ];
        let [o, x, y] = draft.points;
        for (i, mark) in [x, y].into_iter().enumerate() {
            if let (Some(o), Some(p)) = (o, mark)
                && errors[i].is_none()
                && errors[i + 2].is_none()
            {
                let span = (p[0] - o[0]).hypot(p[1] - o[1]);
                let result = Axis::new(&inputs[i], span).and_then(|axis| {
                    labels[i] = Some(axis.text(axis.value(0.))?.replace('.', ","));
                    labels[i + 2] = Some(axis.text(axis.value(span))?.replace('.', ","));
                    Ok(())
                });
                if let Err(e) = result {
                    errors[i + 2] = Some(e.to_string());
                    labels[i + 2] = None;
                }
            }
        }
        self.current = None;
        if let [Some(o), Some(x), Some(y)] = draft.points
            && errors.iter().all(Option::is_none)
        {
            match Calibration::new([o, x, y], &inputs[0], &inputs[1]) {
                Ok(c) => self.current = Some((revision, c)),
                Err(e) => errors[3] = Some(e.to_string()),
            }
        }
        json!({"checked":revision, "kinds":kinds, "labels":labels, "errors":errors, "ready":self.current.is_some()})
    }

    pub(crate) fn cursor(&self, revision: u64, point: Point) -> Value {
        let result = self
            .current
            .filter(|(id, _)| *id == revision)
            .map(|(_, c)| {
                let [x, y] = c.values(point);
                Ok::<_, unplot::Error>([
                    c.x.text(x)?.replace('.', ","),
                    c.y.text(y)?.replace('.', ","),
                ])
            });
        match result {
            Some(Ok(values)) => json!({"cursor":revision, "values":values}),
            Some(Err(e)) => json!({"cursor":revision, "errorText":e.to_string()}),
            None => json!({"cursor":revision}),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{Result, bail};

    fn check(axes: &mut Axes, values: [&str; 4], scales: [&str; 2]) -> Result<Value> {
        let body = json!({"cmd":"calibrate","revision":5,"draft":{
            "points":[[0,100],[100,100],[0,0]],"values":values,"scales":scales}});
        let Message::Calibrate { revision, draft } = serde_json::from_str(&body.to_string())?
        else {
            bail!("expected calibration")
        };
        Ok(axes.update(revision, draft))
    }

    #[test]
    fn partial_marks_report_errors_before_the_third_click() -> Result<()> {
        let mut axes = Axes::default();
        let draft = serde_json::from_value(json!({
            "points": [[10.5,80.25],[100.75,79],null],
            "values": ["-0,5","","11:49",""],"scales": ["linear","log"]
        }))?;
        let result = axes.update(1, draft);
        assert_eq!(result["labels"][0], "-0,5");
        assert_eq!(result["errors"][1], "Введите значение оси");
        assert_eq!(result["errors"][2], "У начала и конца оси разные форматы");
        assert_eq!(result["ready"], false);
        assert!(axes.cursor(1, [10., 80.])["values"].is_null());
        Ok(())
    }

    #[test]
    fn coincident_and_collinear_marks_cannot_enable_cursor_values() -> Result<()> {
        for x in [[0., 0.], [20., 0.]] {
            let draft = serde_json::from_value(json!({
                "points": [[0,0],x,[40,0]], "values": ["1","1","10","10"], "scales": ["log","linear"]
            }))?;
            let result = Axes::default().update(7, draft);
            assert_eq!(result["ready"], false);
            assert!(result["errors"][2].is_string() || result["errors"][3].is_string());
        }
        Ok(())
    }

    #[test]
    fn messages_and_cursor_use_the_current_calibration() -> Result<()> {
        let mut axes = Axes::default();
        let reply = check(&mut axes, ["23:59", "1", "00:01", "100"], ["linear", "log"])?;
        assert_eq!(reply["ready"], true);
        assert_eq!(reply["kinds"][0], "время");
        assert_eq!(reply["labels"][2], "00:01:00");
        let Message::Cursor { revision, point } =
            serde_json::from_str(r#"{"cmd":"cursor","revision":5,"point":[62.5,50]}"#)?
        else {
            bail!("expected cursor")
        };
        assert_eq!(
            axes.cursor(revision, point)["values"],
            json!(["00:00:15", "10"])
        );
        assert!(axes.cursor(4, point)["values"].is_null());
        assert!(
            serde_json::from_str::<Message>(r#"{"cmd":"cursor","revision":5,"point":[0]}"#)
                .is_err()
        );
        let valid = check(
            &mut axes,
            ["2026-11-26 23:59", "-0,5", "2026-11-27 00:01", "0,5"],
            ["linear"; 2],
        )?;
        assert_eq!(valid["kinds"][0], "дата и время");
        assert_eq!(
            axes.cursor(5, [50., 25.])["values"],
            json!(["2026-11-27 00:00:00", "0,25"])
        );
        let bad = check(&mut axes, ["1", "-1", "11:49", "мусор"], ["linear", "log"])?;
        for i in [1, 2, 3] {
            assert!(bad["errors"][i].is_string());
        }
        assert!(bad["labels"][2].is_null());
        assert_eq!(bad["ready"], false);
        assert!(axes.cursor(5, point)["values"].is_null());
        Ok(())
    }
}
