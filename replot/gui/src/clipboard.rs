use anyhow::{Context, Result};

#[cfg(target_os = "macos")]
pub(crate) fn copy(_: &tao::window::Window, preview: &crate::preview::Preview) -> Result<()> {
    use objc2_app_kit::NSPasteboard;
    use objc2_foundation::{NSData, NSString};
    let png = NSData::with_bytes(&preview.bytes);
    let kind = NSString::from_str("public.png");
    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    board
        .setData_forType(Some(&png), &kind)
        .then_some(())
        .context("Не удалось поместить PNG в буфер обмена")
}

#[cfg(windows)]
pub(crate) fn copy(window: &tao::window::Window, preview: &crate::preview::Preview) -> Result<()> {
    use clipboard_win::{Clipboard, formats, raw};
    use tao::platform::windows::WindowExtWindows;
    let image =
        image::load_from_memory_with_format(&preview.bytes, image::ImageFormat::Png)?.into_rgba8();
    let mut pixels = image.into_raw();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    // A top-down, 32-bit CF_DIB carries pixels per metre for Office's bitmap reader.
    let ppm = (preview.chart.dpi / 0.0254).round() as i32;
    let mut dib = Vec::with_capacity(40 + pixels.len());
    for word in [
        40,
        preview.chart.width as i32,
        -(preview.chart.height as i32),
        (32 << 16) | 1,
        0,
        pixels.len() as i32,
        ppm,
        ppm,
        0,
        0,
    ] {
        dib.extend_from_slice(&word.to_le_bytes());
    }
    dib.extend_from_slice(&pixels);
    let png = raw::register_format("PNG").context("Не удалось зарегистрировать формат PNG")?;
    let _board = Clipboard::new_attempts_for(window.hwnd() as _, 10)
        .map_err(|e| std::io::Error::from_raw_os_error(e.raw_code()))
        .context("Не удалось открыть буфер обмена")?;
    raw::set(png.get(), &preview.bytes)
        .map_err(|e| std::io::Error::from_raw_os_error(e.raw_code()))
        .context("Не удалось скопировать PNG")?;
    raw::set_without_clear(formats::CF_DIB, &dib)
        .map_err(|e| std::io::Error::from_raw_os_error(e.raw_code()))
        .context("Не удалось скопировать растр")
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn copy(_: &tao::window::Window, preview: &crate::preview::Preview) -> Result<()> {
    let rgba =
        image::load_from_memory_with_format(&preview.bytes, image::ImageFormat::Png)?.into_rgba8();
    arboard::Clipboard::new()?
        .set_image(arboard::ImageData {
            width: rgba.width() as usize,
            height: rgba.height() as usize,
            bytes: rgba.into_raw().into(),
        })
        .context("Не удалось скопировать картинку")
}
