use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Instant,
};
use unplot::{Calibration, ExportOptions, Output, OutputMode, Project, RgbImage, export_table};

use crate::document::Document;

pub(crate) struct Job {
    pub(crate) image: Arc<RgbImage>,
    pub(crate) project: Project,
    pub(crate) erased: Arc<Mutex<Option<Erased>>>,
}

pub(crate) struct Erased {
    area: [[f64; 2]; 4],
    strokes: Vec<unplot::EraseStroke>,
    image: Arc<RgbImage>,
}

pub(crate) struct ResultView {
    calibration: Calibration,
    output: Output,
    background: [f64; 3],
    image: Arc<RgbImage>,
    overlay: Value,
    mask: unplot::MaskRuns,
    lattice: unplot::Frame,
}

impl Job {
    pub(crate) fn run(self) -> Result<Box<ResultView>> {
        let start = Instant::now();
        let (c, area, settings) = self.project.resolve(&self.image)?;
        let image = {
            let mut cache = self
                .erased
                .lock()
                .map_err(|_| anyhow::anyhow!("Не удалось получить копию изображения"))?;
            if self.project.erase.is_empty() {
                *cache = None;
                self.image
            } else if let Some(entry) = cache.as_ref()
                && entry.area == area
                && entry.strokes == self.project.erase
            {
                entry.image.clone()
            } else {
                let image = Arc::new(unplot::erase_strokes(
                    &self.image,
                    &area,
                    &self.project.erase,
                )?);
                *cache = Some(Erased {
                    area,
                    strokes: self.project.erase,
                    image: image.clone(),
                });
                image
            }
        };
        let trace = settings.trace(&image, &c.frame, &area)?;
        let output = settings.output(&trace, &c.frame)?;
        let q = trace.quality;
        let mode = match output.mode {
            OutputMode::Steps => "steps",
            OutputMode::Simplified(_) => "simplified",
            OutputMode::Envelope => "envelope",
            OutputMode::Columns => "columns",
            _ => anyhow::bail!("Неизвестный вид результата"),
        };
        let ms = start.elapsed().as_secs_f64() * 1000.;
        // Project reconstructed edges onto the same abscissa as the displayed curves.
        let frame = output.column_frame.unwrap_or(c.frame);
        let origin = frame.to_pixel([0., 0.]);
        let x = frame.to_pixel([1., 0.]);
        let axis = [x[0] - origin[0], x[1] - origin[1]];
        let mut fills = Vec::new();
        let mut verticals = Vec::new();
        for &[p, q] in &trace.filled {
            let [a, b] = [p, q].map(|v| frame.to_axes(v)[0]);
            if (a - b).abs() < 1e-8 {
                let [u, v] =
                    [p, q].map(|v| (v[1] - origin[1]) * axis[0] - (v[0] - origin[0]) * axis[1]);
                verticals.push([a, u.min(v), u.max(v)]);
            } else {
                fills.push([a.min(b), a.max(b)]);
            }
        }
        fills.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
        let mut spans = Vec::<[f64; 2]>::new();
        for [a, b] in fills {
            if let Some(last) = spans.last_mut()
                && a <= last[1] + 1e-8
            {
                last[1] = last[1].max(b);
            } else {
                spans.push([a, b]);
            }
        }
        let count = if output.mode == OutputMode::Steps {
            output.levels.len()
        } else {
            output.parts.iter().map(Vec::len).sum()
        };
        let overlay = json!({
            "parts":output.parts, "spans":spans, "origin":origin, "axis":axis, "verticals":verticals,
            "mode":mode, "color":trace.line_color, "width":trace.width, "count":count,
            "coverage":q.coverage * 100., "hit":q.hit * 100., "partCount":q.parts, "fills":q.fills,
            "clipped":q.clipped, "doubtful":q.doubtful(), "ms":ms
        });
        Ok(Box::new(ResultView {
            calibration: c,
            output,
            background: trace.background,
            image,
            mask: trace.mask,
            lattice: trace.lattice,
            overlay,
        }))
    }
}

impl ResultView {
    pub(crate) fn mask(&self, revision: u64, missed: bool) -> Value {
        let basis = [[0., 0.], [1., 0.], [0., 1.]].map(|p| self.lattice.to_pixel(p));
        let runs = if missed {
            &self.mask.missed
        } else {
            &self.mask.ink
        };
        json!({"maskRevision":revision, "missed":missed, "basis":basis, "runs":runs})
    }

    pub(crate) fn table(&self, options: ExportOptions) -> Result<String> {
        Ok(export_table(&self.output, &self.calibration, options)?)
    }

    pub(crate) fn export(
        &self,
        doc: &Document,
        options: ExportOptions,
    ) -> Result<Option<&'static str>> {
        let table = self.table(options)?;
        if options.tsv {
            arboard::Clipboard::new()
                .context("Не удалось открыть буфер обмена")?
                .set_text(table)
                .context("Не удалось скопировать таблицу")?;
            return Ok(Some("Таблица скопирована"));
        }
        let image = doc.image.as_deref().unwrap_or(Path::new("График.png"));
        let mut dialog = rfd::FileDialog::new()
            .set_title("Сохранить таблицу")
            .add_filter("Таблица CSV", &["csv"])
            .set_file_name(crate::document::name(&image.with_extension("csv")));
        if let Some(dir) = doc
            .file
            .as_deref()
            .or(doc.image.as_deref())
            .and_then(Path::parent)
        {
            dialog = dialog.set_directory(dir);
        }
        let Some(path) = dialog.save_file() else {
            return Ok(None);
        };
        if path
            .try_exists()
            .context("Не удалось проверить путь к таблице")?
        {
            let dest = path
                .canonicalize()
                .context("Не удалось определить путь к таблице")?;
            for src in [&doc.file, &doc.image].into_iter().flatten() {
                if src
                    .try_exists()
                    .context("Не удалось проверить путь к исходному файлу")?
                {
                    ensure!(
                        src.canonicalize()
                            .context("Не удалось определить путь к исходному файлу")?
                            != dest,
                        "Выберите файл, отличный от проекта и картинки"
                    );
                }
            }
        }
        unplot::save_text(&path, &table)?;
        Ok(Some("Таблица сохранена"))
    }
}

// Only the event loop owns this queue. A worker returns its revision on completion.
#[derive(Default)]
pub(crate) struct Queue {
    pub(crate) revision: u64,
    running: bool,
    pending: Option<Job>,
    pub(crate) ready: Option<Box<ResultView>>,
    pub(crate) sample: Option<(Arc<RgbImage>, [f64; 3])>,
}

impl Queue {
    pub(crate) fn replace(&mut self, revision: u64, job: Option<Job>) -> Option<(u64, Job)> {
        if revision < self.revision {
            return None;
        }
        self.revision = revision;
        self.ready = None;
        self.pending = job;
        self.take_next()
    }

    fn take_next(&mut self) -> Option<(u64, Job)> {
        if self.running {
            return None;
        }
        let job = self.pending.take()?;
        self.running = true;
        Some((self.revision, job))
    }

    pub(crate) fn finish(
        &mut self,
        revision: u64,
        result: Result<Box<ResultView>>,
    ) -> (Option<Value>, Option<(u64, Job)>) {
        self.running = false;
        let message = (revision == self.revision).then(|| match result {
            Ok(mut view) => {
                self.sample = Some((view.image.clone(), view.background));
                let mut message = json!({"traced":revision});
                message["result"] = view.overlay.take();
                self.ready = Some(view);
                message
            }
            Err(e) => json!({"traced":revision, "reason":e.to_string()}),
        });
        (message, self.take_next())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::from_value;

    fn job() -> Result<Job> {
        let mut image = RgbImage::new(48, 32);
        for (x, y, p) in image.enumerate_pixels_mut() {
            p.0 = if y == 10 + x / 12 {
                [18, 64, 160]
            } else {
                [245; 3]
            };
        }
        let project = from_value(json!({
            "format":1, "image":"test.png", "points":[[1,30],[46,30],[1,1]],
            "x":{"values":["0","1"]}, "y":{"values":["-3","8"]}, "preset":"steps"
        }))?;
        Ok(Job {
            erased: Default::default(),
            image: Arc::new(image),
            project,
        })
    }

    #[test]
    fn only_latest_job_runs_after_the_current_one() -> Result<()> {
        let mut q = Queue::default();
        let (first, work) = q.replace(1, Some(job()?)).context("first job")?;
        for i in 2..=10 {
            assert!(q.replace(i, Some(job()?)).is_none());
        }
        let (msg, next) = q.finish(first, work.run());
        assert!(msg.is_none() && q.ready.is_none());
        let (latest, work) = next.context("pending job")?;
        assert_eq!(latest, 10);
        let (msg, next) = q.finish(latest, work.run());
        assert!(next.is_none() && q.ready.is_some());
        assert_eq!(msg.context("latest result")?["traced"], 10);
        let (rev, work) = q.replace(11, Some(job()?)).context("new job")?;
        q.replace(12, Some(job()?));
        q.replace(13, None);
        assert!(q.ready.is_none());
        assert_eq!(q.finish(rev, work.run()).0, None);
        assert!(!q.running && q.pending.is_none());
        Ok(())
    }

    #[test]
    fn erased_raster_is_shared_until_the_search_area_or_strokes_change() -> Result<()> {
        let first = job()?;
        let image = first.image;
        let erased = first.erased;
        let run = |area, points: Vec<[f64; 2]>, width| -> Result<_> {
            let mut project = job()?.project;
            project.area = area;
            if !points.is_empty() {
                project
                    .erase
                    .push(unplot::EraseStroke { radius: 3., points });
            }
            project.settings.insert("line_width".into(), json!(width));
            Job {
                image: image.clone(),
                erased: erased.clone(),
                project,
            }
            .run()
        };
        let stroke = vec![[25., 12.]];
        let a = run(None, stroke.clone(), 1.)?;
        let b = run(None, stroke.clone(), 2.)?;
        assert!(Arc::ptr_eq(&a.image, &b.image));
        let area = Some([[2., 1.], [44., 1.], [44., 27.], [2., 27.]]);
        let c = run(area, stroke, 2.)?;
        assert!(!Arc::ptr_eq(&b.image, &c.image));
        let d = run(area, vec![[28., 12.]], 2.)?;
        assert!(!Arc::ptr_eq(&c.image, &d.image));
        assert!(Arc::ptr_eq(&run(area, vec![], 2.)?.image, &image));
        Ok(())
    }

    #[test]
    fn window_exports_the_core_output_with_all_separator_options() -> Result<()> {
        let mut job = job()?;
        job.project.erase.push(unplot::EraseStroke {
            radius: 2.,
            points: vec![[18., 11.5], [30., 12.5]],
        });
        job.project.settings.insert("max_gap_px".into(), json!(0));
        let (c, area, s) = job.project.resolve(&job.image)?;
        let clean = unplot::erase_strokes(&job.image, &area, &job.project.erase)?;
        let traced = s.trace(&clean, &c.frame, &area)?;
        let out = s.output(&traced, &c.frame)?;
        let view = job.run()?;
        assert!(!view.output.parts.is_empty());
        for tsv in [true, false] {
            for decimal_comma in [true, false] {
                for steps_table in [true, false] {
                    let options = ExportOptions {
                        tsv,
                        decimal_comma,
                        steps_table,
                    };
                    assert_eq!(view.table(options)?, export_table(&out, &c, options)?);
                }
            }
        }
        Ok(())
    }
}
