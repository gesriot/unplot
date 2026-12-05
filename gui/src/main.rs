#![cfg_attr(windows, windows_subsystem = "windows")]

mod axes;
mod document;
mod live;
mod preferences;
mod replot;

use axes::{Axes, Message};
use document::{Document, name};
use std::{borrow::Cow, cell::RefCell, path::PathBuf, process::ExitCode, rc::Rc, thread};

use anyhow::{Context, Result};
use serde_json::{Value, json};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::WindowBuilder,
};
use wry::{DragDropEvent, WebViewBuilder, http::Response};

enum Source {
    File(PathBuf),
    Clipboard,
}

type Loaded = (Document, Value, Vec<u8>);

fn load(source: Source) -> Result<Loaded> {
    match source {
        Source::File(path) => Document::open(path),
        Source::Clipboard => {
            let mut clipboard =
                arboard::Clipboard::new().context("Не удалось открыть буфер обмена")?;
            let data = clipboard.get_image().map_err(|err| {
                let message = match err {
                    arboard::Error::ContentNotAvailable => "В буфере обмена нет изображения",
                    _ => "Не удалось прочитать изображение из буфера обмена",
                };
                anyhow::Error::new(err).context(message)
            })?;
            let width = data
                .width
                .try_into()
                .context("Слишком большая ширина изображения")?;
            let height = data
                .height
                .try_into()
                .context("Слишком большая высота изображения")?;
            let doc = Document::from_raster(unplot::from_rgba(width, height, &data.bytes)?);
            let bytes = unplot::encode_png(&doc.raster)?;
            Ok((doc, Value::Null, bytes))
        }
    }
}

enum Intent {
    Load(Source),
    Close,
}

enum Action {
    Window(Message),
    Request(Intent),
    Hover(bool),
    Finished(Result<Loaded>),
    Traced(u64, Result<Box<live::ResultView>>),
}

fn save_location(doc: &Document, save_as: bool) -> Option<PathBuf> {
    if !save_as && let Some(file) = &doc.file {
        return Some(file.clone());
    }
    let mut dialog = rfd::FileDialog::new()
        .set_title("Сохранить проект")
        .add_filter("Проект Unplot", &["json"])
        .set_file_name(doc.suggested_name());
    if let Some(dir) = doc
        .file
        .as_ref()
        .or(doc.image.as_ref())
        .and_then(|p| p.parent())
    {
        dialog = dialog.set_directory(dir);
    }
    dialog.save_file()
}

fn error_dialog(message: &str) {
    rfd::MessageDialog::new()
        .set_title("Unplot")
        .set_description(message)
        .set_level(rfd::MessageLevel::Error)
        .show();
}

// Without an Edit menu, WebKit on macOS ignores Cmd+X, Cmd+C, Cmd+V and Cmd+A in text fields.
// The page sees these keys first, so the window's own shortcuts still win.
#[cfg(target_os = "macos")]
fn app_menu(proxy: tao::event_loop::EventLoopProxy<Action>) -> Result<muda::Menu> {
    use muda::accelerator::{Accelerator, Code, Modifiers};
    use muda::{Menu, PredefinedMenuItem as Item, Submenu};
    let quit = muda::MenuItem::with_id(
        "quit",
        "Завершить Unplot",
        true,
        Some(Accelerator::new(Modifiers::META, Code::KeyQ)),
    );
    muda::MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: muda::MenuEvent| {
        if event.id == "quit" {
            let _ = proxy.send_event(Action::Request(Intent::Close));
        }
    })));
    let app = Submenu::with_items(
        "Unplot",
        true,
        &[
            &Item::hide(Some("Скрыть Unplot")),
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

fn run() -> Result<()> {
    let events = EventLoopBuilder::<Action>::with_user_event().build();
    let proxy = events.create_proxy();
    // The event loop never returns, so the menu stays alive with the application.
    #[cfg(target_os = "macos")]
    let _menu = app_menu(proxy.clone()).context("Не удалось создать меню")?;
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
    let window = Rc::new(
        builder
            .with_title("Unplot")
            .with_inner_size(LogicalSize::new(1280, 800))
            .with_min_inner_size(LogicalSize::new(900, 600))
            .build(&events)
            .context("Не удалось создать окно")?,
    );

    let png = Rc::new(RefCell::new(None::<(String, Vec<u8>)>));
    let served = Rc::clone(&png);
    let title_window = Rc::clone(&window);
    let ipc = proxy.clone();
    let drop_events = proxy.clone();
    #[cfg(windows)]
    let mut context = wry::WebContext::new(Some(
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("Unplot/WebView2"),
    ));
    #[cfg(windows)]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        WebViewBuilder::new_with_web_context(&mut context).with_browser_accelerator_keys(false)
    };
    #[cfg(not(windows))]
    let builder = WebViewBuilder::new();
    let presets = {
        use unplot::Preset::*;
        [Auto, Smooth, Steps, Noisy, Dashed, Scan].map(|p| (p, p.settings()))
    };
    let settings_path = preferences::path();
    let prefs = settings_path
        .as_deref()
        .map(preferences::Preferences::load)
        .unwrap_or_default();
    let init = format!(
        "window.isMac = {}; window.appVersion = {}; window.presets = Object.fromEntries({}); window.defaultTolerance = {};
         window.preferences = {}; window.decimalComma = {};",
        cfg!(target_os = "macos"),
        serde_json::to_string(env!("CARGO_PKG_VERSION"))?,
        serde_json::to_string(&presets)?,
        unplot::DEFAULT_TOLERANCE,
        serde_json::to_string(&prefs)?,
        prefs.decimal_comma(preferences::decimal_separator().as_deref())
    );
    let webview = builder
        .with_custom_protocol("unplot".into(), move |_, request| {
            let path = request.uri().path();
            let (mime, body): (_, Cow<'static, [u8]>) = match path {
                "/" => (
                    "text/html; charset=utf-8",
                    include_str!("ui.html").as_bytes().into(),
                ),
                "/logo.png" => (
                    "image/png",
                    include_bytes!(concat!(env!("OUT_DIR"), "/logo.png"))
                        .as_slice()
                        .into(),
                ),
                "/ui.css" => ("text/css", include_str!("ui.css").as_bytes().into()),
                "/tuning.js" => (
                    "text/javascript; charset=utf-8",
                    include_str!("tuning.js").as_bytes().into(),
                ),
                "/views.js" => (
                    "text/javascript; charset=utf-8",
                    include_str!("views.js").as_bytes().into(),
                ),
                "/trace.js" => (
                    "text/javascript; charset=utf-8",
                    include_str!("trace.js").as_bytes().into(),
                ),
                "/area.js" => (
                    "text/javascript; charset=utf-8",
                    include_str!("area.js").as_bytes().into(),
                ),
                "/project.js" => (
                    "text/javascript; charset=utf-8",
                    include_str!("project.js").as_bytes().into(),
                ),
                "/axes.js" => (
                    "text/javascript; charset=utf-8",
                    include_str!("axes.js").as_bytes().into(),
                ),
                "/help.js" => (
                    "text/javascript; charset=utf-8",
                    include_bytes!("help.js").as_slice().into(),
                ),
                "/ui.js" => (
                    "text/javascript; charset=utf-8",
                    include_str!("ui.js").as_bytes().into(),
                ),
                _ => match served.borrow().as_ref() {
                    Some((url, bytes)) if url == path => ("image/png", bytes.clone().into()),
                    _ => {
                        return Response::builder()
                            .status(404)
                            .body(Cow::Borrowed(&[][..]))
                            .expect("404 is a valid response status");
                    }
                },
            };
            Response::builder()
                .header("Content-Type", mime)
                .header("Cache-Control", "no-store")
                .body(body)
                .expect("static response headers are valid")
        })
        .with_url("unplot://localhost/")
        .with_initialization_script(init)
        .with_document_title_changed_handler(move |title| title_window.set_title(&title))
        .with_ipc_handler(move |req| match serde_json::from_str(req.body()) {
            Ok(message) => {
                let _ = ipc.send_event(Action::Window(message));
            }
            Err(err) => eprintln!("Неверное сообщение окна: {err}"),
        })
        .with_drag_drop_handler(move |event| {
            match event {
                DragDropEvent::Enter { .. } => {
                    let _ = drop_events.send_event(Action::Hover(true));
                }
                DragDropEvent::Leave | DragDropEvent::Drop { .. } => {
                    let _ = drop_events.send_event(Action::Hover(false));
                    if let DragDropEvent::Drop { paths, .. } = event
                        && let Some(path) = paths.into_iter().next()
                    {
                        let _ = drop_events
                            .send_event(Action::Request(Intent::Load(Source::File(path))));
                    }
                }
                _ => {}
            }
            true
        })
        .build(&*window)
        .context("Не удалось запустить окно просмотра")?;

    let mut axes = Axes::default();
    let mut queue = live::Queue::default();
    let mut document = None::<Document>;
    let mut staged = None;
    let mut pending = None;
    let mut loading = false;
    let mut latest = 0u64;
    let mut preferences_failed = false;
    events.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        let notify = |message| {
            if let Err(err) = webview.evaluate_script(&format!("receive({message})")) {
                eprintln!("{err}");
                error_dialog("Не удалось обновить окно просмотра");
            }
        };
        let launch = |next: Option<(u64, live::Job)>| {
            if let Some((revision, job)) = next {
                let sender = proxy.clone();
                if let Err(e) = thread::Builder::new().name("trace".into()).spawn(move || {
                    let _ = sender.send_event(Action::Traced(revision, job.run()));
                }) {
                    let error = anyhow::Error::new(e).context("Не удалось начать расчёт");
                    let _ = proxy.send_event(Action::Traced(revision, Err(error)));
                }
            }
        };
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                let _ = proxy.send_event(Action::Request(Intent::Close));
            }
            Event::UserEvent(Action::Window(Message::Open)) => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Открыть картинку или проект")
                    .add_filter(
                        "Картинки и проекты",
                        &["png", "jpg", "jpeg", "bmp", "gif", "tif", "tiff", "webp", "json"],
                    )
                    .pick_file()
                {
                    let _ = proxy.send_event(Action::Request(Intent::Load(Source::File(path))));
                }
            }
            Event::UserEvent(Action::Window(Message::Paste)) => {
                let _ = proxy.send_event(Action::Request(Intent::Load(Source::Clipboard)));
            }
            Event::UserEvent(Action::Window(Message::Preferences { settings })) => {
                let saved = settings_path
                    .as_deref()
                    .context("Не найдена папка настроек")
                    .and_then(|path| settings.save(path));
                // Every checkbox or brush change saves, so a broken folder is reported once.
                if let Err(err) = saved
                    && !preferences_failed
                {
                    preferences_failed = true;
                    error_dialog(&format!("Не удалось сохранить настройки окна: {err}"));
                }
            }
            Event::UserEvent(Action::Window(Message::Calibrate { revision, draft })) => {
                let image = document.as_ref().map(|doc| doc.raster.as_ref());
                notify(axes.update(revision, draft, image))
            }
            Event::UserEvent(Action::Window(Message::Cursor { revision, point })) => {
                notify(axes.cursor(revision, point))
            }
            Event::UserEvent(Action::Window(Message::Trace { revision, draft, area })) => {
                let job = document
                    .as_ref()
                    .zip(draft)
                    .map(|(doc, draft)| {
                        Ok::<_, anyhow::Error>(live::Job {
                            image: doc.raster.clone(),
                            erased: doc.erased.clone(),
                            project: doc.project(draft, area)?,
                        })
                    })
                    .transpose();
                match job {
                    Ok(job) => launch(queue.replace(revision, job)),
                    Err(e) => {
                        queue.replace(revision, None);
                        notify(json!({"traced":revision, "reason":e.to_string()}));
                    }
                }
            }
            Event::UserEvent(Action::Traced(revision, result)) => {
                let (message, next) = queue.finish(revision, result);
                launch(next);
                if let Some(message) = message {
                    notify(message);
                }
            }
            Event::UserEvent(Action::Window(Message::Mask { revision, missed })) => {
                if revision == queue.revision && let Some(view) = &queue.ready {
                    notify(view.mask(revision, missed));
                }
            }
            Event::UserEvent(Action::Window(Message::Pick { revision, point })) => {
                let color = queue
                    .sample
                    .as_ref()
                    .and_then(|(im, bg)| unplot::sample_line_color(im, point, *bg));
                notify(json!({"picked": revision, "color": color}));
            }
            Event::UserEvent(Action::Window(Message::Export {
                revision,
                tsv,
                comma,
                levels,
                replot,
            })) => {
                let options = unplot::ExportOptions {
                    tsv,
                    decimal_comma: comma,
                    steps_table: levels,
                };
                let result = queue
                    .ready
                    .as_ref()
                    .zip(document.as_ref())
                    .filter(|_| revision == queue.revision)
                    .context("Дождитесь текущего результата")
                    .and_then(|(view, doc)| {
                        if replot {
                            let table = view.table(options)?;
                            let name = doc
                                .image
                                .as_deref()
                                .unwrap_or(std::path::Path::new("График.png"));
                            replot::launch(&table, name)?;
                            Ok(Some("График открыт в Replot"))
                        } else {
                            view.export(doc, options)
                        }
                    });
                match result {
                    Ok(note) => notify(json!({"exported": revision, "note":note})),
                    Err(e) => notify(json!({"exported": revision, "reason": e.to_string()})),
                }
            }
            Event::UserEvent(Action::Hover(on)) => notify(json!({ "hover": on })),
            // During loading the user has already agreed to leave the previous document.
            Event::UserEvent(Action::Request(Intent::Close)) if loading || document.is_none() => {
                *flow = ControlFlow::Exit;
            }
            Event::UserEvent(Action::Request(intent)) if pending.is_none() && !loading => {
                pending = Some(intent);
                notify(json!({"guard": true}));
            }
            Event::UserEvent(Action::Window(Message::Cancel)) => pending = None,
            Event::UserEvent(Action::Window(Message::Proceed)) => match pending.take() {
                Some(Intent::Close) => *flow = ControlFlow::Exit,
                Some(Intent::Load(source)) => {
                    loading = true;
                    latest += 1;
                    notify(json!({"loading": latest}));
                    let sender = proxy.clone();
                    if let Err(err) = thread::Builder::new().spawn(move || {
                        let _ = sender.send_event(Action::Finished(load(source)));
                    }) {
                        loading = false;
                        eprintln!("{err}");
                        notify(json!({"error": "Не удалось начать загрузку"}));
                    }
                }
                None => {}
            },
            Event::UserEvent(Action::Finished(result)) => match result {
                Ok((doc, state, bytes)) => {
                    let path = format!("/image/{latest}.png");
                    let message = json!({
                        "id": latest, "title": doc.title(), "state": state, "path": path,
                        "name": doc.image.as_deref().map(name).unwrap_or_else(|| "Буфер обмена".into())
                    });
                    staged = Some(doc);
                    png.replace(Some((path, bytes)));
                    notify(message);
                }
                Err(err) => {
                    loading = false;
                    notify(json!({"error":err.to_string()}));
                }
            },
            Event::UserEvent(Action::Window(Message::Displayed { ok })) => {
                loading = false;
                if let Some(doc) = staged.take() && ok {
                    queue.replace(queue.revision + 1, None);
                    queue.sample = None;
                    document = Some(doc);
                }
            }
            Event::UserEvent(Action::Window(Message::Save { draft, area, save_as })) => {
                let Some(doc) = &mut document else {
                    notify(json!({"error": "Откройте картинку перед сохранением проекта."}));
                    return;
                };
                let Some(path) = save_location(doc, save_as) else {
                    notify(json!({"saveCancelled":true}));
                    return;
                };
                match doc.save(&path, draft, area) {
                    Ok(()) => notify(json!({"saved":doc.title(), "name":doc.image.as_deref().map(name)})),
                    Err(e) => notify(json!({"error":e.to_string()})),
                }
            }
            _ => {}
        }
    })
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err:#}");
            error_dialog(&err.to_string());
            ExitCode::FAILURE
        }
    }
}
