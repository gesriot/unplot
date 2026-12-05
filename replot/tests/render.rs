use anyhow::{Context, Result};
use replot::{Chart, Family, read_table, render_png};
use std::{io::Cursor, path::Path, process::Command};

fn pixels(bytes: &[u8]) -> Result<(Vec<u8>, [u32; 2])> {
    let mut reader = png::Decoder::new(Cursor::new(bytes)).read_info()?;
    let ppm = reader
        .info()
        .pixel_dims
        .context("Нет физического размера")?;
    assert_eq!(
        (ppm.xppu, ppm.yppu, ppm.unit),
        (3780, 3780, png::Unit::Meter)
    );
    let mut data = vec![
        0;
        reader
            .output_buffer_size()
            .context("Слишком большое изображение")?
    ];
    let info = reader.next_frame(&mut data)?;
    Ok((data, [info.width, info.height]))
}

#[test]
fn reference_images() -> Result<()> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    for (name, text) in [
        (
            "points",
            "Значение X;Значение Y\n0;-0,0015\n1;0\n2;0,002\n\n3;0,001\n4;-0,001",
        ),
        (
            "levels",
            "Начало;Конец;Длительность;Значение\n23:59:58;23:59:59;1;1\n23:59:59;00:00:02;3;3\n\n00:00:03;00:00:04;1;2",
        ),
        (
            "envelope",
            "Значение X;Минимум Y;Максимум Y\n2024-02-29 23:59:00;1;3\n2024-03-01 00:00:00;2;5\n2024-03-01 00:01:00;0;4",
        ),
        ("log", "Значение X,Значение Y\n1,1\n2,5\n10,10\n100,1000"),
    ] {
        let chart = Chart {
            width: 480,
            height: 300,
            dpi: 96.,
            font_pt: 11.,
            line_pt: 1.5,
            color: [26, 84, 117],
            title: "Измерение".into(),
            font: if name == "envelope" {
                Family::Serif
            } else {
                Family::Sans
            },
            log_x: name == "log",
            log_y: name == "log",
            grid: name == "envelope",
            frame: name == "log",
            ..Chart::default()
        };
        let actual = render_png(&read_table(text)?, &chart)?;
        let reference = std::fs::read(folder.join(format!("{name}.png")))?;
        let (a, shape) = pixels(&actual)?;
        let (b, expected) = pixels(&reference)?;
        assert_eq!(shape, expected);
        assert_eq!(shape, [480, 300]);
        let mut outliers = 0;
        let mut absolute = 0_u64;
        for (a, b) in a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0) {
            let delta = a
                .iter()
                .zip(b)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(0);
            absolute += u64::from(delta);
            outliers += usize::from(delta > 8);
        }
        assert!(
            outliers <= 60 && absolute <= 12_000,
            "{name}: {outliers} pixels, error {absolute}"
        );
    }
    Ok(())
}

#[test]
fn cli_preserves_input_and_writes_physical_size() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let input = dir.path().join("input.csv");
    let output = dir.path().join("out.png");
    let text = "Значение X,Значение Y\n0,1\n1,2\n";
    std::fs::write(&input, text)?;
    let cli = || Command::new(env!("CARGO_BIN_EXE_replot"));
    let result = cli()
        .arg(&input)
        .args([
            "--size", "480", "300", "--dpi", "96", "--preset", "small", "-o",
        ])
        .arg(&output)
        .output()?;
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let bytes = std::fs::read(&output)?;
    assert_eq!(pixels(&bytes)?.1, [480, 300]);
    let chart = Chart {
        width: 480,
        height: 300,
        dpi: 96.,
        ..Chart::small_report()
    };
    assert!(bytes == render_png(&read_table(text)?, &chart)?);
    assert!(
        !cli()
            .arg(&input)
            .arg("-o")
            .arg(&input)
            .output()?
            .status
            .success()
    );
    assert_eq!(std::fs::read_to_string(&input)?, text);
    Ok(())
}

#[test]
fn clock_range_after_midnight_matches_unwrapped_seconds() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let input = dir.path().join("clock.csv");
    std::fs::write(
        &input,
        "Значение X,Значение Y\n23:59:00,1\n00:00:30,2\n00:02:00,1",
    )?;
    let draw = |lo, hi| -> Result<Vec<u8>> {
        let png = dir.path().join("clock.png");
        let result = Command::new(env!("CARGO_BIN_EXE_replot"))
            .arg(&input)
            .args([
                "--size",
                "480",
                "300",
                "--dpi",
                "96",
                "--x-range",
                lo,
                hi,
                "-o",
            ])
            .arg(&png)
            .output()?;
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        Ok(std::fs::read(png)?)
    };
    assert!(draw("00:00", "00:02")? == draw("86400", "86520")?);
    Ok(())
}

#[test]
fn cli_graph_and_explicit_table_render_the_same_png() -> Result<()> {
    use replot::{GraphFile, TableSource};
    use std::fs;
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let text = "Значение X;Значение Y\n23:59;1,25\n00:01;2,5";
    let chart = Chart {
        x_range: Some([86340., 86460.]),
        frame: true,
        title: "Ночь".into(),
        ..Chart::small_report()
    };
    let graph = dir.join("ночь.replot.json");
    let table = GraphFile::save(&graph, &TableSource::Text(text.into()), &chart)?;
    let reference = render_png(&read_table(text)?, &chart)?;
    let out = dir.join("result.png");
    for args in [
        vec![graph.as_os_str()],
        vec![table.as_os_str(), "--chart".as_ref(), graph.as_os_str()],
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_replot"))
            .args(args)
            .arg("-o")
            .arg(&out)
            .output()?;
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(fs::read(&out)? == reference);
    }
    Ok(())
}
