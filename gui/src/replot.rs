use anyhow::{Context, Result, bail};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    thread,
};

fn candidates(exe: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    #[cfg(target_os = "macos")]
    {
        if let Some(dir) = exe
            .ancestors()
            .find(|p| p.extension().is_some_and(|e| e == "app"))
            .and_then(Path::parent)
        {
            paths.push(dir.join("Replot.app"));
            paths.push(PathBuf::from("/Applications/Replot.app"));
        }
    }
    if let Some(dir) = exe.parent() {
        paths.push(dir.join(format!("replot-gui{}", std::env::consts::EXE_SUFFIX)));
        #[cfg(windows)]
        paths.push(dir.join("Replot.exe"));
    }
    #[cfg(target_os = "macos")]
    if !paths
        .iter()
        .any(|p| p.extension().is_some_and(|ext| ext == "app"))
    {
        paths.push(PathBuf::from("/Applications/Replot.app"));
    }
    paths
}

fn is_editor(path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    if path.extension().is_some_and(|ext| ext == "app") {
        return path.is_dir();
    }
    #[cfg(windows)]
    if path.file_name().is_some_and(|name| name == "Replot.exe") {
        // The Cargo command is named replot.exe on the same case-insensitive filesystem.
        return path
            .parent()
            .and_then(|dir| dir.read_dir().ok())
            .is_some_and(|mut entries| {
                entries
                    .any(|e| e.is_ok_and(|e| e.file_name() == "Replot.exe" && e.path().is_file()))
            });
    }
    path.is_file()
}

pub(crate) fn launch(table: &str, image: &Path) -> Result<()> {
    let paths = candidates(&std::env::current_exe().context("Не удалось определить папку Unplot")?);
    let Some(path) = paths.iter().find(|p| is_editor(p)) else {
        bail!(
            "Replot не найден. Проверены пути: {}. Скопируйте таблицу и вставьте её в Replot вручную.",
            paths
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        );
    };
    let mut temp = tempfile::Builder::new()
        .prefix("replot-")
        .suffix(".tsv")
        .tempfile()
        .context("Не удалось создать временную таблицу")?;
    temp.write_all(table.as_bytes())
        .context("Не удалось записать временную таблицу")?;
    let temp = temp.into_temp_path();
    #[cfg(target_os = "macos")]
    let mut command = if path.extension().is_some_and(|e| e == "app") {
        let mut c = Command::new("/usr/bin/open");
        c.args(["-n", "-W", "-a"]).arg(path);
        if let Some(dir) = std::env::var_os("REPLOT_CONFIG_DIR") {
            let mut var = std::ffi::OsString::from("REPLOT_CONFIG_DIR=");
            var.push(dir);
            c.arg("--env").arg(var);
        }
        c.arg("--args");
        c
    } else {
        Command::new(path)
    };
    #[cfg(not(target_os = "macos"))]
    let mut command = Command::new(path);
    let mut child = command
        .arg("--from-unplot")
        .arg(image.file_name().unwrap_or(image.as_os_str()))
        .arg(&temp)
        .spawn()
        .with_context(|| format!("Не удалось открыть {}", path.display()))?;
    thread::Builder::new()
        .name("replot".into())
        .spawn(move || {
            if let Err(e) = child.wait() {
                eprintln!("Ошибка ожидания Replot: {e}");
            }
            drop(temp);
        })
        .context("Не удалось начать ожидание Replot")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn includes_adjacent_editor() {
        let paths = candidates(Path::new("install/bin/Unplot"));
        assert!(paths.contains(
            &Path::new("install/bin").join(format!("replot-gui{}", std::env::consts::EXE_SUFFIX))
        ));
        #[cfg(windows)]
        assert!(paths.contains(&PathBuf::from("install/bin/Replot.exe")));
    }

    #[test]
    fn finds_the_gui_beside_unplot() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let adjacent = dir
            .path()
            .join(format!("replot-gui{}", std::env::consts::EXE_SUFFIX));
        let paths = candidates(&dir.path().join("Unplot"));
        assert!(!is_editor(&adjacent));
        std::fs::write(&adjacent, [])?;
        assert_eq!(paths.iter().find(|p| is_editor(p)), Some(&adjacent));
        #[cfg(windows)]
        {
            let packaged = dir.path().join("Replot.exe");
            std::fs::write(dir.path().join("replot.exe"), [])?;
            assert!(!is_editor(&packaged));
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn prefers_sibling_bundle() {
        let paths = candidates(Path::new("/Volumes/Test/Unplot.app/Contents/MacOS/Unplot"));
        assert_eq!(paths[0], Path::new("/Volumes/Test/Replot.app"));
        assert_eq!(paths[1], Path::new("/Applications/Replot.app"));
    }
}
