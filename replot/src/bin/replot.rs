use anyhow::{Context, Result, bail, ensure};
use replot::{Chart, Family, TimeMode, read_table, render_png};
use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};
use unplot::ValueFormat;

const USAGE: &str = "Использование: replot ТАБЛИЦА --info или replot ТАБЛИЦА -o ФАЙЛ.png
Вместо пути к таблице укажите - для чтения из стандартного ввода.
  --preset report|small|slide       Размер отчёта 16 × 10, 8 × 6 см или слайда
  --size ШИРИНА ВЫСОТА --dpi DPI   Размер в пикселях и разрешение
  --font sans|serif --font-size ПТ  Гарнитура и размер шрифта
  --title ТЕКСТ --x-label ТЕКСТ --y-label ТЕКСТ
  --x-range МИН МАКС --y-range МИН МАКС   Границы в единицах подписей
  --log-x --log-y                   Логарифмические оси
  --time clock|seconds|minutes      Время по таблице или от начала
  --multiplier auto|off             Множитель числовой оси Y
  --decimal comma|dot               Знак дробной части
  --grid --frame                    Сетка и полная рамка
  --line-width ПТ --color #RRGGBB   Толщина и цвет линии";

fn range(pair: [String; 2], format: ValueFormat, data: [f64; 2]) -> Result<[f64; 2]> {
    let (f, a) = ValueFormat::parse(&pair[0])?;
    let (g, mut b) = ValueFormat::parse(&pair[1])?;
    ensure!(
        f == g && (f == format || f == ValueFormat::Number),
        "Формат границ отличается от формата оси"
    );
    if f == ValueFormat::Time {
        const DAY: f64 = 86400.;
        if b < a {
            b += DAY;
        }
        // A clock reading has no date. Select its occurrence nearest the data.
        if b < data[0] || a > data[1] {
            let days = ((data[0].midpoint(data[1]) - a.midpoint(b)) / DAY).round();
            return Ok([a + days * DAY, b + days * DAY]);
        }
    }
    Ok([a, b])
}

fn save(output: &Path, input: &Path, bytes: &[u8]) -> Result<()> {
    if input != Path::new("-") && output.exists() {
        ensure!(
            output.canonicalize()? != input.canonicalize()?,
            "Файл PNG совпадает с исходной таблицей"
        );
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

fn run() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let mut chart = Chart::default();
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
            Some("--preset") => {
                let preset = match string()?.as_str() {
                    "report" => Chart::default(),
                    "small" => Chart::small_report(),
                    "slide" => Chart::slide(),
                    _ => bail!("Неизвестная заготовка размера"),
                };
                (
                    chart.width,
                    chart.height,
                    chart.dpi,
                    chart.font_pt,
                    chart.line_pt,
                ) = (
                    preset.width,
                    preset.height,
                    preset.dpi,
                    preset.font_pt,
                    preset.line_pt,
                );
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
            Some("--title") => chart.title = string()?,
            Some("--x-label") => chart.x_label = Some(string()?),
            Some("--y-label") => chart.y_label = string()?,
            Some("--x-range") => x_range = Some([string()?, string()?]),
            Some("--y-range") => y_range = Some([string()?, string()?]),
            Some("--log-x") => chart.log_x = true,
            Some("--log-y") => chart.log_y = true,
            Some("--grid") => chart.grid = true,
            Some("--frame") => chart.frame = true,
            Some("--font") => {
                chart.font = match string()?.as_str() {
                    "sans" => Family::Sans,
                    "serif" => Family::Serif,
                    _ => bail!("Неизвестная гарнитура"),
                }
            }
            Some("--time") => {
                chart.time_x = match string()?.as_str() {
                    "clock" => TimeMode::Clock,
                    "seconds" => TimeMode::Seconds,
                    "minutes" => TimeMode::Minutes,
                    _ => bail!("Неизвестный способ отсчёта времени"),
                }
            }
            Some("--decimal") => {
                chart.decimal_comma = match string()?.as_str() {
                    "comma" => true,
                    "dot" => false,
                    _ => bail!("Неизвестный десятичный знак"),
                }
            }
            Some("--multiplier") => {
                chart.y_multiplier = match string()?.as_str() {
                    "auto" => true,
                    "off" => false,
                    _ => bail!("Неизвестный режим множителя"),
                }
            }
            Some("--color") => {
                let s = string()?;
                let rgb = s.strip_prefix('#').unwrap_or(&s);
                ensure!(
                    rgb.len() == 6 && rgb.bytes().all(|c| c.is_ascii_hexdigit()),
                    "Укажите цвет в формате #RRGGBB"
                );
                let [_, r, g, b] = u32::from_str_radix(rgb, 16)?.to_be_bytes();
                chart.color = [r, g, b];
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
    let text = if path == Path::new("-") {
        let mut s = String::new();
        io::stdin()
            .read_to_string(&mut s)
            .context("Не удалось прочитать таблицу UTF-8 из стандартного ввода")?;
        s
    } else {
        fs::read_to_string(&path).with_context(|| {
            format!(
                "Не удалось прочитать таблицу UTF-8 из файла {}",
                path.display()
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
        chart.x_range = x_range
            .map(|v| range(v, xf, table.bounds()[0]))
            .transpose()?;
        chart.y_range = y_range
            .map(|v| range(v, table.y_format, table.bounds()[1]))
            .transpose()?;
        save(&output, &path, &render_png(&table, &chart)?)
            .with_context(|| format!("Не удалось сохранить PNG {}", output.display()))?;
    }
    Ok(())
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Ошибка: {err:#}");
            ExitCode::FAILURE
        }
    }
}
