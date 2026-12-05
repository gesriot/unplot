use crate::style;
use anyhow::{Context, Result, ensure};
use replot::{Chart, GraphFile, Table, TableSource, is_graph_file, read_table};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use tao::window::Window;
use unplot::ValueFormat;

pub(crate) enum Input {
    File(PathBuf),
    Text { text: String, name: String },
}

pub(crate) fn startup() -> Result<Option<Input>> {
    let mut args = std::env::args_os().skip(1);
    let Some(first) = args.next() else {
        return Ok(None);
    };
    let input = if first == "--from-unplot" {
        let name = args.next().context("Не указано имя картинки")?;
        let path = PathBuf::from(args.next().context("Не указана таблица из Unplot")?);
        let text = fs::read_to_string(&path).context("Не удалось прочитать таблицу из Unplot")?;
        // Consume only a handoff in the system temp directory, even if Unplot exits first.
        if path.parent() == Some(std::env::temp_dir().as_path())
            && path.file_name().and_then(|s| s.to_str()).is_some_and(|s| {
                s.strip_prefix("replot-")
                    .and_then(|s| s.strip_suffix(".tsv"))
                    .is_some_and(|id| {
                        id.len() == 6 && id.bytes().all(|c| c.is_ascii_alphanumeric())
                    })
            })
            && let Err(e) = fs::remove_file(&path)
        {
            eprintln!("Не удалось удалить временную таблицу: {e}");
        }
        Input::Text {
            text,
            name: name.to_string_lossy().into_owned(),
        }
    } else {
        Input::File(first.into())
    };
    ensure!(args.next().is_none(), "Укажите один файл для открытия");
    Ok(Some(input))
}

pub(crate) struct Document {
    pub table: Arc<Table>,
    source: TableSource,
    graph: Option<PathBuf>,
    pub name: String,
}

impl Document {
    pub(crate) fn open(input: Input) -> Result<(Self, Chart)> {
        let (table, source, graph, name, chart) = match input {
            Input::File(path) if is_graph_file(&path) => {
                let file = GraphFile::read(&path)?;
                let table = file.open_table(&path)?;
                let source = TableSource::File(file.table_path(&path));
                let name = filename(&path);
                (table, source, Some(path), name, Some(file.chart))
            }
            Input::File(path) => {
                ensure!(!replot::is_foreign_json(&path), replot::NOT_A_TABLE);
                let text = fs::read_to_string(&path)
                    .with_context(|| format!("Не удалось прочитать таблицу {}", path.display()))?;
                let name = filename(&path);
                (
                    read_table(&text)?,
                    TableSource::File(path),
                    None,
                    name,
                    None,
                )
            }
            Input::Text { text, name } => (
                read_table(&text)?,
                TableSource::Text(text),
                None,
                name,
                None,
            ),
        };
        let chart = chart.unwrap_or_else(|| style::load(style::path().as_deref(), &table));
        Ok((
            Self {
                table: Arc::new(table),
                source,
                graph,
                name,
            },
            chart,
        ))
    }

    pub(crate) fn temporary(&self) -> bool {
        matches!(self.source, TableSource::Text(_))
    }

    fn table_path(&self) -> Option<&Path> {
        match &self.source {
            TableSource::File(path) => Some(path),
            TableSource::Text(_) => None,
        }
    }

    fn dialog(&self, window: &Window, title: &str, suffix: &str) -> rfd::FileDialog {
        let stem = if let Some(graph) = &self.graph {
            graph.with_extension("")
        } else {
            PathBuf::from(&self.name)
        };
        let base = stem
            .file_stem()
            .unwrap_or(stem.as_os_str())
            .to_string_lossy();
        let mut dialog = rfd::FileDialog::new()
            .set_parent(window)
            .set_title(title)
            .set_file_name(format!("{base}.{suffix}"));
        if let Some(dir) = self
            .graph
            .as_deref()
            .or(self.table_path())
            .and_then(Path::parent)
        {
            dialog = dialog.set_directory(dir);
        }
        dialog
    }

    pub(crate) fn save_graph(
        &mut self,
        window: &Window,
        chart: &Chart,
        save_as: bool,
    ) -> Result<bool> {
        let path = if let Some(path) = self.graph.as_ref().filter(|_| !save_as) {
            path.clone()
        } else {
            let Some(mut path) = self
                .dialog(window, "Сохранить график", "replot.json")
                .add_filter("График Replot", &["json"])
                .save_file()
            else {
                return Ok(false);
            };
            if !is_graph_file(&path) {
                if path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
                {
                    path.set_extension("");
                }
                let mut name = path.into_os_string();
                name.push(".replot.json");
                path = name.into();
                ensure!(
                    !path.try_exists()?,
                    "Файл {} уже существует. Для замены укажите его полное имя в диалоге.",
                    path.display()
                );
            }
            path
        };
        let table = GraphFile::save(&path, &self.source, chart)?;
        self.name = filename(&path);
        self.source = TableSource::File(table);
        self.graph = Some(path);
        Ok(true)
    }

    pub(crate) fn save_png(&self, window: &Window, bytes: &[u8]) -> Result<Option<PathBuf>> {
        let Some(path) = self
            .dialog(window, "Сохранить PNG", "png")
            .add_filter("Изображение PNG", &["png"])
            .save_file()
        else {
            return Ok(None);
        };
        if let Some(graph) = &self.graph
            && path.try_exists()?
        {
            ensure!(
                path.canonicalize()? != graph.canonicalize()?,
                "Выберите файл, отличный от файла графика"
            );
        }
        replot::save_png(&path, self.table_path(), bytes)
            .with_context(|| format!("Не удалось сохранить {}", path.display()))?;
        Ok(Some(path))
    }
}

fn filename(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

pub(crate) fn range_text(
    range: Option<[f64; 2]>,
    format: ValueFormat,
) -> Result<Option<[String; 2]>> {
    range
        .map(|[a, b]| Ok([format.text(a, 0.)?, format.text(b, 0.)?]))
        .transpose()
}
