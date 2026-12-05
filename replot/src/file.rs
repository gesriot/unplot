use crate::{Chart, ChartError, Table, TableError, read_table};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    fs,
    io::{self, Write},
    path::{Component, Path, PathBuf},
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum GraphError {
    #[error("{0}")]
    Format(&'static str),
    #[error("Не удалось прочитать или записать файл «{path}»: {source}")]
    File { path: PathBuf, source: io::Error },
    #[error("Некорректный JSON файла графика (строка {}, столбец {})", .0.line(), .0.column())]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Chart(#[from] ChartError),
    #[error(transparent)]
    Table(#[from] TableError),
}

fn at(path: &Path, source: io::Error) -> GraphError {
    GraphError::File {
        path: path.into(),
        source,
    }
}

pub fn is_graph_file(path: &Path) -> bool {
    path.file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|s| s.to_ascii_lowercase().ends_with(".replot.json"))
}

/// Shown for JSON that is not a graph file: most likely an unplot project.
pub const NOT_A_TABLE: &str = "Replot открывает таблицы CSV и TSV и файлы графика .replot.json. \
Если это проект Unplot, откройте его в Unplot и нажмите «Построить график».";

/// Unplot projects are JSON too, but Replot reads only the tables made from them.
pub fn is_foreign_json(path: &Path) -> bool {
    !is_graph_file(path)
        && path
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
}

#[derive(Serialize, Deserialize)]
pub struct GraphFile {
    format: u32,
    table: PathBuf,
    pub chart: Chart,
}

pub enum TableSource {
    File(PathBuf),
    Text(String),
}

impl GraphFile {
    pub fn read(path: &Path) -> Result<Self, GraphError> {
        let file: Self = serde_json::from_slice(&fs::read(path).map_err(|e| at(path, e))?)?;
        if file.format != 1 {
            return Err(GraphError::Format("Неизвестная версия файла графика"));
        }
        if file.table.as_os_str().is_empty()
            || file
                .table
                .components()
                .any(|p| matches!(p, Component::Prefix(_) | Component::RootDir))
        {
            return Err(GraphError::Format("Нужен относительный путь к таблице"));
        }
        file.chart.validate()?;
        Ok(file)
    }

    pub fn table_path(&self, graph: &Path) -> PathBuf {
        graph.with_file_name(&self.table)
    }

    pub fn open_table(&self, graph: &Path) -> Result<Table, GraphError> {
        let path = self.table_path(graph);
        let table = read_table(&fs::read_to_string(&path).map_err(|e| at(&path, e))?)?;
        self.chart.validate_for(&table)?;
        Ok(table)
    }

    /// The graph is published last, after its table is available at a permanent path.
    pub fn save(path: &Path, source: &TableSource, chart: &Chart) -> Result<PathBuf, GraphError> {
        chart.validate()?;
        if !is_graph_file(path) {
            return Err(GraphError::Format(
                "Имя файла должно оканчиваться на .replot.json",
            ));
        }
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let dir = dir.canonicalize().map_err(|e| at(dir, e))?;
        let table = match source {
            TableSource::File(p) => p.canonicalize().map_err(|e| at(p, e))?,
            TableSource::Text(_) => dir.join(
                path.with_extension("")
                    .with_extension("csv")
                    .file_name()
                    .ok_or(GraphError::Format("Укажите имя графика"))?,
            ),
        };
        if path.try_exists().map_err(|e| at(path, e))?
            && path.canonicalize().map_err(|e| at(path, e))? == table
        {
            return Err(GraphError::Format("Файл графика совпадает с таблицей"));
        }
        let rel = dir
            .ancestors()
            .enumerate()
            .find_map(|(up, parent)| {
                let rest = table.strip_prefix(parent).ok()?;
                let parts: Vec<_> = std::iter::repeat_n(OsStr::new(".."), up)
                    .chain(rest.iter())
                    .collect();
                Some(PathBuf::from(parts.join(OsStr::new("/"))))
            })
            .ok_or(GraphError::Format(
                "Таблица на другом диске. Сохраните график на диске с таблицей.",
            ))?;
        let json = serde_json::to_vec_pretty(&Self {
            format: 1,
            table: rel,
            chart: chart.clone(),
        })?;
        let mut tmp = tempfile::NamedTempFile::new_in(&dir).map_err(|e| at(path, e))?;
        tmp.write_all(&json).map_err(|e| at(path, e))?;
        if let TableSource::Text(text) = source {
            let mut csv = tempfile::NamedTempFile::new_in(&dir).map_err(|e| at(&table, e))?;
            csv.write_all(text.as_bytes()).map_err(|e| at(&table, e))?;
            if let Err(e) = csv.persist_noclobber(&table) {
                if e.error.kind() != io::ErrorKind::AlreadyExists {
                    return Err(at(&table, e.error));
                }
                if fs::read(&table).map_err(|e| at(&table, e))? != text.as_bytes() {
                    return Err(GraphError::Format(
                        "Рядом уже есть другая таблица с таким именем. Выберите другое имя графика.",
                    ));
                }
            }
        }
        tmp.persist(path).map_err(|e| at(path, e.error))?;
        Ok(table)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unplot_projects_are_not_read_as_tables() {
        assert!(is_foreign_json(Path::new("график.unplot.json")));
        assert!(is_foreign_json(Path::new("graph.JSON")));
        assert!(!is_foreign_json(Path::new("график.replot.json")));
        assert!(!is_foreign_json(Path::new("таблица.csv")));
    }
    use anyhow::Result;
    use serde_json::{Value, json};

    const DATA: &str = "\u{feff}Значение X\tЗначение Y\r\n1\t2,5\r\n2\t4\r\n";

    #[test]
    fn moved_tree_and_unknown_fields() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("before");
        let dir = root.join("graphs");
        fs::create_dir_all(&dir)?;
        let table = root.join("данные.tsv");
        fs::write(&table, DATA)?;
        let graph = dir.join("опыт.replot.json");
        let chart = Chart {
            title: "Данные".into(),
            x_range: Some([1., 2.]),
            ..Chart::slide()
        };
        GraphFile::save(&graph, &TableSource::File(table), &chart)?;
        let mut value: Value = serde_json::from_slice(&fs::read(&graph)?)?;
        assert_eq!(value["table"], "../данные.tsv");
        value["extra"] = json!(true);
        value["chart"]["extra"] = json!("вперёд");
        fs::write(&graph, serde_json::to_vec(&value)?)?;
        let moved = temp.path().join("after");
        fs::rename(root, &moved)?;
        let path = moved.join("graphs/опыт.replot.json");
        let g = GraphFile::read(&path)?;
        assert_eq!(
            serde_json::to_value(g.chart.clone())?,
            serde_json::to_value(chart)?
        );
        assert_eq!(g.open_table(&path)?.bounds(), [[1., 2.], [2.5, 4.]]);
        Ok(())
    }

    #[test]
    fn sidecar_preserves_bytes_and_unrelated_files() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("опыт.1.replot.json");
        let csv = temp.path().join("опыт.1.csv");
        let source = TableSource::Text(DATA.into());
        let chart = Chart::default();
        fs::write(&csv, "занято")?;
        assert!(GraphFile::save(&path, &source, &chart).is_err());
        assert!(!path.exists());
        assert_eq!(fs::read_to_string(&csv)?, "занято");
        fs::remove_file(&csv)?;
        GraphFile::save(&path, &source, &chart)?;
        assert_eq!(fs::read(&csv)?, DATA.as_bytes());
        assert_eq!(GraphFile::read(&path)?.table, Path::new("опыт.1.csv"));
        GraphFile::save(&path, &source, &Chart::slide())?;
        Ok(())
    }

    #[test]
    fn malformed_and_incompatible_graphs_are_rejected() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("test.replot.json");
        for data in [
            "{",
            "{}",
            r#"{"format":2,"table":"x","chart":{}}"#,
            r#"{"format":1,"table":"/absolute","chart":{}}"#,
            r#"{"format":1,"table":"x","chart":{"dpi":0}}"#,
        ] {
            fs::write(&path, data)?;
            assert!(GraphFile::read(&path).is_err());
        }
        fs::write(
            &path,
            r#"{"format":1,"table":"x","chart":{"time_x":"minutes"}}"#,
        )?;
        let file = GraphFile::read(&path)?;
        assert!(file.open_table(&path).is_err());
        fs::write(temp.path().join("x"), DATA)?;
        assert!(file.open_table(&path).is_err());
        Ok(())
    }
}
