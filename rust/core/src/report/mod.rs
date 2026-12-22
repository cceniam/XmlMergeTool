use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Options {
    pub level: String,
    pub visible: String,
    pub log_title: String,
    pub report_title: String,
    pub split_log: bool,
    pub remove_keywords: String,
    pub flatten_keywords: String,
    pub report_background: String,
    pub suite_stat_level: i32,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            level: "TRACE".into(),
            visible: "TRACE".into(),
            log_title: String::new(),
            report_title: String::new(),
            split_log: false,
            remove_keywords: String::new(),
            flatten_keywords: String::new(),
            report_background: String::new(),
            suite_stat_level: -1,
        }
    }
}
impl Options {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            matches!(
                self.level.as_str(),
                "TRACE" | "DEBUG" | "INFO" | "WARN" | "NONE"
            ),
            "Invalid --loglevel threshold"
        );
        ensure!(
            matches!(self.visible.as_str(), "TRACE" | "DEBUG" | "INFO" | "WARN")
                || (self.visible == "NONE" && self.level == "NONE"),
            "Invalid --loglevel visible level"
        );
        ensure!(
            matches!(
                self.remove_keywords.trim().to_ascii_uppercase().as_str(),
                "" | "ALL" | "PASSED" | "FOR" | "WHILE" | "WUKS"
            ),
            "Unsupported --removekeywords"
        );
        ensure!(
            matches!(
                self.flatten_keywords.trim().to_ascii_uppercase().as_str(),
                "" | "FOR" | "WHILE" | "ITERATION"
            ),
            "Unsupported --flattenkeywords"
        );
        ensure!(self.suite_stat_level >= -1, "Invalid --suitestatlevel");
        ensure!(
            self.report_background.is_empty()
                || (2..=3).contains(&self.report_background.split(':').count()),
            "Invalid --reportbackground"
        );
        Ok(())
    }
}
mod encode;
mod format;
mod read;

pub use read::Counts;
pub(crate) struct Pages {
    pub files: Vec<(PathBuf, String)>,
    pub counts: Counts,
    pub parse_ms: f64,
}
pub(crate) fn generate(
    input: &Path,
    log: Option<&Path>,
    report: Option<&Path>,
    options: &Options,
) -> Result<Pages> {
    options.validate()?;
    let start = std::time::Instant::now();
    let run = crate::xml::with_source(input, None, false, |root, _, _| {
        read::read(root, options, log.is_some())
    })?;
    let mut pages = Pages {
        files: Vec::new(),
        counts: run.suite.counts,
        parse_ms: start.elapsed().as_secs_f64() * 1000.,
    };
    encode::encode(&run, log, report, options, &mut pages)?;
    Ok(pages)
}

pub fn write(
    input: &Path,
    log: Option<&Path>,
    report: Option<&Path>,
    options: &Options,
) -> Result<(Counts, f64)> {
    let pages = generate(input, log, report, options)?;
    crate::publish::publish_reports(pages.files, input)?;
    Ok((pages.counts, pages.parse_ms))
}
