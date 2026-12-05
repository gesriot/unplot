use anyhow::{Context, Result, bail, ensure};
use replot::{
    Chart, Family, GraphFile, TimeMode, is_graph_file, parse_range, read_table, render_png,
    save_png,
};
use serde_json::{Map, json};
use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::ExitCode,
};
use unplot::ValueFormat;

const USAGE: &str = "Использование: replot ТАБЛИЦА --info или replot ТАБЛИЦА -o ФАЙЛ.png
  replot ГРАФИК.replot.json -o ФАЙЛ.png
  replot ТАБЛИЦА --chart ГРАФИК.replot.json -o ФАЙЛ.png
Вместо пути к таблице укажите - для чтения из стандартного ввода.
  --preset report|small|slide       Размер отчёта 16 × 10, 8 × 6 см или слайда
  --size ШИРИНА ВЫСОТА --dpi DPI   Размер в пикселях и разрешение
  --font sans|serif --font-size ПТ  Гарнитура и размер шрифта
  --title ТЕКСТ --x-label ТЕКСТ --y-label ТЕКСТ
  --x-range МИН МАКС --y-range МИН МАКС   Границы в единицах подписей
  --log-x --log-y                   Логарифмические оси
  --time clock|seconds|minutes      Время по таблице или от начала
  --multiplier auto|label|off             Множитель числовой оси Y
  --decimal comma|dot               Знак дробной части
  --grid --frame                    Сетка и полная рамка
  --line-width ПТ --color #RRGGBB   Толщина и цвет линии";

fn run() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let mut settings = Map::new();
    let mut chart_file = None;
    let (mut path, mut output) = (None, None);
    let (mut size, mut dpi, mut font_pt, mut line_pt) = (None, None, None, None);
    let (mut x_range, mut y_range) = (None, None);
    let mut info = false;
    while let Some(arg) = args.next() {
        let mut next = || {
            args.next()
                .with_context(|| format!("Укажите значение параметра {}", arg.to_string_lossy()))
        };
        let mut string = || {
            next()?
                .into_string()
                .map_err(|_: OsString| anyhow::anyhow!("Параметру нужен текст в Юникоде"))
        };
        let mut num = || -> Result<f32> {
            string()?
                .replace(',', ".")
                .parse()
                .context("Параметру нужно число")
        };
        match arg.to_str() {
            Some("--help" | "-h") => {
                println!("{USAGE}");
                return Ok(());
            }
            Some("--info") => info = true,
            Some("-o") => {
                ensure!(output.is_none(), "Укажите один выходной файл");
                output = Some(PathBuf::from(next()?));
            }
            Some("--chart") => {
                ensure!(chart_file.is_none(), "Укажите один файл настроек графика");
                chart_file = Some(PathBuf::from(next()?));
            }
            Some("--preset") => {
                let preset = match string()?.as_str() {
                    "report" => Chart::default(),
                    "small" => Chart::small_report(),
                    "slide" => Chart::slide(),
                    _ => bail!("Неизвестная заготовка размера"),
                };
                let preset = serde_json::to_value(preset)?;
                for key in ["width", "height", "dpi", "font_pt", "line_pt"] {
                    settings.insert(key.into(), preset[key].clone());
                }
            }
            Some("--size") => {
                size = Some((
                    string()?.parse().context("Недопустимая ширина")?,
                    string()?.parse().context("Недопустимая высота")?,
                ));
            }
            Some("--dpi") => dpi = Some(num()?),
            Some("--font-size") => font_pt = Some(num()?),
            Some("--line-width") => line_pt = Some(num()?),
            Some("--title") => {
                settings.insert("title".into(), json!(string()?));
            }
            Some("--x-label") => {
                settings.insert("x_label".into(), json!(string()?));
            }
            Some("--y-label") => {
                settings.insert("y_label".into(), json!(string()?));
            }
            Some("--x-range") => x_range = Some([string()?, string()?]),
            Some("--y-range") => y_range = Some([string()?, string()?]),
            Some("--log-x") => {
                settings.insert("log_x".into(), json!(true));
            }
            Some("--log-y") => {
                settings.insert("log_y".into(), json!(true));
            }
            Some("--grid") => {
                settings.insert("grid".into(), json!(true));
            }
            Some("--frame") => {
                settings.insert("frame".into(), json!(true));
            }
            Some("--font") => {
                let value = match string()?.as_str() {
                    "sans" => Family::Sans,
                    "serif" => Family::Serif,
                    _ => bail!("Неизвестная гарнитура"),
                };
                settings.insert("font".into(), json!(value));
            }
            Some("--time") => {
                let value = match string()?.as_str() {
                    "clock" => TimeMode::Clock,
                    "seconds" => TimeMode::Seconds,
                    "minutes" => TimeMode::Minutes,
                    _ => bail!("Неизвестный способ отсчёта времени"),
                };
                settings.insert("time_x".into(), json!(value));
            }
            Some("--decimal") => {
                let value = match string()?.as_str() {
                    "comma" => true,
                    "dot" => false,
                    _ => bail!("Неизвестный десятичный знак"),
                };
                settings.insert("decimal_comma".into(), json!(value));
            }
            Some("--multiplier") => {
                let (enabled, label) = match string()?.as_str() {
                    "auto" => (true, false),
                    "label" => (true, true),
                    "off" => (false, false),
                    _ => bail!("Неизвестный режим множителя"),
                };
                settings.insert("y_multiplier".into(), json!(enabled));
                settings.insert("multiplier_in_label".into(), json!(label));
            }
            Some("--color") => {
                let s = string()?;
                let rgb = s.strip_prefix('#').unwrap_or(&s);
                ensure!(
                    rgb.len() == 6 && rgb.bytes().all(|c| c.is_ascii_hexdigit()),
                    "Укажите цвет в формате #RRGGBB"
                );
                let [_, r, g, b] = u32::from_str_radix(rgb, 16)?.to_be_bytes();
                settings.insert("color".into(), json!([r, g, b]));
            }
            _ => {
                ensure!(
                    arg == "-" || !arg.to_string_lossy().starts_with('-'),
                    "{USAGE}"
                );
                ensure!(path.replace(PathBuf::from(arg)).is_none(), "{USAGE}");
            }
        }
    }
    ensure!(info || output.is_some(), "{USAGE}");
    let path = path.context(USAGE)?;
    ensure!(!replot::is_foreign_json(&path), replot::NOT_A_TABLE);
    let graph_input = is_graph_file(&path);
    ensure!(
        !(graph_input && chart_file.is_some()),
        "Укажите таблицу для параметра --chart"
    );
    let graph_path = if graph_input {
        Some(&path)
    } else {
        chart_file.as_ref()
    };
    let graph = graph_path.map(|p| GraphFile::read(p)).transpose()?;
    let table_path = if let Some(g) = graph.as_ref().filter(|_| graph_input) {
        g.table_path(&path)
    } else {
        path.clone()
    };
    let text = if table_path == Path::new("-") {
        let mut s = String::new();
        io::stdin()
            .read_to_string(&mut s)
            .context("Не удалось прочитать таблицу UTF-8 из стандартного ввода")?;
        s
    } else {
        fs::read_to_string(&table_path).with_context(|| {
            format!(
                "Не удалось прочитать таблицу UTF-8 из файла {}",
                table_path.display()
            )
        })?
    };
    let table = read_table(&text)?;
    if info {
        for (label, value) in table.info()? {
            println!("{label}: {value}");
        }
    }
    if let Some(output) = output {
        if let Some(p) = graph_path
            && output.exists()
        {
            ensure!(
                output.canonicalize()? != p.canonicalize()?,
                "Файл PNG совпадает с файлом графика"
            );
        }
        let base = graph.map(|g| g.chart).unwrap_or_default();
        let mut values = serde_json::to_value(base)?;
        for (key, value) in settings {
            values[key] = value;
        }
        let mut chart: Chart = serde_json::from_value(values)?;
        if let Some((w, h)) = size {
            (chart.width, chart.height) = (w, h);
        }
        if let Some(d) = dpi {
            chart.dpi = d;
        }
        if let Some(f) = font_pt {
            chart.font_pt = f;
        }
        if let Some(w) = line_pt {
            chart.line_pt = w;
        }
        let xf = if chart.time_x == TimeMode::Clock {
            table.x_format
        } else {
            ValueFormat::Number
        };
        if let Some(v) = x_range {
            chart.x_range = Some(parse_range([&v[0], &v[1]], xf, table.bounds()[0])?);
        }
        if let Some(v) = y_range {
            chart.y_range = Some(parse_range(
                [&v[0], &v[1]],
                table.y_format,
                table.bounds()[1],
            )?);
        }
        save_png(
            &output,
            (table_path != Path::new("-")).then_some(table_path.as_path()),
            &render_png(&table, &chart)?,
        )
        .with_context(|| format!("Не удалось сохранить PNG {}", output.display()))?;
    }
    Ok(())
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Ошибка: {err}");
            ExitCode::FAILURE
        }
    }
}
