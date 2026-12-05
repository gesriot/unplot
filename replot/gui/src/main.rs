#![cfg_attr(windows, windows_subsystem = "windows")]

use anyhow::{Context, Result};
use replot::{Chart, Table, read_table, render_png};
use serde_json::json;
use std::{borrow::Cow, cell::RefCell, fs, path::PathBuf, process::ExitCode, rc::Rc};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::WindowBuilder,
};
use wry::{DragDropEvent, WebViewBuilder};

enum Action {
    Open,
    Drop(PathBuf),
    Paste,
    Hover(bool),
    Resize(u32, u32, f32),
}

#[cfg(target_os = "macos")]
fn app_menu() -> Result<muda::Menu> {
    use muda::{Menu, PredefinedMenuItem as Item, Submenu};
    let app = Submenu::with_items(
        "Replot",
        true,
        &[
            &Item::hide(Some("Скрыть Replot")),
            &Item::hide_others(Some("Скрыть остальные")),
            &Item::separator(),
            &Item::quit(Some("Завершить Replot")),
        ],
    )?;
    let edit = Submenu::with_items(
        "Правка",
        true,
        &[
            &Item::cut(Some("Вырезать")),
            &Item::copy(Some("Скопировать")),
            &Item::paste(Some("Вставить")),
            &Item::select_all(Some("Выбрать все")),
        ],
    )?;
    let menu = Menu::with_items(&[&app, &edit])?;
    menu.init_for_nsapp();
    Ok(menu)
}

fn open_file(path: PathBuf) -> Result<(String, Table)> {
    let text = fs::read_to_string(&path).with_context(|| {
        format!(
            "Не удалось прочитать таблицу UTF-8 из файла {}",
            path.display()
        )
    })?;
    let name = path
        .file_name()
        .context("У файла нет имени")?
        .to_string_lossy();
    Ok((name.into_owned(), read_table(&text)?))
}

fn paste() -> Result<(String, Table)> {
    let text = arboard::Clipboard::new()
        .context("Не удалось открыть буфер обмена")?
        .get_text()
        .context("Не удалось прочитать текст из буфера обмена")?;
    Ok(("Таблица из буфера".into(), read_table(&text)?))
}

fn run() -> Result<()> {
    let events = EventLoopBuilder::<Action>::with_user_event().build();
    let ipc = events.create_proxy();
    let drag = events.create_proxy();
    #[cfg(target_os = "macos")]
    let _menu = app_menu().context("Не удалось создать меню")?;
    let window = WindowBuilder::new()
        .with_title("Replot")
        .with_inner_size(LogicalSize::new(1000, 620))
        .with_min_inner_size(LogicalSize::new(700, 440))
        .build(&events)
        .context("Не удалось создать окно")?;
    #[cfg(windows)]
    let mut context = wry::WebContext::new(Some(
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("Replot/WebView2"),
    ));
    #[cfg(windows)]
    let builder = WebViewBuilder::new_with_web_context(&mut context);
    #[cfg(not(windows))]
    let builder = WebViewBuilder::new();
    let html = include_str!("ui.html")
        .replace("/* STYLE */", include_str!("ui.css"))
        .replace("/* SCRIPT */", include_str!("ui.js"));
    let png = Rc::new(RefCell::new(Vec::new()));
    let served = Rc::clone(&png);
    let webview = builder
        .with_custom_protocol("replot".into(), move |_, req| {
            let (status, mime, body): (_, _, Cow<'static, [u8]>) = match req.uri().path() {
                "/" => (
                    200,
                    "text/html; charset=utf-8",
                    html.as_bytes().to_vec().into(),
                ),
                "/plot.png" => (200, "image/png", served.borrow().clone().into()),
                _ => (404, "text/plain", (&[][..]).into()),
            };
            wry::http::Response::builder()
                .status(status)
                .header("Content-Type", mime)
                .header("Cache-Control", "no-store")
                .body(body)
                .expect("static response headers are valid")
        })
        .with_url("replot://localhost/")
        .with_initialization_script(format!("window.isMac = {}", cfg!(target_os = "macos")))
        .with_ipc_handler(move |request| {
            let action = match request.body().as_str() {
                "open" => Action::Open,
                "paste" => Action::Paste,
                message => {
                    let Ok((w, h, dpr)) = serde_json::from_str::<(u32, u32, f32)>(message) else {
                        return;
                    };
                    Action::Resize(w, h, dpr)
                }
            };
            let _ = ipc.send_event(action);
        })
        .with_drag_drop_handler(move |event| {
            match event {
                DragDropEvent::Enter { .. } => {
                    let _ = drag.send_event(Action::Hover(true));
                }
                DragDropEvent::Leave => {
                    let _ = drag.send_event(Action::Hover(false));
                }
                DragDropEvent::Drop { paths, .. } => {
                    let _ = drag.send_event(Action::Hover(false));
                    if let Some(path) = paths.into_iter().next() {
                        let _ = drag.send_event(Action::Drop(path));
                    }
                }
                _ => {}
            }
            true
        })
        .build(&window)
        .context("Не удалось открыть окно просмотра")?;
    let mut table: Option<Table> = None;
    let mut revision = 0_u64;
    let mut chart = Chart {
        width: 640,
        height: 480,
        dpi: 96.,
        ..Chart::default()
    };
    events.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        let loaded = match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *flow = ControlFlow::Exit;
                return;
            }
            Event::UserEvent(Action::Open) => {
                let Some(path) = rfd::FileDialog::new()
                    .set_parent(&window)
                    .set_title("Открыть таблицу")
                    .add_filter("Таблицы", &["csv", "tsv", "txt"])
                    .pick_file()
                else {
                    return;
                };
                Some(open_file(path))
            }
            Event::UserEvent(Action::Drop(path)) => Some(open_file(path)),
            Event::UserEvent(Action::Paste) => Some(paste()),
            Event::UserEvent(Action::Hover(on)) => {
                if let Err(e) = webview.evaluate_script(&format!("receive({{hover:{on}}})")) {
                    eprintln!("Не удалось обновить окно: {e}");
                }
                return;
            }
            Event::UserEvent(Action::Resize(w, h, dpr)) => {
                (chart.width, chart.height, chart.dpi) = (w, h, 96. * dpr);
                if table.is_none() {
                    return;
                }
                None
            }
            _ => return,
        };
        let result = (|| -> Result<_> {
            let document = loaded.transpose()?;
            let current = document
                .as_ref()
                .map(|(_, t)| t)
                .or(table.as_ref())
                .context("Таблица не открыта")?;
            let bytes = render_png(current, &chart)?;
            revision += 1;
            let mut message = json!({"plot": format!("/plot.png?v={revision}")});
            if let Some((name, new_table)) = document {
                message["rows"] = json!(new_table.info()?);
                message["name"] = json!(name);
                table = Some(new_table);
            }
            png.replace(bytes);
            Ok(message)
        })();
        let message = result.unwrap_or_else(|error| json!({"error": format!("{error:#}")}));
        if let Some(name) = message["name"].as_str() {
            window.set_title(name);
        }
        if let Err(error) = webview.evaluate_script(&format!("receive({message})")) {
            eprintln!("Не удалось обновить окно: {error}");
        }
    })
}

fn main() -> ExitCode {
    if let Err(error) = run() {
        rfd::MessageDialog::new()
            .set_title("Replot")
            .set_description(format!("{error:#}"))
            .set_level(rfd::MessageLevel::Error)
            .show();
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
