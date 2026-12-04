#![cfg_attr(windows, windows_subsystem = "windows")]

use std::{borrow::Cow, cell::RefCell, path::PathBuf, process::ExitCode, rc::Rc, thread};

use anyhow::{Context, Result};
use serde_json::json;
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

fn read_image(source: Source) -> Result<(String, Vec<u8>)> {
    let (name, image) = match source {
        Source::File(path) => {
            let image = unplot::load(&path)?;
            let name = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy();
            (name.into_owned(), image)
        }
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
            (
                "Буфер обмена".into(),
                unplot::from_rgba(width, height, &data.bytes)?,
            )
        }
    };
    Ok((
        name,
        unplot::encode_png(&image).context("Не удалось подготовить изображение к показу")?,
    ))
}

enum Action {
    Pick,
    Load(Source),
    Hover(bool),
    Finished(u64, Result<(String, Vec<u8>)>),
}

fn error_dialog(message: &str) {
    rfd::MessageDialog::new()
        .set_title("Unplot")
        .set_description(message)
        .set_level(rfd::MessageLevel::Error)
        .show();
}

fn run() -> Result<()> {
    let events = EventLoopBuilder::<Action>::with_user_event().build();
    let proxy = events.create_proxy();
    let window = Rc::new(
        WindowBuilder::new()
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
    let builder = WebViewBuilder::new_with_web_context(&mut context);
    #[cfg(not(windows))]
    let builder = WebViewBuilder::new();
    let webview = builder
        .with_custom_protocol("unplot".into(), move |_, request| {
            let path = request.uri().path();
            let (mime, body): (_, Cow<'static, [u8]>) = match path {
                "/" => (
                    "text/html; charset=utf-8",
                    include_str!("ui.html").as_bytes().into(),
                ),
                "/ui.css" => ("text/css", include_str!("ui.css").as_bytes().into()),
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
        .with_initialization_script(format!("window.isMac = {};", cfg!(target_os = "macos")))
        .with_document_title_changed_handler(move |title| title_window.set_title(&title))
        .with_ipc_handler(move |req| {
            let action = match serde_json::from_str::<String>(req.body()).as_deref() {
                Ok("open") => Action::Pick,
                Ok("paste") => Action::Load(Source::Clipboard),
                _ => {
                    eprintln!("Неизвестная команда окна");
                    return;
                }
            };
            let _ = ipc.send_event(action);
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
                        let _ = drop_events.send_event(Action::Load(Source::File(path)));
                    }
                }
                _ => {}
            }
            true
        })
        .build(&*window)
        .context("Не удалось запустить окно просмотра")?;

    let mut latest = 0;
    events.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        let notify = |message| {
            if let Err(err) = webview.evaluate_script(&format!("receive({message})")) {
                eprintln!("{err}");
                error_dialog("Не удалось обновить окно просмотра");
            }
        };
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *flow = ControlFlow::Exit,
            Event::UserEvent(Action::Pick) => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Открыть картинку")
                    .add_filter(
                        "Изображения",
                        &["png", "jpg", "jpeg", "bmp", "gif", "tif", "tiff", "webp"],
                    )
                    .pick_file()
                {
                    let _ = proxy.send_event(Action::Load(Source::File(path)));
                }
            }
            Event::UserEvent(Action::Hover(on)) => notify(json!({ "hover": on })),
            Event::UserEvent(Action::Load(source)) => {
                latest += 1;
                let id = latest;
                notify(json!({ "loading": id }));
                let sender = proxy.clone();
                if let Err(err) = thread::Builder::new().spawn(move || {
                    let _ = sender.send_event(Action::Finished(id, read_image(source)));
                }) {
                    eprintln!("{err}");
                    notify(json!({ "error": "Не удалось начать загрузку" }));
                }
            }
            Event::UserEvent(Action::Finished(id, result)) if id == latest => match result {
                Ok((name, bytes)) => {
                    let path = format!("/image/{id}.png");
                    let message = json!({ "id": id, "name": name, "path": path });
                    png.replace(Some((path, bytes)));
                    notify(message);
                }
                Err(err) => {
                    eprintln!("{err:#}");
                    notify(json!({ "error": err.to_string() }));
                }
            },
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
