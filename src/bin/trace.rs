use anyhow::{Context, Result, bail, ensure};
use std::{
    env,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
    time::Instant,
};
use unplot::{DEFAULT_TOLERANCE, ExportOptions, OutputMode, Project, export_table};

const USAGE: &str = "Использование: trace ПРОЕКТ [-o ФАЙЛ] [--tsv] [--decimal-comma] [--view columns|simplified|steps|auto|envelope] [--steps-table]";

fn run() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let (mut project, mut target, mut view) = (None, None, None);
    let mut options = ExportOptions::default();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--help" | "-h") => {
                println!("{USAGE}");
                return Ok(());
            }
            Some("-o") => {
                target = Some(PathBuf::from(
                    args.next().context("После -o укажите файл таблицы")?,
                ))
            }
            Some("--tsv") => options.tsv = true,
            Some("--decimal-comma") => options.decimal_comma = true,
            Some("--steps-table") => options.steps_table = true,
            Some("--view") => {
                view = Some(
                    match args
                        .next()
                        .context("После --view укажите вид результата")?
                        .to_str()
                    {
                        Some("columns") => OutputMode::Columns,
                        Some("steps") => OutputMode::Steps,
                        Some("simplified") => OutputMode::Simplified(DEFAULT_TOLERANCE),
                        Some("auto") => OutputMode::Auto,
                        Some("envelope") => OutputMode::Envelope,
                        _ => bail!("Неизвестный вид результата. {USAGE}"),
                    },
                )
            }
            _ if arg.to_string_lossy().starts_with('-') => {
                bail!("Неизвестный параметр {}. {USAGE}", arg.display())
            }
            _ => ensure!(
                project.replace(PathBuf::from(arg)).is_none(),
                "Укажите один файл проекта. {USAGE}"
            ),
        }
    }
    let path = project.context(USAGE)?;
    let start = Instant::now();
    let project = Project::read(&path)
        .with_context(|| format!("Не удалось открыть проект {}", path.display()))?;
    let image_path = path.with_file_name(&project.image);
    let image = unplot::load(&image_path)?;
    let (c, area, mut s) = project.resolve(&image)?;
    if let Some(v) = view {
        s.output = match (v, s.output) {
            (OutputMode::Simplified(_), OutputMode::Simplified(t)) => OutputMode::Simplified(t),
            _ => v,
        };
    } else if options.steps_table {
        s.output = OutputMode::Steps;
    }
    let read = start.elapsed();
    let image = if project.erase.is_empty() {
        image
    } else {
        unplot::erase_strokes(&image, &area, &project.erase)?
    };
    let t = s.trace_with_guide(&image, &c.frame, &area, project.guide()?.as_ref())?;
    let out = s.output(&t, &c.frame)?;
    let traced = start.elapsed() - read;
    let table = export_table(&out, &c, options)?;
    if let Some(file) = target {
        if let Ok(dest) = file.canonicalize() {
            let project_file = path
                .canonicalize()
                .context("Не удалось проверить путь к проекту")?;
            let image_file = image_path
                .canonicalize()
                .context("Не удалось проверить путь к изображению")?;
            ensure!(
                dest != project_file && dest != image_file,
                "Файл таблицы совпадает с проектом или изображением"
            );
        }
        unplot::save_text(&file, &table)
            .with_context(|| format!("Не удалось записать таблицу {}", file.display()))?;
    } else {
        io::stdout()
            .lock()
            .write_all(table.as_bytes())
            .context("Не удалось вывести таблицу")?;
    }
    let total = start.elapsed();
    let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.;
    let [r, g, b] = t.line_color;
    let q = t.quality;
    eprintln!(
        "Цвет #{r:02X}{g:02X}{b:02X}, толщина {:.2} px, частей {}, покрытие {:.2} %, попадание {:.2} %, сомнительный {}, время {:.2} мс (чтение {:.2}, трассировка {:.2}, экспорт {:.2})",
        t.width,
        q.parts,
        q.coverage * 100.,
        q.hit * 100.,
        if q.doubtful() { "да" } else { "нет" },
        ms(total),
        ms(read),
        ms(traced),
        ms(total - read - traced)
    );
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprint!("Ошибка: {e}");
            if let Some(cause) = e
                .chain()
                .skip(1)
                .find_map(|e| e.downcast_ref::<unplot::Error>())
            {
                eprint!(" – {cause}");
            }
            eprintln!();
            ExitCode::FAILURE
        }
    }
}
