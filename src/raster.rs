use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder, ImageError, ImageReader, Limits, Rgb, RgbImage};
use thiserror::Error;

/// Decoder memory limit: enough for scans of about 200 megapixels
/// (the `image` default of 512 MiB rejects images above ~180 megapixels in RGB).
const MAX_DECODE_BYTES: u64 = 2 << 30;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum Error {
    #[error("Не удалось записать файл или таблицу")]
    Write(#[source] std::io::Error),
    #[error("Некорректный JSON или тип поля проекта (строка {}, столбец {})", .0.line(), .0.column())]
    ProjectJson(#[from] serde_json::Error),
    #[error("Неверный тип поля в настройках проекта")]
    SettingType(#[source] serde_json::Error),
    #[error("{0}")]
    Values(&'static str),
    #[error("Некорректное значение оси: {0}")]
    AxisValue(String),
    #[error("Точки не задают невырожденную систему осей")]
    InvalidFrame,
    #[error("Область поиска должна быть выпуклым четырёхугольником с пикселями изображения")]
    InvalidArea,
    #[error("Недопустимые параметры трассировки")]
    InvalidTraceParams,
    #[error("Допуск упрощения должен быть конечным и неотрицательным")]
    InvalidOutputTolerance,
    #[error("Окно сглаживания должно быть нулём или нечётным числом от трёх")]
    InvalidSmoothWindow,
    #[error("Для огибающей нужны измеренные профили линии")]
    MissingStrokeProfiles,
    #[error("Не удалось прочитать файл")]
    Read(#[from] std::io::Error),
    #[error("Формат не поддерживается или изображение повреждено")]
    Image(#[from] image::ImageError),
    #[error("Размер буфера не соответствует размерам изображения")]
    InvalidRgba,
    #[error("Изображение слишком большое")]
    TooLarge,
    #[error("{source}: {path}")]
    File { path: PathBuf, source: Box<Error> },
}

pub fn decode(bytes: &[u8]) -> Result<RgbImage, Error> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let image = reader.decode().map_err(|err| match err {
        ImageError::Limits(_) => Error::TooLarge,
        err => Error::Image(err),
    })?;
    if !image.color().has_alpha() {
        return Ok(image.into_rgb8());
    }
    let rgba = image.into_rgba8();
    from_rgba(rgba.width(), rgba.height(), &rgba)
}

pub fn load(path: &Path) -> Result<RgbImage, Error> {
    fs::read(path)
        .map_err(Error::from)
        .and_then(|bytes| decode(&bytes))
        .map_err(|source| Error::File {
            path: path.to_owned(),
            source: Box::new(source),
        })
}

pub fn from_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<RgbImage, Error> {
    let len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4));
    if width == 0 || height == 0 || len != Some(rgba.len()) {
        return Err(Error::InvalidRgba);
    }
    let mut image = RgbImage::new(width, height);
    for (pixel, &[r, g, b, a]) in image.pixels_mut().zip(rgba.as_chunks::<4>().0) {
        let alpha = u16::from(a);
        *pixel = Rgb(
            [r, g, b].map(|c| ((u16::from(c) * alpha + 255 * (255 - alpha) + 127) / 255) as u8)
        );
    }
    Ok(image)
}

/// Encodes for display only (the bytes stay in memory), so speed matters more than size.
pub fn encode_png(image: &RgbImage) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    PngEncoder::new_with_quality(&mut bytes, CompressionType::Fast, FilterType::Adaptive)
        .write_image(
            image,
            image.width(),
            image.height(),
            ExtendedColorType::Rgb8,
        )?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{Context, Result};
    use image::{Frame, ImageFormat, Rgba, RgbaImage, codecs::gif::GifEncoder};

    #[test]
    fn decodes_all_six_formats_by_content() -> Result<()> {
        let source = RgbImage::from_pixel(8, 5, Rgb([91, 91, 91]));
        for format in [
            ImageFormat::Png,
            ImageFormat::Jpeg,
            ImageFormat::Bmp,
            ImageFormat::Gif,
            ImageFormat::Tiff,
            ImageFormat::WebP,
        ] {
            let mut bytes = Cursor::new(Vec::new());
            source
                .write_to(&mut bytes, format)
                .with_context(|| format!("{format:?}"))?;
            assert_eq!(decode(bytes.get_ref())?, source, "{format:?}");
        }
        Ok(())
    }

    #[test]
    fn uses_first_gif_frame() -> Result<()> {
        let mut bytes = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut bytes);
            for red in [255, 0] {
                encoder.encode_frame(Frame::new(RgbaImage::from_pixel(
                    2,
                    1,
                    Rgba([red, 0, 0, 255]),
                )))?;
            }
        }
        assert_eq!(
            decode(&bytes)?,
            RgbImage::from_pixel(2, 1, Rgb([255, 0, 0]))
        );
        Ok(())
    }

    #[test]
    fn composites_clipboard_and_file_pixels_on_white() -> Result<()> {
        let rgba = RgbaImage::from_raw(3, 1, vec![0, 9, 25, 0, 255, 0, 0, 127, 3, 5, 7, 255])
            .context("three RGBA pixels")?;
        let image = from_rgba(3, 1, &rgba)?;
        assert_eq!(image.as_raw(), &[255, 255, 255, 255, 128, 128, 3, 5, 7]);
        let mut bytes = Cursor::new(Vec::new());
        rgba.write_to(&mut bytes, ImageFormat::Png)?;
        assert_eq!(decode(bytes.get_ref())?, image);
        assert_eq!(decode(&encode_png(&image)?)?, image);
        Ok(())
    }

    #[test]
    fn rejects_invalid_input() {
        assert!(decode(b"not a picture").is_err());
        for len in [3, 5] {
            assert!(matches!(
                from_rgba(1, 1, &vec![0; len]),
                Err(Error::InvalidRgba)
            ));
        }
        assert!(from_rgba(u32::MAX, u32::MAX, &[]).is_err());
    }

    /// CRC-32 of PNG chunks (type and data).
    fn crc32(bytes: &[u8]) -> u32 {
        !bytes.iter().fold(!0u32, |crc, &b| {
            (0..8).fold(crc ^ u32::from(b), |c, _| {
                (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg())
            })
        })
    }

    #[test]
    fn reports_too_large_images() {
        // A PNG of 100000 x 100000 RGB pixels (30 GB): rejected from its header.
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut chunk = |kind: &[u8], data: &[u8]| {
            let body = [kind, data].concat();
            png.extend((data.len() as u32).to_be_bytes());
            png.extend(&body);
            png.extend(crc32(&body).to_be_bytes());
        };
        let side = 100_000u32.to_be_bytes();
        chunk(b"IHDR", &[&side[..], &side, &[8, 2, 0, 0, 0]].concat());
        chunk(b"IDAT", &[]);
        chunk(b"IEND", &[]);
        assert!(matches!(decode(&png), Err(Error::TooLarge)));
    }

    #[test]
    fn loads_by_content_and_reports_path_on_failure() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("graph.txt");
        assert!(
            load(&path)
                .unwrap_err()
                .to_string()
                .contains(&*path.to_string_lossy())
        );
        fs::write(&path, b"broken")?;
        assert!(
            load(&path)
                .unwrap_err()
                .to_string()
                .contains(&*path.to_string_lossy())
        );
        let image = RgbImage::from_pixel(2, 3, Rgb([10, 20, 30]));
        fs::write(&path, encode_png(&image)?)?;
        assert_eq!(load(&path)?, image);
        Ok(())
    }
}
