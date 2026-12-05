use crate::{
    Chart, ChartError, Kind, Row, Table,
    layout::{Layout, layout},
};
use tiny_skia::{Color, FillRule, LineJoin, Mask, Paint, PathBuilder, Pixmap, Stroke, Transform};

fn ink(color: [u8; 3], alpha: u8) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(color[0], color[1], color[2], alpha);
    paint
}

fn stroke(image: &mut Pixmap, path: PathBuilder, paint: &Paint, width: f32, mask: Option<&Mask>) {
    if let Some(path) = path.finish() {
        let style = Stroke {
            width,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        image.stroke_path(&path, paint, &style, Transform::identity(), mask);
    }
}

fn segment(path: &mut PathBuilder, x: f32, y: f32, end_x: f32, end_y: f32) {
    path.move_to(x, y);
    path.line_to(end_x, end_y);
}

fn axes(image: &mut Pixmap, l: &Layout, chart: &Chart, grid: bool) {
    let r = l.plot;
    let mut path = PathBuilder::new();
    let scale = chart.dpi / 72.;
    for t in &l.x.items {
        let x = r.left() + r.width() * l.x.fraction(t.value) as f32;
        let len = if t.label.is_empty() {
            l.tick * 0.6
        } else {
            l.tick
        };
        if grid {
            if !t.label.is_empty() {
                segment(&mut path, x, r.top(), x, r.bottom());
            }
        } else {
            segment(&mut path, x, r.bottom(), x, r.bottom() + len);
        }
    }
    for t in &l.y.items {
        let y = l.py(t.value);
        let len = if t.label.is_empty() {
            l.tick * 0.6
        } else {
            l.tick
        };
        if grid {
            if !t.label.is_empty() {
                segment(&mut path, r.left(), y, r.right(), y);
            }
        } else {
            segment(&mut path, r.left() - len, y, r.left(), y);
        }
    }
    let (color, pt) = if grid {
        ([222, 226, 229], 0.35)
    } else {
        path.move_to(r.left(), r.top());
        path.line_to(r.left(), r.bottom());
        path.line_to(r.right(), r.bottom());
        if chart.frame {
            path.line_to(r.right(), r.top());
            path.close();
        }
        ([40, 45, 48], 0.6)
    };
    stroke(image, path, &ink(color, 255), pt * scale, None);
}

fn curve(image: &mut Pixmap, l: &Layout, chart: &Chart, table: &Table) -> Result<(), ChartError> {
    let mut clip = Mask::new(image.width(), image.height())
        .ok_or(ChartError::Settings("Не удалось создать область графика"))?;
    clip.fill_path(
        &PathBuilder::from_rect(l.plot),
        FillRule::Winding,
        false,
        Transform::identity(),
    );
    let line = ink(chart.color, 255);
    let width = chart.line_pt * chart.dpi / 72.;
    for part in &table.parts {
        let mut path = PathBuilder::new();
        match table.kind {
            Kind::Points => {
                if let [Row::Point { x, y }] = part.as_slice() {
                    if let Some(dot) =
                        PathBuilder::from_circle(l.px(*x), l.py(*y), (width * 0.65).max(0.75))
                    {
                        image.fill_path(
                            &dot,
                            &line,
                            FillRule::Winding,
                            Transform::identity(),
                            Some(&clip),
                        );
                    }
                    continue;
                }
                for (i, row) in part.iter().enumerate() {
                    if let Row::Point { x, y } = *row {
                        let (x, y) = (l.px(x), l.py(y));
                        if i == 0 {
                            path.move_to(x, y);
                        } else {
                            path.line_to(x, y);
                        }
                    }
                }
            }
            Kind::Levels => {
                let mut last = None;
                for row in part {
                    if let Row::Level { start, end, value } = *row {
                        let y = l.py(value);
                        if let Some((previous, previous_y)) = last {
                            let middle = l.px(start.midpoint(previous));
                            path.line_to(middle, previous_y);
                            path.line_to(middle, y);
                            path.line_to(l.px(start), y);
                        } else {
                            path.move_to(l.px(start), y);
                        }
                        path.line_to(l.px(end), y);
                        last = Some((end, y));
                    }
                }
            }
            Kind::Envelope => {
                let mut band = PathBuilder::new();
                for (i, row) in part.iter().enumerate() {
                    if let Row::Envelope { x, min, .. } = *row {
                        let (x, y) = (l.px(x), l.py(min));
                        if i == 0 {
                            path.move_to(x, y);
                            band.move_to(x, y);
                        } else {
                            path.line_to(x, y);
                            band.line_to(x, y);
                        }
                    }
                }
                for (i, row) in part.iter().rev().enumerate() {
                    if let Row::Envelope { x, max, .. } = *row {
                        let (x, y) = (l.px(x), l.py(max));
                        if i == 0 && part.len() > 1 {
                            path.move_to(x, y);
                        } else {
                            path.line_to(x, y);
                        }
                        band.line_to(x, y);
                    }
                }
                band.close();
                if let Some(band) = band.finish() {
                    image.fill_path(
                        &band,
                        &ink(chart.color, 65),
                        FillRule::Winding,
                        Transform::identity(),
                        Some(&clip),
                    );
                }
            }
        }
        stroke(image, path, &line, width, Some(&clip));
    }
    Ok(())
}

/// Render an opaque, antialiased chart and encode the physical pixel density in the PNG.
pub fn render_png(table: &Table, chart: &Chart) -> Result<Vec<u8>, ChartError> {
    let layout = layout(table, chart)?;
    let mut image = Pixmap::new(chart.width, chart.height)
        .ok_or(ChartError::Settings("Не удалось создать изображение"))?;
    image.fill(Color::WHITE);
    if chart.grid {
        axes(&mut image, &layout, chart, true);
    }
    curve(&mut image, &layout, chart, table)?;
    axes(&mut image, &layout, chart, false);
    for label in layout.labels {
        label.text.draw(&mut image, label.x, label.y, label.rotated);
    }
    let mut data = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut data, chart.width, chart.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let ppm = (chart.dpi / 0.0254).round() as u32;
        encoder.set_pixel_dims(Some(png::PixelDimensions {
            xppu: ppm,
            yppu: ppm,
            unit: png::Unit::Meter,
        }));
        encoder.write_header()?.write_image_data(image.data())?;
    }
    Ok(data)
}

/// Replace the destination only after the complete image has been written.
pub fn save_png(
    output: &std::path::Path,
    input: Option<&std::path::Path>,
    bytes: &[u8],
) -> std::io::Result<()> {
    use std::{io::Write, path::Path};
    if let Some(input) = input
        && output.exists()
        && input.canonicalize()? == output.canonicalize()?
    {
        return Err(std::io::Error::other(
            "Файл PNG совпадает с исходной таблицей",
        ));
    }
    let dir = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.persist(output)?;
    Ok(())
}
