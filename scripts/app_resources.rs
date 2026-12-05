//! Embed Explorer icons and Unicode version information without a resource compiler.
use std::{env, error::Error, fs, io::Cursor, path::PathBuf};

use image::{ImageFormat, RgbaImage, imageops};

pub(crate) fn build(name: &str, binary: &str, description: &str) -> Result<(), Box<dyn Error>> {
    let source = "../assets/icon.png";
    println!("cargo:rerun-if-changed={source}");
    let out = PathBuf::from(env::var("OUT_DIR")?);
    let icon = image::open(source)?.into_rgba8();
    if icon.width() != icon.height() {
        return Err("Для иконки нужна квадратная PNG".into());
    }
    let resized = |size| imageops::resize(&icon, size, size, imageops::FilterType::Lanczos3);
    resized(96).save(out.join("logo.png"))?;
    if env::var("CARGO_CFG_TARGET_OS")? != "windows" || env::var("CARGO_CFG_TARGET_ENV")? != "msvc"
    {
        return Ok(());
    }

    let sizes = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256];
    let mut group = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut res = Vec::new();
    resource(&mut res, 0, 0, &[]);
    for (i, size) in sizes.into_iter().enumerate() {
        let pixels = resized(size);
        let bytes = if size == 256 {
            let mut out = Cursor::new(Vec::new());
            pixels.write_to(&mut out, ImageFormat::Png)?;
            out.into_inner()
        } else {
            dib(&pixels)
        };
        let id = i as u16 + 1;
        group.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        group.extend((bytes.len() as u32).to_le_bytes());
        group.extend(id.to_le_bytes());
        resource(&mut res, 3, id, &bytes);
    }
    resource(&mut res, 14, 1, &group);
    resource(
        &mut res,
        16,
        1,
        &version_info(name, description, env!("CARGO_PKG_VERSION")),
    );
    let file = out.join(format!("{name}.res"));
    fs::write(&file, res)?;
    println!("cargo:rustc-link-arg-bin={binary}={}", file.display());
    Ok(())
}

fn dib(im: &RgbaImage) -> Vec<u8> {
    let side = im.width();
    let mask = (4 * side.div_ceil(32) * side) as usize;
    let mut data = Vec::new();
    // BITMAPINFOHEADER, bottom-up BGRA pixels and a DWORD-aligned AND mask.
    for n in [
        40,
        side,
        2 * side,
        0x0020_0001,
        0,
        4 * side * side,
        0,
        0,
        0,
        0,
    ] {
        data.extend(n.to_le_bytes());
    }
    for row in im.rows().rev() {
        for p in row {
            let [r, g, b, a] = p.0;
            data.extend([b, g, r, a]);
        }
    }
    data.resize(data.len() + mask, 0);
    data
}

fn align(bytes: &mut Vec<u8>) {
    bytes.resize(bytes.len().next_multiple_of(4), 0);
}

// Ordinal type/name, language, data and padding as expected by link.exe.
fn resource(out: &mut Vec<u8>, kind: u16, id: u16, bytes: &[u8]) {
    out.extend((bytes.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    for n in [0xffff, kind, 0xffff, id, 0, 0] {
        out.extend(n.to_le_bytes());
    }
    let (flags, language): (u16, u16) = if kind == 0 { (0, 0) } else { (0x30, 0x0419) };
    out.extend(flags.to_le_bytes());
    out.extend(language.to_le_bytes());
    out.extend([0; 8]);
    out.extend(bytes);
    align(out);
}

fn wide(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn block(key: &str, value: &[u8], text: bool, children: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = vec![0; 2];
    let length = if text { value.len() / 2 } else { value.len() };
    bytes.extend((length as u16).to_le_bytes());
    bytes.extend(u16::from(text).to_le_bytes());
    bytes.extend(wide(key));
    align(&mut bytes);
    bytes.extend(value);
    for child in children {
        align(&mut bytes);
        bytes.extend(child);
    }
    let size = bytes.len() as u16;
    bytes[..2].copy_from_slice(&size.to_le_bytes());
    bytes
}

fn version_info(name: &str, description: &str, version: &str) -> Vec<u8> {
    let major = env!("CARGO_PKG_VERSION_MAJOR")
        .parse::<u16>()
        .expect("numeric major version");
    let minor = env!("CARGO_PKG_VERSION_MINOR")
        .parse::<u16>()
        .expect("numeric minor version");
    let patch = env!("CARGO_PKG_VERSION_PATCH")
        .parse::<u16>()
        .expect("numeric patch version");
    let hi = (u32::from(major) << 16) | u32::from(minor);
    let lo = u32::from(patch) << 16;
    let fixed: Vec<u8> = [
        0xfeef04bd, 0x10000, hi, lo, hi, lo, 0x3f, 0, 0x40004, 1, 0, 0, 0,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect();
    let filename = format!("{name}.exe");
    let strings = [
        ("FileDescription", description),
        ("ProductName", name),
        ("OriginalFilename", filename.as_str()),
        ("InternalName", name),
        ("FileVersion", version),
        ("ProductVersion", version),
    ]
    .map(|(key, value)| block(key, &wide(value), true, &[]));
    let table = block("041904B0", &[], true, &strings);
    let info = block("StringFileInfo", &[], true, &[table]);
    let translation = block("Translation", &[0x19, 4, 0xb0, 4], false, &[]);
    let var = block("VarFileInfo", &[], true, &[translation]);
    block("VS_VERSION_INFO", &fixed, false, &[info, var])
}
