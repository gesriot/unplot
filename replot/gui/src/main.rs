#![cfg_attr(windows, windows_subsystem = "windows")]

mod clipboard;
mod preview;

use anyhow::{Context, Result};
use preview::{Edit, Job, Preview};
use replot::{Chart, ChartError, Table, read_table, save_png};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
    rc::Rc,
    sync::{Arc, mpsc},
    thread,
};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::{Window, WindowBuilder},
};
use wry::{DragDropEvent, WebViewBuilder};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
enum Command {
    Ready,
    Open,
    Paste { text: Option<String> },
    Edit(Box<Edit>),
    Export { url: String, copy: bool },
}
enum Action {
    Command(Command),
    Drop(PathBuf),
    Hover(bool),
    Rendered(u64, u64, Box<Result<Preview, (String, ChartError)>>),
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

fn open_file(path: &Path) -> Result<Table> {
    let text = fs::read_to_string(path).with_context(|| {
        format!(
            "Не удалось прочитать таблицу UTF-8 из файла {}",
            path.display()
        )
    })?;
    Ok(read_table(&text)?)
}

fn save(window: &Window, source: Option<&Path>, preview: &Preview) -> Result<Option<Value>> {
    let name = source
        .and_then(Path::file_stem)
        .map(|s| s.to_string_lossy())
        .unwrap_or("График".into());
    let mut dialog = rfd::FileDialog::new()
        .set_parent(window)
        .set_title("Сохранить PNG")
        .set_file_name(format!("{name}.png"))
        .add_filter("Изображение PNG", &["png"]);
    if let Some(dir) = source.and_then(Path::parent) {
        dialog = dialog.set_directory(dir);
    }
    let Some(path) = dialog.save_file() else {
        return Ok(None);
    };
    save_png(&path, source, &preview.bytes)
        .with_context(|| format!("Не удалось сохранить {}", path.display()))?;
    Ok(Some(
        json!({"status":format!("График сохранён: {}", path.display())}),
    ))
}

struct Editor {
    table: Option<Arc<Table>>,
    source: Option<PathBuf>,
    document: u64,
    revision: u64,
    png: Rc<RefCell<Option<Preview>>>,
    sender: mpsc::Sender<Job>,
}

impl Editor {
    fn handle(&mut self, action: Action, window: &Window) -> Result<Option<Value>> {
        let (path, new_table) = match action {
            Action::Command(Command::Ready) => {
                return Ok(Some(json!({"presets":{
                    "report": Chart::default(), "small": Chart::small_report(), "slide": Chart::slide()
                }})));
            }
            Action::Command(Command::Open) => {
                let Some(path) = rfd::FileDialog::new()
                    .set_parent(window)
                    .set_title("Открыть таблицу")
                    .add_filter("Таблицы", &["csv", "tsv", "txt"])
                    .pick_file()
                else {
                    return Ok(None);
                };
                let t = open_file(&path)?;
                (Some(path), t)
            }
            Action::Drop(path) => {
                let t = open_file(&path)?;
                (Some(path), t)
            }
            Action::Command(Command::Paste { text }) => {
                let text = match text {
                    Some(text) => text,
                    None => arboard::Clipboard::new()
                        .context("Не удалось открыть буфер обмена")?
                        .get_text()
                        .context("В буфере обмена нет текста таблицы")?,
                };
                (None, read_table(&text)?)
            }
            Action::Hover(on) => return Ok(Some(json!({"hover":on}))),
            Action::Command(Command::Edit(edit)) => {
                if edit.document == self.document
                    && edit.revision > self.revision
                    && let Some(t) = &self.table
                {
                    self.revision = edit.revision;
                    self.sender
                        .send(Job {
                            table: Arc::clone(t),
                            edit: *edit,
                        })
                        .ok()
                        .context("Очередь отрисовки закрыта")?;
                }
                return Ok(None);
            }
            Action::Rendered(doc, rev, result) => {
                if (doc, rev) != (self.document, self.revision) {
                    return Ok(None);
                }
                let message = match *result {
                    Ok(p) => {
                        let msg = json!({"document":doc,"revision":rev,"plot":p.url,"width":p.chart.width,"height":p.chart.height,"dpi":p.chart.dpi});
                        self.png.replace(Some(p));
                        msg
                    }
                    Err((field, e)) => {
                        json!({"document":doc,"revision":rev,"field":field,"error":e.to_string()})
                    }
                };
                return Ok(Some(message));
            }
            Action::Command(Command::Export { url, copy }) => {
                let image = self.png.borrow();
                let p = image
                    .as_ref()
                    .filter(|p| p.url == url)
                    .context("Дождитесь обновления графика")?;
                if !copy {
                    return save(window, self.source.as_deref(), p);
                }
                clipboard::copy(window, p)?;
                return Ok(Some(json!({"status":"Картинка скопирована"})));
            }
        };
        let name = path
            .as_deref()
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy())
            .unwrap_or("Таблица из буфера".into());
        let rows = new_table.info()?;
        self.document += 1;
        self.revision = 0;
        let msg = json!({"opened":self.document,"name":name,"rows":rows,
                "temporal":new_table.x_format != unplot::ValueFormat::Number});
        window.set_title(&name);
        self.png.replace(None);
        self.table = Some(Arc::new(new_table));
        self.source = path;
        Ok(Some(msg))
    }
}

fn run() -> Result<()> {
    let events = EventLoopBuilder::<Action>::with_user_event().build();
    let ipc = events.create_proxy();
    let drag = events.create_proxy();
    let finished = events.create_proxy();
    let (sender, jobs) = mpsc::channel::<Job>();
    thread::Builder::new()
        .name("replot-render".into())
        .spawn(move || {
            while let Ok(mut job) = jobs.recv() {
                if let Some(newer) = jobs.try_iter().last() {
                    job = newer;
                }
                let (doc, rev) = (job.edit.document, job.edit.revision);
                if finished
                    .send_event(Action::Rendered(doc, rev, Box::new(job.render())))
                    .is_err()
                {
                    break;
                }
            }
        })
        .context("Не удалось запустить отрисовку")?;
    #[cfg(target_os = "macos")]
    let _menu = app_menu().context("Не удалось создать меню")?;
    let window = WindowBuilder::new()
        .with_title("Replot")
        .with_inner_size(LogicalSize::new(1120, 720))
        .with_min_inner_size(LogicalSize::new(760, 480))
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
    let png = Rc::new(RefCell::new(None::<Preview>));
    let served = Rc::clone(&png);
    let webview = builder
        .with_custom_protocol("replot".into(), move |_, req| {
            let (status, mime, body): (_, _, Cow<'static, [u8]>) = match req.uri().path() {
                "/" => (
                    200,
                    "text/html; charset=utf-8",
                    html.as_bytes().to_vec().into(),
                ),
                path => match served.borrow().as_ref() {
                    Some(p) if p.url == path => (200, "image/png", p.bytes.clone().into()),
                    _ => (404, "text/plain", (&[][..]).into()),
                },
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
        .with_ipc_handler(move |request| match serde_json::from_str(request.body()) {
            Ok(command) => {
                let _ = ipc.send_event(Action::Command(command));
            }
            Err(e) => eprintln!("Ошибка команды окна: {e}"),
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
    let mut editor = Editor {
        table: None,
        source: None,
        document: 0,
        revision: 0,
        png,
        sender,
    };
    events.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        let action = match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *flow = ControlFlow::Exit;
                return;
            }
            Event::UserEvent(action) => action,
            _ => return,
        };
        let result = editor.handle(action, &window);
        let message = match result {
            Ok(Some(m)) => m,
            Ok(None) => return,
            Err(e) => json!({"error":format!("{e:#}")}),
        };
        if let Err(e) = webview.evaluate_script(&format!("receive({message})")) {
            eprintln!("Не удалось обновить окно: {e}");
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
