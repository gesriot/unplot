use crate::axes::Draft;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::sync::{Arc, Mutex};
use std::{
    ffi::OsStr,
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use unplot::{Project, RgbImage};

type Quad = [[f64; 2]; 4];

#[derive(Default)]
pub(crate) struct Document {
    pub(crate) image: Option<PathBuf>,
    pub(crate) file: Option<PathBuf>,
    pub(crate) raster: Arc<RgbImage>,
    pub(crate) erased: Arc<Mutex<Option<crate::live::Erased>>>,
    settings: Map<String, Value>,
}

const TUNING: [&str; 8] = [
    "color_tolerance",
    "strong_threshold",
    "weak_threshold",
    "line_width",
    "speck_radius",
    "max_gap_px",
    "output",
    "smooth_window",
];

pub(crate) fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn relative(image: &Path, directory: &Path) -> Result<PathBuf> {
    for (up, ancestor) in directory.ancestors().enumerate() {
        if let Ok(rest) = image.strip_prefix(ancestor) {
            // Forward slashes in the project also work when moving it between platforms.
            let parts: Vec<_> = std::iter::repeat_n(OsStr::new(".."), up)
                .chain(rest.iter())
                .collect();
            return Ok(parts.join(OsStr::new("/")).into());
        }
    }
    bail!("Картинка на другом диске. Сохраните проект рядом с картинкой.")
}

impl Document {
    pub(crate) fn from_raster(image: RgbImage) -> Self {
        Self {
            raster: Arc::new(image),
            ..Self::default()
        }
    }

    pub(crate) fn open(path: PathBuf) -> Result<(Self, Value, Vec<u8>)> {
        let mut doc = Self::default();
        let mut state = Value::Null;
        let image = if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            let mut project = Project::read(&path)?;
            let color = project.settings.remove("line_color");
            let tuning: Map<_, _> = TUNING
                .into_iter()
                .filter_map(|key| project.settings.remove(key).map(|v| (key.to_owned(), v)))
                .collect();
            state = json!({
                "points":project.points,
                "values":[project.x.values[0],project.y.values[0],project.x.values[1],project.y.values[1]],
                "scales":[project.x.scale,project.y.scale],
                "quad":project.area, "preset":project.preset, "color":color,
                "settings":tuning, "erase":project.erase,
            });
            let image = path.with_file_name(project.image);
            doc.settings = project.settings;
            doc.file = Some(path);
            image
        } else {
            path
        };
        doc.raster = Arc::new(unplot::load(&image)?);
        let bytes = unplot::encode_png(&doc.raster)?;
        doc.image = Some(image);
        Ok((doc, state, bytes))
    }

    pub(crate) fn title(&self) -> String {
        self.file
            .as_deref()
            .or(self.image.as_deref())
            .map(name)
            .unwrap_or_else(|| "Буфер обмена".into())
    }

    pub(crate) fn suggested_name(&self) -> String {
        if let Some(path) = &self.file {
            return name(path);
        }
        let stem = self
            .image
            .as_deref()
            .and_then(Path::file_stem)
            .unwrap_or("График".as_ref());
        format!("{}.unplot.json", stem.to_string_lossy())
    }

    pub(crate) fn project(&self, mut draft: Draft, area: Option<Quad>) -> Result<Project> {
        let [Some(origin), Some(xmax), Some(ymax)] = draft.points else {
            bail!("Установите три метки и введите значения осей.");
        };
        let preset = draft.preset;
        let mut settings = self.settings.clone();
        settings.append(&mut draft.settings);
        let erase = std::mem::take(&mut draft.erase);
        if let Some(color) = draft.color {
            settings.insert("line_color".into(), json!(color));
        } else {
            settings.remove("line_color");
        }
        let [x, y] = draft.into_axes();
        Ok(Project {
            format: 1,
            image: self
                .image
                .as_deref()
                .and_then(Path::file_name)
                .unwrap_or("График.png".as_ref())
                .into(),
            points: [origin, xmax, ymax],
            x,
            y,
            area,
            preset,
            erase,
            settings,
        })
    }

    pub(crate) fn save(&mut self, path: &Path, draft: Draft, area: Option<Quad>) -> Result<()> {
        let mut project = self.project(draft, area)?;
        let (_, _, effective) = project.resolve(&self.raster)?;
        let effective = serde_json::to_value(effective)?;
        let base = serde_json::to_value(project.preset.settings())?;
        project
            .settings
            .retain(|key, _| !TUNING.contains(&key.as_str()) || effective[key] != base[key]);
        let dir = path
            .parent()
            .context("Не указана папка проекта")?
            .canonicalize()
            .context("Не удалось открыть папку проекта")?;
        let file = dir.join(path.file_name().context("Не указано имя проекта")?);
        let image = if let Some(image) = &self.image {
            image
                .canonicalize()
                .context("Не удалось найти картинку проекта")?
        } else {
            let stem = file
                .file_stem()
                .and_then(|s| s.to_str())
                .context("Неверное имя проекта")?;
            file.with_file_name(format!(
                "{}.png",
                stem.strip_suffix(".unplot").unwrap_or(stem)
            ))
        };
        ensure!(
            file != image && fs::canonicalize(&file).ok().as_ref() != Some(&image),
            "Выберите для проекта имя, отличное от имени картинки."
        );
        project.image = relative(&image, &dir)?;
        // Keep the sidecar only after the project has also been written.
        if self.image.is_none() {
            let mut tmp = tempfile::NamedTempFile::new_in(&dir)
                .context("Не удалось создать файл картинки")?;
            tmp.write_all(&unplot::encode_png(&self.raster)?)
                .context("Не удалось записать картинку")?;
            tmp.persist_noclobber(&image)
                .context("Не удалось создать PNG. Выберите другое имя или папку проекта.")?;
            if let Err(err) = project.save(&file) {
                fs::remove_file(&image).with_context(|| {
                    format!("{err}. Не удалось удалить незавершённый файл картинки.")
                })?;
                return Err(err.into());
            }
        } else {
            project.save(&file)?;
        }
        self.file = Some(file);
        self.image = Some(image);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unplot::{Preset, Scale};
    fn draft() -> Draft {
        Draft {
            preset: Preset::Auto,
            settings: Map::new(),
            erase: Vec::new(),
            color: None,
            points: [Some([5., 40.]), Some([95., 43.]), Some([6., 3.])],
            values: ["23:59", "1,00", "00:02", "100"].map(str::to_owned),
            scales: [Scale::Linear, Scale::Log],
        }
    }
    fn png() -> Result<Vec<u8>> {
        Ok(unplot::encode_png(&unplot::from_rgba(4, 4, &[255; 64])?)?)
    }
    #[test]
    fn save_as_keeps_relative_image_and_raw_axes() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let sub = dir.join("рисунки");
        fs::create_dir(&sub)?;
        let image = sub.join("первый.png");
        let other = dir.join("другой.png");
        for (source, project_dir, expected) in [
            (&image, sub.as_path(), Path::new("первый.png")),
            (&image, dir, Path::new("рисунки/первый.png")),
            (&other, sub.as_path(), Path::new("../другой.png")),
        ] {
            fs::write(source, png()?)?;
            let (mut doc, state, _) = Document::open(source.clone())?;
            assert!(state.is_null());
            assert!(doc.suggested_name().ends_with(".unplot.json"));
            let path = project_dir.join("график.unplot.json");
            doc.save(&path, draft(), None)?;
            let p = Project::read(&path)?;
            assert_eq!(p.image, expected);
            assert_eq!(p.area, None);
            let (_, state, bytes) = Document::open(path)?;
            assert_eq!(state["values"], json!(draft().values));
            assert_eq!(state["scales"], json!(["linear", "log"]));
            assert_eq!(state["points"], json!(draft().points));
            assert_eq!(bytes, png()?);
        }
        Ok(())
    }

    #[test]
    fn reopened_project_keeps_preset_settings_and_corners() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("один.unplot.json");
        let mut doc = Document::from_raster(unplot::decode(&png()?)?);
        let mut q = [[-3., 4.], [105., 4.], [100., 37.], [-4., 42.]];
        doc.save(&path, draft(), Some(q))?;
        let mut p = Project::read(&path)?;
        assert_eq!(p.image, Path::new("один.png"));
        p.preset = Preset::Steps;
        p.erase = vec![unplot::EraseStroke {
            radius: 4.5,
            points: vec![[2.5, 1.], [3., 2.]],
        }];
        p.settings = Map::from_iter([
            ("color_tolerance".into(), json!(36)),
            ("extra".into(), json!([1, 2])),
        ]);
        p.settings.insert("line_color".into(), json!([20, 30, 230]));
        p.save(&path)?;
        let (mut loaded, state, bytes) = Document::open(path.clone())?;
        assert_eq!(state["quad"], json!(q));
        assert_eq!(bytes, png()?);
        let restored = || serde_json::from_value::<Draft>(state.clone());
        assert_eq!(restored()?.preset, Preset::Steps);
        assert_eq!(restored()?.color, Some([20, 30, 230]));
        q[0][0] = -5.;
        loaded.save(&path, restored()?, Some(q))?;
        let next = tmp.path().join("два.unplot.json");
        loaded.save(&next, restored()?, Some(q))?;
        assert!(!next.with_file_name("два.png").exists());
        for path in [path, next] {
            let p2 = Project::read(&path)?;
            assert_eq!(p2.area, Some(q));
            assert_eq!(p2.settings, p.settings);
            assert_eq!(p2.erase, p.erase);
            assert_eq!(p2.preset, p.preset);
            assert_eq!(p2.image, p.image);
        }
        Ok(())
    }

    #[test]
    fn only_non_default_tuning_is_written() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("settings.json");
        let mut doc = Document::from_raster(unplot::decode(&png()?)?);
        let mut d = draft();
        d.preset = Preset::Smooth;
        d.settings = serde_json::from_value(json!({"line_width":null,"color_tolerance":36,
            "strong_threshold":0.38,"smooth_window":9,"max_gap_px":0}))?;
        doc.save(&path, d, None)?;
        let p = Project::read(&path)?;
        assert_eq!(json!(p.settings), json!({"smooth_window":9,"max_gap_px":0}));
        assert!(serde_json::to_value(p)?.get("erase").is_none());
        Ok(())
    }

    #[test]
    fn failed_writes_leave_document_and_existing_files_intact() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("копия.unplot.json");
        let sidecar = tmp.path().join("копия.png");
        let mut doc = Document::from_raster(unplot::decode(&png()?)?);
        assert!(doc.save(&path, draft(), Some([[0.; 2]; 4])).is_err());
        assert!(!path.exists() && !sidecar.exists());
        fs::create_dir(&path)?;
        assert!(doc.save(&path, draft(), None).is_err());
        assert!(!sidecar.exists());
        fs::remove_dir(&path)?;
        fs::write(&sidecar, b"original")?;
        assert!(doc.save(&path, draft(), None).is_err());
        assert_eq!(fs::read(&sidecar)?, b"original");
        assert!(doc.image.is_none() && doc.file.is_none());
        let mut partial = draft();
        partial.points[1] = None;
        assert!(doc.save(&path, partial, None).is_err());
        Ok(())
    }

    #[test]
    fn bad_projects_report_kernel_errors() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("graph.json");
        let mut doc = Document::from_raster(unplot::decode(&png()?)?);
        doc.save(&path, draft(), None)?;
        let mut p = Project::read(&path)?;
        p.image = PathBuf::from("missing.png");
        p.save(&path)?;
        assert!(Document::open(path.clone()).is_err());
        p.format = 2;
        fs::write(&path, serde_json::to_vec(&p)?)?;
        assert!(matches!(Document::open(path.clone()), Err(e) if e.to_string().contains("версия")));
        fs::write(&path, b"{")?;
        assert!(matches!(Document::open(path), Err(e) if e.to_string().contains("JSON")));
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn separate_volumes_require_saving_beside_image() {
        assert!(relative(Path::new(r"C:\graph.png"), Path::new(r"D:\folder")).is_err());
    }
}
