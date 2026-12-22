use crate::{Batch, Destination, fingerprint, publish::atomic};
use anyhow::{Result, ensure};
use rust_xlsxwriter::{ConditionalFormatFormula, Format, FormatAlign, FormatBorder, Workbook};
use serde::Serialize;
use std::{borrow::Cow, collections::HashSet, path::PathBuf};

#[derive(Debug, Serialize)]
pub struct ExcelResult {
    pub output_path: PathBuf,
    pub selected_suite_count: usize,
    pub test_count: usize,
}

fn cell(value: &str) -> Cow<'_, str> {
    const MARKER: &str = "\n[内容过长，已截断]";
    if value.chars().count() <= 32767 {
        return value.into();
    }
    let mut clipped: String = value.chars().take(32767 - MARKER.chars().count()).collect();
    clipped.push_str(MARKER);
    clipped.into()
}

fn row_formats(fill: u32) -> [Format; 3] {
    let base = Format::new()
        .set_font_name("Microsoft YaHei")
        .set_font_size(10.5)
        .set_font_color(0x1F2937)
        .set_background_color(fill)
        .set_border_bottom(FormatBorder::Thin)
        .set_border_bottom_color(0xD6E2EC);
    let center = base
        .clone()
        .set_align(FormatAlign::Center)
        .set_align(FormatAlign::VerticalCenter);
    [
        base.set_text_wrap()
            .set_align(FormatAlign::Left)
            .set_align(FormatAlign::Top),
        center.clone(),
        center.set_num_format("[h]:mm:ss.000"),
    ]
}
impl Batch {
    pub fn excel<'a>(
        &self,
        indices: &[usize],
        path: impl Into<Destination<'a>>,
    ) -> Result<ExcelResult> {
        let destination = path.into();
        let path = destination.path;
        ensure!(
            path.extension()
                .is_some_and(|v| v.eq_ignore_ascii_case("xlsx")),
            "Excel 导出路径必须使用 .xlsx 扩展名。"
        );
        let chosen: HashSet<_> = self
            .selection(indices)?
            .into_iter()
            .map(|c| &c.candidate_id)
            .collect();
        let mut checked = HashSet::new();
        let mut book = Workbook::new();
        let sheet = book.add_worksheet();
        sheet
            .set_name("测试结果")?
            .set_screen_gridlines(false)
            .set_zoom(90)
            .set_tab_color(0x1F4E78)
            .set_freeze_panes(1, 0)?
            .set_row_height(0, 26)?;
        let header = Format::new()
            .set_bold()
            .set_font_name("Microsoft YaHei")
            .set_font_size(11)
            .set_font_color(0xFFFFFF)
            .set_background_color(0x1F4E78)
            .set_align(FormatAlign::Center)
            .set_align(FormatAlign::VerticalCenter)
            .set_border_bottom(FormatBorder::Medium)
            .set_border_bottom_color(0x163A5C);
        for (i, (title, width)) in [
            ("测试名称", 44),
            ("Robot 文件名", 36),
            ("状态", 12),
            ("耗时", 18),
            ("失败原因", 80),
        ]
        .into_iter()
        .enumerate()
        {
            sheet
                .set_column_width(i as u16, width)?
                .write_string_with_format(0, i as u16, title, &header)?;
        }
        let formats = [row_formats(0xFFFFFF), row_formats(0xEAF2F8)];
        let mut row = 0u32;
        for c in self
            .candidates
            .iter()
            .filter(|c| chosen.contains(&c.candidate_id))
        {
            if checked.insert(&c.file_path) {
                ensure!(
                    fingerprint(&c.file_path)? == c.digest,
                    "源 XML 已变化，请重新加载: {}",
                    c.file_path.display()
                );
            }
            let file = c
                .robot_source
                .as_deref()
                .and_then(|s| s.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&c.file_name);
            for test in &c.test_results {
                let [normal, status, duration] = &formats[(row % 2) as usize];
                row += 1;
                ensure!(row < 1_048_576, "勾选测试数量超过单个 Excel 工作表上限。");
                let name = cell(&test.name);
                let message = cell(&test.failure_reason);
                // Explicit string cells keep names starting with '=' literal.
                sheet
                    .write_string_with_format(row, 0, name.as_ref(), normal)?
                    .write_string_with_format(row, 1, cell(file).as_ref(), normal)?
                    .write_string_with_format(row, 2, &test.status, status)?
                    .write_string_with_format(row, 4, message.as_ref(), normal)?;
                if let Some(d) = test.duration_seconds {
                    sheet.write_number_with_format(row, 3, d / 86400., duration)?;
                } else {
                    sheet.write_blank(row, 3, duration)?;
                }
                let lines = name
                    .chars()
                    .count()
                    .div_ceil(40)
                    .max(message.chars().count().div_ceil(70))
                    .max(name.lines().count())
                    .max(message.lines().count());
                sheet.set_row_height(row, (lines * 18).clamp(22, 90) as u32)?;
            }
        }
        ensure!(row > 0, "勾选套件中没有可导出的测试结果。");
        sheet.autofilter(0, 0, row, 4)?;
        for (status, fill, fg) in [
            ("PASS", 0xDFF5E9, 0x0F7A45),
            ("FAIL", 0xFDE7E7, 0xB42318),
            ("SKIP", 0xFFF2DD, 0x9A5D00),
        ] {
            let color = Format::new()
                .set_bold()
                .set_background_color(fill)
                .set_font_color(fg);
            let cond = ConditionalFormatFormula::new()
                .set_rule(format!("=$C2=\"{status}\"").as_str())
                .set_format(color);
            sheet.add_conditional_format(1, 2, row, 2, &cond)?;
        }
        let output_path = atomic(destination, &self.input_paths, |file| {
            book.save_to_writer(file)?;
            Ok(())
        })?;
        Ok(ExcelResult {
            output_path,
            selected_suite_count: chosen.len(),
            test_count: row as usize,
        })
    }
}
