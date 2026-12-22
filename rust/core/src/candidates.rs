use crate::selection::{Conflict, parse_date, suggest};
use crate::teardown::Resolved;
use crate::xml::{Fingerprint, attr, child, elements, text, with_source};
use anyhow::{Result, ensure};
use rayon::prelude::*;
use roxmltree::Node;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Serialize)]
pub struct TestResult {
    pub name: String,
    pub status: String,
    pub failure_reason: String,
    pub duration_seconds: Option<f64>,
}
#[derive(Debug, Serialize)]
pub struct Candidate {
    pub candidate_id: String,
    pub file_path: PathBuf,
    pub file_name: String,
    pub suite_id: Option<String>,
    pub suite_name: String,
    pub suite_path_parts: Vec<String>,
    pub suite_path: String,
    pub status: String,
    pub suite_starttime: Option<String>,
    pub suite_endtime: Option<String>,
    pub test_endtime: Option<String>,
    pub file_mtime: f64,
    pub robot_source: Option<String>,
    pub test_names: Vec<String>,
    pub failure_reasons: Vec<String>,
    pub test_results: Vec<TestResult>,
    #[serde(skip)]
    pub(crate) occurrence: usize,
    #[serde(skip)]
    pub(crate) digest: Fingerprint,
}
#[derive(Debug, Serialize)]
pub struct Issue {
    pub file_path: PathBuf,
    pub stage: &'static str,
    pub message: String,
    pub recoverable: bool,
}
#[derive(Default, Debug, Serialize)]
pub struct Batch {
    pub candidates: Vec<Candidate>,
    pub successful_file_paths: Vec<PathBuf>,
    pub parsed_file_count: usize,
    pub failed_file_count: usize,
    pub issues: Vec<Issue>,
    pub conflicts: Vec<Conflict>,
    pub selected_ids: Vec<String>,
    #[serde(skip)]
    pub input_paths: Vec<PathBuf>,
}

impl Batch {
    pub fn recommended(&self) -> Vec<usize> {
        let ids: HashSet<_> = self.selected_ids.iter().collect();
        self.candidates
            .iter()
            .enumerate()
            .filter(|(_, c)| ids.contains(&c.candidate_id))
            .map(|(i, _)| i)
            .collect()
    }

    pub(crate) fn selection(&self, indices: &[usize]) -> Result<Vec<&Candidate>> {
        ensure!(!indices.is_empty(), "请至少勾选一个有效的测试套件。");
        indices
            .iter()
            .map(|&i| {
                self.candidates
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("勾选项已失效，请重新加载 XML 文件。"))
            })
            .collect()
    }
}

pub(crate) fn suite_name<'a>(n: Node<'a, '_>) -> &'a str {
    match attr(n, "name")
        .trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
    {
        "" => "<unnamed-suite>",
        s => s,
    }
}
fn normalized(s: &str) -> String {
    match s.trim().to_ascii_uppercase().as_str() {
        "PASS" => "PASS",
        "FAIL" => "FAIL",
        "SKIP" => "SKIP",
        _ => "UNKNOWN",
    }
    .into()
}
fn present(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_owned())
}

fn mtime(time: SystemTime) -> f64 {
    let nanos = match time.duration_since(UNIX_EPOCH) {
        Ok(t) => t.as_nanos() as i128,
        Err(e) => -(e.duration().as_nanos() as i128),
    };
    let seconds = nanos.div_euclid(1_000_000_000) as f64;
    let sub = nanos.rem_euclid(1_000_000_000) as f64;
    seconds + if cfg!(windows) { sub * 1e-9 } else { sub / 1e9 }
}

struct Scan<'a> {
    path: &'a Path,
    mtime: f64,
    digest: Fingerprint,
    resolved: Resolved,
    occurrences: HashMap<Vec<String>, usize>,
    candidates: Vec<Candidate>,
}
impl Scan<'_> {
    fn walk(&mut self, root: Node<'_, '_>, parts: &mut Vec<String>, source: &str) -> Result<()> {
        ensure!(parts.len() <= 512, "XML 套件嵌套超过 512 层");
        for n in elements(root).filter(|n| n.has_tag_name("suite")) {
            parts.push(suite_name(n).into());
            let inherited = match attr(n, "source").trim() {
                "" => source,
                local => local,
            };
            if child(n, "test").is_some() {
                self.candidate(n, parts, inherited);
            }
            self.walk(n, parts, inherited)?;
            parts.pop();
        }
        Ok(())
    }
    fn candidate(&mut self, n: Node<'_, '_>, parts: &[String], source: &str) {
        let mut test_results = Vec::new();
        let mut failure_reasons = Vec::new();
        let mut latest = None;
        for test in elements(n).filter(|n| n.has_tag_name("test")) {
            let name = match attr(test, "name").trim() {
                "" => "<unnamed-test>",
                s => s,
            }
            .to_owned();
            let s = child(test, "status");
            let field = |key: &str| s.map(|s| attr(s, key).trim()).unwrap_or_default();
            let start = parse_date(field("starttime"));
            let end = field("endtime");
            let finish = parse_date(end);
            if !end.is_empty() {
                latest = latest.max(Some((finish, end)));
            }
            let duration_seconds = start
                .zip(finish)
                .filter(|(a, b)| a <= b)
                .and_then(|(a, b)| (b - a).num_microseconds())
                .map(|us| us as f64 / 1e6);
            let applied = self.resolved.tests.get(&test.id());
            let status = normalized(
                applied
                    .map(|v| v.0.as_str())
                    .unwrap_or_else(|| field("status")),
            );
            let mut failure_reason = String::new();
            if status == "FAIL" {
                let message = applied
                    .map(|v| v.1.clone())
                    .unwrap_or_else(|| s.map(text).unwrap_or_default());
                failure_reason = match message.trim() {
                    "" => "未提供失败消息",
                    v => v,
                }
                .to_owned();
                failure_reasons.push(format!("{name}：{failure_reason}"));
            }
            test_results.push(TestResult {
                name,
                status,
                failure_reason,
                duration_seconds,
            });
        }
        let s = child(n, "status");
        let field = |key: &str| s.map(|s| attr(s, key).trim()).unwrap_or_default();
        let status = normalized(
            self.resolved
                .suites
                .get(&n.id())
                .copied()
                .unwrap_or_else(|| field("status")),
        );
        if status == "FAIL" && field("status").eq_ignore_ascii_case("FAIL") {
            let msg = s.map(text).unwrap_or_default();
            if !msg.trim().is_empty() {
                failure_reasons.push(format!("套件：{}", msg.trim()));
            }
        }
        let suite_id = present(attr(n, "id"));
        let key = suite_id.clone().unwrap_or_else(|| parts.join("."));
        let position = self.occurrences.entry(parts.to_vec()).or_default();
        self.candidates.push(Candidate {
            candidate_id: format!(
                "{}::{key}::{}",
                self.path.display(),
                self.candidates.len() + 1
            ),
            file_name: self
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            file_path: self.path.to_owned(),
            suite_id,
            suite_name: suite_name(n).into(),
            suite_path: parts.join(" / "),
            suite_path_parts: parts.to_vec(),
            status,
            suite_starttime: present(field("starttime")),
            suite_endtime: present(field("endtime")),
            test_endtime: latest.map(|(_, s)| s.to_owned()),
            robot_source: present(source),
            test_names: test_results.iter().map(|t| t.name.clone()).collect(),
            failure_reasons,
            test_results,
            file_mtime: self.mtime,
            occurrence: *position,
            digest: self.digest,
        });
        *position += 1;
    }
}
fn scan(path: &Path) -> Result<(Vec<Candidate>, Option<String>)> {
    let mtime = mtime(path.metadata()?.modified()?);
    let visit = |root: Node<'_, '_>, digest, warning| {
        let mut scan = Scan {
            path,
            mtime,
            digest,
            resolved: Resolved::for_root(root)?,
            occurrences: HashMap::new(),
            candidates: Vec::new(),
        };
        scan.walk(root, &mut Vec::new(), "")?;
        Ok((scan.candidates, warning))
    };
    if let Ok((compact, digest)) = crate::scan::metadata(path) {
        let doc = roxmltree::Document::parse(&compact)?;
        crate::xml::schema(doc.root_element(), true)?;
        return visit(doc.root_element(), digest, None);
    }
    // The fallback owns the complete second read and its digest. A bad
    // stream can never result in a partially successful candidate batch.
    with_source(path, None, true, visit)
}

/// Preserve file/Robot order regardless of worker completion order. Failures
/// remain in input_paths so a later export cannot replace a rejected source.
pub fn load(paths: &[PathBuf], workers: usize) -> Result<Batch> {
    let mut seen = HashSet::new();
    let mut batch = Batch::default();
    for path in paths {
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("xml"))
            || !path.is_file()
        {
            continue;
        }
        let path = std::path::absolute(path)?;
        if seen.insert(path.clone()) {
            batch.input_paths.push(path);
        }
    }
    let results = if batch.input_paths.len() <= 1 || workers == 1 {
        batch
            .input_paths
            .iter()
            .map(|path| scan(path))
            .collect::<Vec<_>>()
    } else {
        let parallelism = if workers == 0 {
            std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1).max(1))
        } else {
            workers
        };
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(parallelism.min(batch.input_paths.len()))
            .stack_size(8 << 20)
            .build()?;
        pool.install(|| {
            batch
                .input_paths
                .par_iter()
                .map(|path| scan(path))
                .collect()
        })
    };
    for (file, result) in batch.input_paths.iter().zip(results) {
        let (stage, message) = match result {
            Ok((mut candidates, warning)) => {
                batch.candidates.append(&mut candidates);
                batch.successful_file_paths.push(file.clone());
                batch.parsed_file_count += 1;
                let Some(message) = warning else { continue };
                ("repair", message)
            }
            Err(error) => {
                batch.failed_file_count += 1;
                ("parse", format!("{error:#}"))
            }
        };
        batch.issues.push(Issue {
            file_path: file.clone(),
            stage,
            message,
            recoverable: true,
        });
    }
    (batch.selected_ids, batch.conflicts) = suggest(&batch.candidates);
    Ok(batch)
}
