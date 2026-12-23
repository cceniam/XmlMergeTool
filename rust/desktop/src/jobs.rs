use crate::{Desk, review::Review};
use anyhow::{Context as _, Result};
use gpui_kit::*;
use std::path::PathBuf;
use std::sync::Arc;
use xml_merge_core::{Batch, Destination, ExcelResult, MergeResult, Options, OutputWriter};

pub enum Job {
    Load(Vec<PathBuf>, bool),
    Merge(Vec<usize>, PathBuf, Options),
    Excel(Vec<usize>, PathBuf),
    Single(usize, PathBuf),
    Export(Vec<usize>, PathBuf),
    Preview(usize, PathBuf, Options),
}
pub enum Done {
    Loaded(Box<Review>),
    Merged(MergeResult),
    Excel(ExcelResult),
    Exported(PathBuf),
    Preview(PathBuf),
}
impl Job {
    fn label(&self) -> &'static str {
        match self {
            Self::Load(..) => "正在读取 XML 并匹配套件",
            Self::Merge(..) => "正在合并 XML 并生成报告",
            Self::Excel(..) => "正在导出 Excel",
            Self::Single(..) | Self::Export(..) => "正在导出 XML",
            Self::Preview(..) => "正在生成单套件日志",
        }
    }
    fn run(&self, batch: Arc<Batch>, writer: Option<&dyn OutputWriter>) -> Result<Done> {
        let output = |path| Destination { path, writer };
        Ok(match self {
            Job::Load(paths, tree) => Done::Loaded(Box::new(Review::new(
                Arc::new(xml_merge_core::load(paths, 0)?),
                *tree,
            ))),
            Job::Merge(ids, dir, options) => {
                Done::Merged(batch.merge(ids, output(dir), options)?)
            }
            Job::Excel(ids, path) => Done::Excel(batch.excel(ids, output(path))?),
            Job::Single(i, target) => Done::Exported(batch.export_single(*i, output(target))?),
            Job::Export(ids, dir) => Done::Exported(batch.export_selected(ids, output(dir))?),
            Job::Preview(i, dir, options) => {
                Done::Preview(batch.preview(*i, output(dir), options)?)
            }
        })
    }
}
impl Desk {
    pub fn start(&mut self, job: Job, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let label = job.label();
        let batch = self.data(cx).batch.clone();
        let writer = self.writer.clone();
        let (tx, rx) = futures_channel::oneshot::channel();
        // Desktop event dispatch never owns an XML tree or blocks on file I/O.
        // The private worker stack also handles deeply nested Robot keywords.
        let worker = std::thread::Builder::new()
            .name("xml-merge".into())
            .stack_size(32 << 20)
            .spawn(move || {
                let _ = tx.send(job.run(batch, writer.as_deref()));
            });
        if let Err(e) = worker {
            self.error(e.to_string(), window, cx);
            return;
        }
        self.busy = Some(label);
        self.table.update(cx, |t, cx| {
            t.delegate_mut().locked = true;
            cx.notify();
        });
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            // GPUI's deterministic test scheduler rejects cross-thread wakes.
            // Let the real worker finish before registering a test waker.
            #[cfg(test)]
            worker.unwrap().join().expect("XML worker panicked");
            let result = rx.await.context("后台任务意外中止").and_then(|v| v);
            let _ = this.update_in(cx, |desk, window, cx| {
                desk.busy = None;
                desk.table.update(cx, |t, cx| {
                    t.delegate_mut().locked = false;
                    cx.notify();
                });
                if desk.closing {
                    window.remove_window();
                    return;
                }
                match result {
                    #[cfg(windows)]
                    Err(e) if crate::windows_output::cancelled(&e) => {}
                    Err(e) => desk.error(format!("{e:#}"), window, cx),
                    Ok(Done::Loaded(review)) => {
                        desk.replace(*review, window, cx);
                        if desk.smoke.is_some() {
                            desk.smoke_loaded(window, cx);
                        } else if !desk.data(cx).batch.issues.is_empty() {
                            desk.issues(window, cx);
                        }
                    }
                    Ok(done) if desk.smoke.is_some() => desk.smoke_next(done, window, cx),
                    Ok(Done::Preview(path)) => cx.open_with_system(&path),
                    Ok(done) => desk.finished(done, window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
