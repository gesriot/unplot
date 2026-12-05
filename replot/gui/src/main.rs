#![cfg_attr(windows, windows_subsystem = "windows")]

mod clipboard;
mod document;
mod preview;
mod style;

use anyhow::{Context, Result};
use document::{Document, Input};
use preview::{Edit, Job, Preview};
use replot::{Chart, ChartError, TimeMode};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    cell::RefCell,
    path::PathBuf,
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
    Startup,
    Proceed,
    Cancel,
    Save { url: String, save_as: bool },
    Style { url: String, reset: bool },
    Paste { text: Option<String> },
    Edit(Box<Edit>),
    Export { url: String, copy: bool },
}
enum Action {
    Command(Command),
    Drop(PathBuf),
    Close,
    Hover(bool),
    Rendered(u64, u64, Box<Result<Preview, (String, ChartError)>>),
}

#[cfg(target_os = "macos")]
fn app_menu(proxy: tao::event_loop::EventLoopProxy<Action>) -> Result<muda::Menu> {
    use muda::accelerator::{Accelerator, Code, Modifiers};
    use muda::{Menu, PredefinedMenuItem as Item, Submenu};
    let quit = muda::MenuItem::with_id(
        "quit",
        "Завершить Replot",
        true,
        Some(Accelerator::new(Modifiers::META, Code::KeyQ)),
    );
    muda::MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: muda::MenuEvent| {
        if event.id == "quit" {
            let _ = proxy.send_event(Action::Close);
        }
    })));
    let app = Submenu::with_items(
        "Replot",
        true,
        &[
            &Item::hide(Some("Скрыть Replot")),
            &Item::hide_others(Some("Скрыть остальные")),
            &Item::separator(),
            &quit,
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

enum Pending {
    Open(Input),
    Close,
}

struct Editor {
    current: Option<Document>,
    pending: Option<Pending>,
    document: u64,
    revision: u64,
    png: Rc<RefCell<Option<Preview>>>,
    sender: mpsc::Sender<Job>,
}

impl Editor {
    fn handle(&mut self, action: Action, window: &Window) -> Result<Option<Value>> {
        let intent = match action {
            Action::Command(Command::Ready) => {
                return Ok(Some(json!({"presets":{
                    "report": Chart::default(), "small": Chart::small_report(), "slide": Chart::slide()
                }})));
            }
            Action::Command(Command::Startup) => {
                let Some(input) = document::startup()? else {
                    return Ok(None);
                };
                Pending::Open(input)
            }
            Action::Command(Command::Open) => {
                let Some(path) = rfd::FileDialog::new()
                    .set_parent(window)
                    .set_title("Открыть таблицу или график")
                    .add_filter("Таблицы и графики", &["csv", "tsv", "txt", "json"])
                    .pick_file()
                else {
                    return Ok(None);
                };
                Pending::Open(Input::File(path))
            }
            Action::Drop(path) => Pending::Open(Input::File(path)),
            Action::Close => Pending::Close,
            Action::Command(Command::Cancel) => {
                self.pending = None;
                return Ok(None);
            }
            Action::Command(Command::Proceed) => {
                let Some(Pending::Open(input)) = self.pending.take() else {
                    return Ok(None);
                };
                let (doc, chart) = Document::open(input)?;
                let rows = doc.table.info()?;
                let xf = if chart.time_x == TimeMode::Clock {
                    doc.table.x_format
                } else {
                    unplot::ValueFormat::Number
                };
                let msg = json!({"opened":self.document+1,"name":doc.name,"rows":rows,"chart":chart,
                    "xBounds":document::range_text(chart.x_range,xf)?, "yBounds":document::range_text(chart.y_range,doc.table.y_format)?,
                    "temporary":doc.temporary(),"temporal":doc.table.x_format != unplot::ValueFormat::Number});
                self.current = Some(doc);
                self.document += 1;
                self.revision = 0;
                self.png.replace(None);
                return Ok(Some(msg));
            }
            Action::Command(Command::Paste { text }) => {
                let text = match text {
                    Some(text) => text,
                    None => arboard::Clipboard::new()
                        .context("Не удалось открыть буфер обмена")?
                        .get_text()
                        .context("В буфере обмена нет текста таблицы")?,
                };
                Pending::Open(Input::Text {
                    text,
                    name: "График".into(),
                })
            }
            Action::Command(Command::Save { url, save_as }) => {
                let image = self.png.borrow();
                let chart = &image
                    .as_ref()
                    .filter(|p| p.url == url)
                    .context("Дождитесь обновления графика")?
                    .chart;
                let doc = self.current.as_mut().context("Откройте таблицу")?;
                let saved = doc.save_graph(window, chart, save_as)?;
                return Ok(Some(json!({"saved":saved,"name":doc.name})));
            }
            Action::Command(Command::Style { url, reset }) => {
                let image = self.png.borrow();
                let builtin = Chart::default();
                let chart = if reset {
                    &builtin
                } else {
                    &image
                        .as_ref()
                        .filter(|p| p.url == url)
                        .context("Дождитесь обновления графика")?
                        .chart
                };
                style::save(style::path().as_deref(), chart)?;
                return Ok(Some(
                    json!({"resetStyle":reset,"status":if reset {"Встроенный стиль восстановлен"} else {"Стиль сохранён"}}),
                ));
            }
            Action::Hover(on) => return Ok(Some(json!({"hover":on}))),
            Action::Command(Command::Edit(edit)) => {
                if edit.document == self.document
                    && edit.revision > self.revision
                    && let Some(doc) = &self.current
                {
                    self.revision = edit.revision;
                    self.sender
                        .send(Job {
                            table: Arc::clone(&doc.table),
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
                    return Ok(self
                        .current
                        .as_ref()
                        .context("Откройте таблицу")?
                        .save_png(window, &p.bytes)?
                        .map(
                            |path| json!({"status":format!("График сохранён: {}",path.display())}),
                        ));
                }
                clipboard::copy(window, p)?;
                return Ok(Some(json!({"status":"Картинка скопирована"})));
            }
        };
        if self.pending.is_some() {
            return Ok(None);
        }
        self.pending = Some(intent);
        Ok(Some(json!({"guard":true})))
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
    let _menu = app_menu(events.create_proxy()).context("Не удалось создать меню")?;
    let builder = WindowBuilder::new();
    #[cfg(all(windows, target_env = "msvc"))]
    let builder = {
        use tao::platform::windows::{IconExtWindows, WindowBuilderExtWindows};
        let icon = tao::window::Icon::from_resource(1, None)
            .context("Не удалось загрузить значок окна")?;
        builder
            .with_window_icon(Some(icon.clone()))
            .with_taskbar_icon(Some(icon))
    };
    let window = builder
        .with_title("Replot")
        .with_inner_size(LogicalSize::new(1120, 720))
        .with_min_inner_size(LogicalSize::new(760, 480))
        .build(&events)
        .context("Не удалось создать окно")?;
    let window = Rc::new(window);
    let title_window = Rc::clone(&window);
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
        .replace("/* SCRIPT */", include_str!("ui.js"))
        .replace("/* SHORTCUTS */", include_str!("shortcuts.js"))
        .replace("{{version}}", env!("CARGO_PKG_VERSION"));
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
                "/logo.png" => (
                    200,
                    "image/png",
                    include_bytes!(concat!(env!("OUT_DIR"), "/logo.png"))
                        .as_slice()
                        .into(),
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
        .with_document_title_changed_handler(move |title| title_window.set_title(&title))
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
        .build(window.as_ref())
        .context("Не удалось открыть окно просмотра")?;
    let mut editor = Editor {
        current: None,
        pending: None,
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
            } => Action::Close,
            Event::UserEvent(Action::Command(Command::Proceed))
                if matches!(editor.pending, Some(Pending::Close)) =>
            {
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
            Err(e) => json!({"error":e.to_string()}),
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
