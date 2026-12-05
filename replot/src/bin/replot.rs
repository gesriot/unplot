use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    io::{self, Read},
    path::PathBuf,
    process::ExitCode,
};

const USAGE: &str = "Использование: replot ТАБЛИЦА --info (вместо пути можно указать -)";

fn run() -> Result<()> {
    let mut path = None;
    let mut info = false;
    for arg in env::args_os().skip(1) {
        match arg.to_str() {
            Some("--help" | "-h") => {
                println!("{USAGE}");
                return Ok(());
            }
            Some("--info") if !info => info = true,
            _ => {
                ensure!(
                    arg == "-" || !arg.to_string_lossy().starts_with('-'),
                    "{USAGE}"
                );
                ensure!(path.replace(PathBuf::from(arg)).is_none(), "{USAGE}");
            }
        }
    }
    ensure!(info, "{USAGE}");
    let path = path.context(USAGE)?;
    let text = if path.as_os_str() == "-" {
        let mut text = String::new();
        io::stdin()
            .read_to_string(&mut text)
            .context("Не удалось прочитать таблицу UTF-8 из стандартного ввода")?;
        text
    } else {
        fs::read_to_string(&path).with_context(|| {
            format!(
                "Не удалось прочитать таблицу UTF-8 из файла {}",
                path.display()
            )
        })?
    };
    for (label, value) in replot::read_table(&text)?.info()? {
        println!("{label}: {value}");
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
