use crate::{
    Batch, Destination,
    merge::write_merged,
    publish::{Slot, atomic, has_parts, occupied, protect},
    report::{self, Options},
    selection::write_csv,
};
use anyhow::{Result, ensure};
use serde::Serialize;
use std::{
    collections::HashSet,
    fs,
    io::BufWriter,
    path::{Path, PathBuf},
};

#[derive(Debug, Serialize)]
pub struct MergeResult {
    pub merged_xml_path: PathBuf,
    pub log_path: PathBuf,
    pub report_path: PathBuf,
    pub conflict_report_path: PathBuf,
    pub selected_count: usize,
    pub candidate_count: usize,
}
fn stamp() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}

impl Batch {
    pub fn export_single<'a>(
        &self,
        index: usize,
        target: impl Into<Destination<'a>>,
    ) -> Result<PathBuf> {
        let selected = self.selection(&[index])?;
        atomic(target.into(), &self.input_paths, |file| {
            write_merged(&selected, BufWriter::new(file))
        })
    }

    pub fn export_selected<'a>(
        &self,
        indices: &[usize],
        dir: impl Into<Destination<'a>>,
    ) -> Result<PathBuf> {
        let requested: HashSet<_> = indices.iter().copied().collect();
        ensure!(
            requested.iter().all(|&i| i < self.candidates.len()),
            "选中的记录已失效，请重新加载 XML 文件。"
        );
        let selected: Vec<_> = self
            .candidates
            .iter()
            .enumerate()
            .filter(|(i, _)| requested.contains(i))
            .map(|(_, c)| c)
            .collect();
        let mut slot = Slot::reserve(dir.into(), &stamp(), |dir, key| {
            Ok(occupied(&dir.join(format!("merged-{key}.xml"))))
        })?;
        let name = format!("merged-{}.xml", slot.key);
        let path = slot.dir.join(&name);
        write_merged(
            &selected,
            BufWriter::new(fs::File::create(slot.output(&name)?)?),
        )?;
        slot.publish(self)?;
        Ok(path)
    }

    pub fn merge<'a>(
        &self,
        indices: &[usize],
        dir: impl Into<Destination<'a>>,
        options: &Options,
    ) -> Result<MergeResult> {
        let selected = self.selection(indices)?;
        let mut slot = Slot::reserve(dir.into(), &stamp(), |dir, key| {
            for name in [
                format!("merged-{key}.xml"),
                format!("log-{key}.html"),
                format!("report-{key}.html"),
                format!("conflict_report-{key}.csv"),
            ] {
                if occupied(&dir.join(name)) {
                    return Ok(true);
                }
            }
            Ok(options.split_log && has_parts(dir, &format!("log-{key}"), &self.input_paths)?)
        })?;
        let key = &slot.key;
        let xml = format!("merged-{key}.xml");
        let csv = format!("conflict_report-{key}.csv");
        let log = format!("log-{key}.html");
        let report = format!("report-{key}.html");
        let input = slot.output(&xml)?;
        write_merged(&selected, BufWriter::new(fs::File::create(&input)?))?;
        write_csv(
            BufWriter::new(fs::File::create(slot.output(&csv)?)?),
            self,
            &selected,
        )?;
        let result = MergeResult {
            merged_xml_path: slot.dir.join(xml),
            log_path: slot.dir.join(log),
            report_path: slot.dir.join(report),
            conflict_report_path: slot.dir.join(csv),
            selected_count: selected.len(),
            candidate_count: self.candidates.len(),
        };
        stage_pages(
            &mut slot,
            &input,
            Some(&result.log_path),
            Some(&result.report_path),
            options,
        )?;
        slot.publish(self)?;
        Ok(result)
    }

    pub fn preview<'a>(
        &self,
        index: usize,
        dir: impl Into<Destination<'a>>,
        options: &Options,
    ) -> Result<PathBuf> {
        let selected = self.selection(&[index])?;
        let mut slot = Slot::reserve(dir.into(), "single-log", |dir, key| {
            let path = dir.join(format!("{key}.html"));
            protect(&path, &self.input_paths)?;
            Ok(occupied(&path) || (options.split_log && has_parts(dir, key, &self.input_paths)?))
        })?;
        let path = slot.dir.join(format!("{}.html", slot.key));
        let input = slot.stage.path().join(".single-log-input.xml");
        write_merged(&selected, BufWriter::new(fs::File::create(&input)?))?;
        let mut options = options.clone();
        options.report_title.clear();
        options.report_background.clear();
        options.suite_stat_level = -1;
        stage_pages(&mut slot, &input, Some(&path), None, &options)?;
        fs::remove_file(input)?;
        slot.publish(self)?;
        Ok(path)
    }
}

fn stage_pages(
    slot: &mut Slot<'_>,
    input: &Path,
    log: Option<&Path>,
    report: Option<&Path>,
    options: &Options,
) -> Result<()> {
    // The links must be relative to their final output directory, even
    // though all files are privately staged until every operation succeeds.
    for (path, bytes) in report::generate(input, log, report, options)?.files {
        fs::write(slot.output(path.file_name().unwrap())?, bytes)?;
    }
    Ok(())
}
