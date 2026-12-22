//! Exercise the packaged application through the real window and job queue.
//! Smoke mode never reads/writes desktop preferences or opens a browser.
use crate::{
    Desk,
    jobs::{Done, Job},
    review::Row,
};
use anyhow::{Context as _, Result, ensure};
use gpui_kit::*;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use xml_merge_core::fingerprint;

pub struct Smoke {
    pub dir: PathBuf,
    input: PathBuf,
    original: [u8; 32],
    success: Arc<AtomicBool>,
    report: Value,
    first: usize,
}
impl Smoke {
    pub fn new(input: &Path, output: &Path, success: Arc<AtomicBool>) -> Result<Self> {
        let dir = std::path::absolute(output)?;
        fs::create_dir_all(&dir)?;
        for name in [
            "single-suite.xml",
            "selected-tests.xlsx",
            "smoke-results.json",
        ] {
            ensure!(!dir.join(name).try_exists()?, "冒烟测试目录已有 {name}");
        }
        let input = std::path::absolute(input)?;
        let original = fingerprint(&input)?;
        let digest = original
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let report = json!({"success":false,"input":input,"input_sha256":digest,"runtime":"Rust / GPUI Kit","error":""});
        Ok(Self {
            dir,
            input,
            original,
            success,
            report,
            first: 0,
        })
    }
    fn finish(&mut self) -> Result<()> {
        self.report["source_unchanged"] = json!(fingerprint(&self.input)? == self.original);
        ensure!(self.report["source_unchanged"] == true, "输入文件发生变化");
        self.report["success"] = json!(true);
        self.record()?;
        self.success.store(true, Ordering::SeqCst);
        Ok(())
    }
    fn record(&self) -> Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(&self.dir)?;
        serde_json::to_writer_pretty(&mut file, &self.report)?;
        file.persist_noclobber(self.dir.join("smoke-results.json"))?;
        println!("{}", self.report);
        Ok(())
    }
    pub fn fail(&mut self, message: String) {
        eprintln!("{message}");
        self.report["success"] = json!(false);
        self.report["error"] = json!(message);
        let _ = self.record();
    }
}
impl Desk {
    pub fn smoke_loaded(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.data(cx).selected();
        let result = (|| -> Result<()> {
            let first = *ids.first().context("没有可合并的套件")?;
            let size = self.data(cx).batch.candidates.len();
            self.set_tree(true, cx);
            ensure!(
                self.data(cx)
                    .rows
                    .iter()
                    .any(|r| matches!(r, Row::Group(_))),
                "树视图未加载"
            );
            self.update(cx, |r| {
                r.filters.checked = true;
                r.check_row(Row::Candidate(first), false);
            });
            ensure!(
                !self.data(cx).filtered.contains(&first),
                "取消勾选后筛选结果未刷新"
            );
            self.set_tree(false, cx);
            self.set_tree(true, cx);
            self.update(cx, |r| {
                r.filters.checked = false;
                r.restore();
            });
            self.update(cx, |r| r.expand(false));
            self.update(cx, |r| r.expand(true));
            self.set_tree(false, cx);
            ensure!(
                self.data(cx).rows.len() == size && ids == self.data(cx).selected(),
                "视图切换改变了勾选项"
            );
            let smoke = self.smoke.as_mut().unwrap();
            smoke.first = first;
            smoke.report["candidate_count"] = json!(size);
            smoke.report["selected_count"] = json!(ids.len());
            smoke.report["views"] = json!(["tree", "flat"]);
            Ok(())
        })();
        if let Err(e) = result {
            self.error(e.to_string(), window, cx);
            return;
        }
        self.merge(window, cx);
    }
    pub fn smoke_next(&mut self, done: Done, window: &mut Window, cx: &mut Context<Self>) {
        let indices = self.data(cx).selected();
        let smoke = self.smoke.as_mut().unwrap();
        let job = match done {
            Done::Merged(files) => {
                smoke.report["merged_xml"] = json!(files.merged_xml_path);
                smoke.report["log"] = json!(files.log_path);
                smoke.report["report"] = json!(files.report_path);
                smoke.report["conflict_csv"] = json!(files.conflict_report_path);
                Job::Excel(indices, smoke.dir.join("selected-tests.xlsx"))
            }
            Done::Excel(result) => {
                smoke.report["excel"] = json!(result.output_path);
                smoke.report["test_count"] = json!(result.test_count);
                Job::Single(smoke.first, smoke.dir.join("single-suite.xml"))
            }
            Done::Exported(path) => {
                smoke.report["single_xml"] = json!(path);
                Job::Preview(smoke.first, smoke.dir.clone(), self.prefs.report_options())
            }
            Done::Preview(path) => {
                smoke.report["single_log"] = json!(path);
                if let Err(e) = smoke.finish() {
                    smoke.fail(e.to_string());
                }
                cx.quit();
                return;
            }
            Done::Loaded(_) => unreachable!(),
        };
        self.start(job, window, cx);
    }
}
