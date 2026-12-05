use anyhow::{Context, Result};
use image::Rgb;
use std::{fs, process::Command};
use unplot::{Guide, Project, RgbImage};

#[test]
fn command_reads_the_saved_guide_and_exports_only_the_chosen_curve() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("chart.json");
    let source = serde_json::json!({"format":1,"image":"chart.png","points":[[0,0],[100,0],[0,60]],
        "x":{"values":["0","100"]},"y":{"values":["0","60"]},"area":[[0,0],[100,0],[100,60],[0,60]]});
    fs::write(&path, serde_json::to_vec(&source)?)?;
    let im = RgbImage::from_fn(100, 60, |x, y| {
        Rgb(
            if (4..96).contains(&x) && (y == 14 || (39..42).contains(&y)) {
                [16, 32, 182]
            } else {
                [255; 3]
            },
        )
    });
    im.save(dir.path().join("chart.png"))?;
    let g = Guide {
        points: [5., 25., 50., 75., 95.].map(|x| [x, 15.]).to_vec(),
        width: 5.,
    };
    let mut project = Project::read(&path)?;
    assert!(project.guide()?.is_none());
    let run = || -> Result<Vec<f64>> {
        let out = Command::new(env!("CARGO_BIN_EXE_trace"))
            .arg(&path)
            .args(["--view", "columns", "--tsv"])
            .output()?;
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        std::str::from_utf8(&out.stdout)?
            .lines()
            .skip(1)
            .map(|r| Ok(r.split('\t').nth(1).context("Нет Y")?.parse()?))
            .collect()
    };
    let a = run()?;
    project.set_guide(Some(&g))?;
    project.save(&path)?;
    let loaded = Project::read(&path)?;
    assert_eq!(loaded.guide()?, Some(g));
    loaded.save(&path)?;
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    assert_eq!(saved["guide"]["width"], 5.);
    assert!(saved.get("settings").is_none());
    let b = run()?;
    assert!(a.len() > 85 && a.iter().all(|y| *y > 38.));
    assert!(b.len() > 85 && b.iter().all(|y| (*y - 14.5).abs() < 1.));
    Ok(())
}
