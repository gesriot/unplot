use crate::{
    Chart, ChartError, Table,
    chart::XValues,
    text::{Caption, Face},
    ticks::{AxisSpec, Ticks},
};
use tiny_skia::Rect;

pub(crate) struct Label {
    pub(crate) text: Caption,
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) rotated: bool,
}
impl Label {
    fn new(text: Caption, x: f32, y: f32) -> Self {
        Self {
            text,
            x,
            y,
            rotated: false,
        }
    }
}
pub(crate) struct Layout {
    pub(crate) plot: Rect,
    pub(crate) x: Ticks,
    pub(crate) y: Ticks,
    pub(crate) time: XValues,
    pub(crate) labels: Vec<Label>,
    pub(crate) tick: f32,
}

impl Layout {
    pub(crate) fn px(&self, x: f64) -> f32 {
        self.plot.left() + self.plot.width() * self.x.fraction(self.time.value(x)) as f32
    }
    pub(crate) fn py(&self, y: f64) -> f32 {
        self.plot.bottom() - self.plot.height() * self.y.fraction(y) as f32
    }
}

const SMALL: ChartError = ChartError::Settings(
    "Слишком мало места для подписей: увеличьте размер графика или уменьшите шрифт",
);

fn captions(face: &Face, ticks: &Ticks) -> Result<Vec<Caption>, ChartError> {
    ticks.items.iter().map(|t| face.caption(&t.label)).collect()
}

pub(crate) fn layout(table: &Table, chart: &Chart) -> Result<Layout, ChartError> {
    chart.validate()?;
    let time = XValues::new(table, chart.time_x)?;
    let [x, y] = table.bounds();
    let xs = AxisSpec::new(
        x.map(|v| time.value(v)),
        chart.x_range,
        time.format,
        chart.log_x,
        false,
        false,
    )?;
    let ys = AxisSpec::new(
        y,
        chart.y_range,
        table.y_format,
        chart.log_y,
        true,
        chart.y_multiplier,
    )?;
    let face = Face::new(chart.font, false, chart.font_pt, chart.dpi);
    let bold = Face::new(chart.font, true, chart.font_pt * 1.15, chart.dpi);
    let title = bold.caption(&chart.title)?;
    let xlabel = face.caption(chart.x_label.as_deref().unwrap_or(time.label))?;
    let (width, height) = (chart.width as f32, chart.height as f32);
    let em = face.height();
    let pad = (em * 0.5).ceil();
    let gap = (em * 0.25).ceil();
    let tick = (em * 0.26).max(2.);
    if title.width.max(xlabel.width) > width - 2. * pad {
        return Err(SMALL);
    }
    let mut nx = (width / (em * 2.7)) as usize;
    let mut ny = (height / (em * 1.8)) as usize;
    nx = nx.clamp(1, 10);
    ny = ny.clamp(1, 8);
    loop {
        let x = xs.ticks(nx, chart.decimal_comma)?;
        let y = ys.ticks(ny, chart.decimal_comma)?;
        let xc = captions(&face, &x)?;
        let yc = captions(&face, &y)?;
        let (ylabel, mult) = if chart.multiplier_in_label && !y.multiplier.is_empty() {
            let label = label_with_multiplier(&chart.y_label, &y.multiplier);
            (face.caption(&label)?, face.caption("")?)
        } else {
            (face.caption(&chart.y_label)?, face.caption(&y.multiplier)?)
        };
        let max_xw = xc.iter().map(|c| c.width).fold(0., f32::max);
        let max_xh = xc.iter().map(|c| c.height).fold(0., f32::max);
        let max_yw = yc.iter().map(|c| c.width).fold(0., f32::max);
        let max_yh = yc.iter().map(|c| c.height).fold(0., f32::max);
        let left = pad + (ylabel.height + gap + max_yw + gap + tick).max(max_xw / 2.);
        let right = width - pad - max_xw / 2.;
        let top = pad
            + title.height
            + if title.height > 0. { gap } else { 0. }
            + max_yh / 2.
            + mult.height;
        let x_offset = (tick + gap).max(max_yh / 2. + gap);
        let bottom = height - pad - xlabel.height - gap - max_xh - x_offset;
        let Some(plot) = Rect::from_ltrb(left.ceil(), top.ceil(), right.floor(), bottom.floor())
        else {
            return Err(SMALL);
        };
        if plot.width() < em
            || plot.height() < em
            || ylabel.width > plot.height()
            || xlabel.width > plot.width()
            || mult.width > plot.width()
        {
            return Err(SMALL);
        }
        let mut labels = Vec::new();
        let mut last = f32::NEG_INFINITY;
        let mut x_fits = true;
        for (t, c) in x.items.iter().zip(xc) {
            if t.label.is_empty() {
                continue;
            }
            let at = plot.left() + plot.width() * x.fraction(t.value) as f32;
            x_fits &= at - c.width / 2. >= last;
            last = at + c.width / 2. + gap;
            let y = plot.bottom() + x_offset + c.height / 2.;
            labels.push(Label::new(c, at, y));
        }
        let mut last = f32::INFINITY;
        let mut y_fits = true;
        for (t, c) in y.items.iter().zip(yc) {
            if t.label.is_empty() {
                continue;
            }
            let at = plot.bottom() - plot.height() * y.fraction(t.value) as f32;
            y_fits &= at + c.height / 2. <= last;
            last = at - c.height / 2. - gap;
            let x = plot.left() - tick - gap - c.width / 2.;
            labels.push(Label::new(c, x, at));
        }
        if !x_fits || !y_fits {
            if (!x_fits && nx == 1) || (!y_fits && ny == 1) {
                return Err(SMALL);
            }
            nx -= usize::from(!x_fits);
            ny -= usize::from(!y_fits);
            continue;
        }
        let cx = (plot.left() + plot.right()) / 2.;
        let cy = (plot.top() + plot.bottom()) / 2.;
        let mult_x = plot.left() + mult.width / 2.;
        let mult_y = plot.top() - max_yh / 2. - mult.height / 2.;
        labels.push(Label::new(mult, mult_x, mult_y));
        let title_y = pad + title.height / 2.;
        labels.push(Label::new(title, width / 2., title_y));
        let xlabel_y = height - pad - xlabel.height / 2.;
        labels.push(Label::new(xlabel, cx, xlabel_y));
        labels.push(Label {
            x: pad + ylabel.height / 2.,
            y: cy,
            rotated: true,
            text: ylabel,
        });
        return Ok(Layout {
            plot,
            x,
            y,
            time,
            labels,
            tick,
        });
    }
}

// Russian scientific style puts the power of ten before the unit: «Напряжение, 10⁻³ В».
fn label_with_multiplier(label: &str, multiplier: &str) -> String {
    let power = multiplier.trim_start_matches("× ");
    match label.rsplit_once(", ") {
        _ if label.is_empty() => format!("×{power}"),
        Some((name, unit)) => format!("{name}, {power} {unit}"),
        None => format!("{label}, {power}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TimeMode, read_table, render_png};
    use anyhow::{Context, Result};

    #[test]
    fn multiplier_goes_before_the_unit() {
        let m = "× 10⁻³";
        assert_eq!(
            label_with_multiplier("Напряжение, В", m),
            "Напряжение, 10⁻³ В"
        );
        assert_eq!(label_with_multiplier("Ток, мА", m), "Ток, 10⁻³ мА");
        assert_eq!(label_with_multiplier("Значение", m), "Значение, 10⁻³");
        assert_eq!(label_with_multiplier("", m), "×10⁻³");
    }

    #[test]
    fn multiplier_is_measured_in_the_rotated_axis_label() -> Result<()> {
        let table = read_table("Значение X;Значение Y\n1;0,0008\n2;0,0016")?;
        let chart = Chart {
            y_label: "Значение".into(),
            multiplier_in_label: true,
            ..Chart::default()
        };
        let l = layout(&table, &chart)?;
        let face = Face::new(chart.font, false, chart.font_pt, chart.dpi);
        let expected = face.caption("Значение, 10⁻³")?;
        let label = l
            .labels
            .iter()
            .find(|label| label.rotated)
            .context("Нет подписи Y")?;
        assert_eq!(label.text.width, expected.width);
        assert!(
            !l.labels
                .iter()
                .any(|label| label.y < l.plot.top() && label.text.width > 0.)
        );
        Ok(())
    }

    #[test]
    fn measured_labels_fit_narrow_and_wide_canvases() -> Result<()> {
        let table = read_table(
            "Значение X;Значение Y\n2024-02-29 23:58:00;0,00081\n2024-03-01 00:02:00;0,00159",
        )?;
        for width in [320, 640, 1440] {
            let chart = Chart {
                width,
                height: 360,
                dpi: 96.,
                font_pt: 10.,
                title: "Измерение".into(),
                y_label: "Значение сигнала".into(),
                ..Chart::default()
            };
            let layout = layout(&table, &chart)?;
            let mut boxes = Vec::<Rect>::new();
            for l in layout.labels {
                let (w, h) = if l.rotated {
                    (l.text.height, l.text.width)
                } else {
                    (l.text.width, l.text.height)
                };
                if w == 0. || h == 0. {
                    continue;
                }
                let b = Rect::from_xywh(l.x - w / 2., l.y - h / 2., w, h)
                    .context("Недопустимые границы подписи")?;
                assert!(
                    b.left() >= 0.
                        && b.right() <= width as f32
                        && b.top() >= 0.
                        && b.bottom() <= 360.
                );
                assert!(
                    boxes.iter().all(|other| b.intersect(other).is_none()),
                    "overlap at width {width}: {b:?}"
                );
                boxes.push(b);
            }
        }
        Ok(())
    }

    #[test]
    fn isolated_point_centroid_and_elapsed_time() -> Result<()> {
        let table = read_table("Значение X,Значение Y\n23:59:00,1\n\n00:00:30,2")?;
        let chart = Chart {
            width: 720,
            height: 400,
            dpi: 96.,
            time_x: TimeMode::Minutes,
            x_range: Some([1., 3.]),
            y_range: Some([0., 5.]),
            line_pt: 4.,
            color: [220, 0, 0],
            ..Chart::default()
        };
        let l = layout(&table, &chart)?;
        let (expected_x, expected_y) = (
            l.plot.left() + l.plot.width() * 0.25,
            l.plot.bottom() - l.plot.height() * 0.4,
        );
        assert!((l.px(86430.) - expected_x).abs() < 0.01);
        assert!((l.py(2.) - expected_y).abs() < 0.01);
        let bytes = render_png(&table, &chart)?;
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes)).read_info()?;
        let mut buf = vec![
            0;
            reader
                .output_buffer_size()
                .context("Слишком большое изображение")?
        ];
        reader.next_frame(&mut buf)?;
        let (mut mass, mut x, mut y) = (0., 0., 0.);
        for (i, p) in buf.as_chunks::<4>().0.iter().enumerate() {
            let weight = f64::from(p[0].saturating_sub(p[1]));
            mass += weight;
            x += weight * ((i % chart.width as usize) as f64 + 0.5);
            y += weight * ((i / chart.width as usize) as f64 + 0.5);
        }
        assert!(
            mass > 0.
                && (x / mass - f64::from(expected_x)).hypot(y / mass - f64::from(expected_y))
                    <= 0.5
        );
        Ok(())
    }
}
