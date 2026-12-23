use roxmltree::Document;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Barrier},
};
use tempfile::tempdir;
use xml_merge_core::{Options, load, report, time_label};

fn xml(name: &str) -> String {
    format!(
        r#"<robot generator="Robot 6.1.1" schemaversion="4">
        <suite name="根"><suite id="s1" name="suite">
            <test name="{name}"><kw name="K"><msg level="INFO">原始日志</msg>
            <status status="PASS"/></kw><status status="PASS"/></test>
            <status status="PASS"/>
        </suite></suite><errors/></robot>"#
    )
}

#[test]
fn same_length_rerun_fails_every_snapshot_export_without_publishing() {
    let temp = tempdir().unwrap();
    let input = temp.path().join("重跑.xml");
    let output = temp.path().join("out");
    fs::create_dir(&output).unwrap();
    fs::write(&input, xml("test-a")).unwrap();
    let batch = load(std::slice::from_ref(&input), 1).unwrap();
    let changed = xml("test-a").replace("原始日志", "后续日志");
    assert_eq!(xml("test-a").len(), changed.len());
    fs::write(&input, &changed).unwrap();
    let options = Options::default();
    for error in [
        batch.merge(&[0], &output, &options).unwrap_err(),
        batch.preview(0, &output, &options).unwrap_err(),
        batch
            .export_single(0, &output.join("single.xml"))
            .unwrap_err(),
        batch.export_selected(&[0], &output).unwrap_err(),
        batch.excel(&[0], &output.join("out.xlsx")).unwrap_err(),
    ] {
        assert!(error.to_string().contains("已变化"), "{error:#}");
        assert_eq!(fs::read_dir(&output).unwrap().count(), 0);
    }
    assert_eq!(fs::read_to_string(&input).unwrap(), changed);
}

#[test]
fn overlapping_exports_reserve_different_names_and_copy_in_input_order() {
    let temp = tempdir().unwrap();
    let dir = temp.path();
    let files = ["one", "two"].map(|name| {
        let path = dir.join(format!("{name}.xml"));
        fs::write(&path, xml(name)).unwrap();
        path
    });
    let batch = Arc::new(load(&files, 2).unwrap());
    let start = Arc::new(Barrier::new(6));
    let handles: Vec<_> = (0..6)
        .map(|_| {
            let barrier = start.clone();
            let batch = batch.clone();
            let out = dir.join("export");
            std::thread::spawn(move || {
                barrier.wait();
                batch.export_selected(&[1, 0, 1], &out).unwrap()
            })
        })
        .collect();
    let mut outputs = std::collections::HashSet::new();
    for handle in handles {
        let path = handle.join().unwrap();
        let s = fs::read_to_string(&path).unwrap();
        let doc = Document::parse(&s).unwrap();
        let names: Vec<_> = doc
            .descendants()
            .filter(|n| n.has_tag_name("test"))
            .map(|n| n.attribute("name").unwrap())
            .collect();
        assert_eq!(names, ["one", "two"]);
        assert!(outputs.insert(path));
    }
    assert_eq!(fs::read_dir(dir.join("export")).unwrap().count(), 6);
}

#[test]
fn wide_xml_and_utf8_are_equivalent() {
    let temp = tempdir().unwrap();
    let text = xml("恢复 🧪");
    for (i, bytes) in [
        text.as_bytes().to_vec(),
        format!("\u{feff}{text}")
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect(),
        format!("\u{feff}{text}")
            .encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect(),
        format!("\u{feff}{text}")
            .chars()
            .flat_map(|c| (c as u32).to_le_bytes())
            .collect(),
        format!("\u{feff}{text}")
            .chars()
            .flat_map(|c| (c as u32).to_be_bytes())
            .collect(),
    ]
    .into_iter()
    .enumerate()
    {
        let input = temp.path().join(format!("input-{i}.xml"));
        fs::write(&input, &bytes).unwrap();
        let b = load(std::slice::from_ref(&input), 1).unwrap();
        assert!(b.issues.is_empty(), "{:?}", b.issues);
        assert_eq!(b.candidates[0].test_names, ["恢复 🧪"]);
        let output = b.export_single(0, &temp.path().join("export.xml")).unwrap();
        assert!(fs::read_to_string(output).unwrap().contains("原始日志"));
        assert_eq!(fs::read(input).unwrap(), bytes);
    }
}

#[test]
fn failed_report_never_leaves_partial_merge() {
    let dir = tempdir().unwrap();
    let input = dir.path().join("log.xml");
    fs::write(
        &input,
        xml("run").replace("level=\"INFO\"", "level=\"INVALID\""),
    )
    .unwrap();
    let b = load(&[input], 1).unwrap();
    let output = dir.path().join("result");
    assert!(b.merge(&[0], &output, &Options::default()).is_err());
    assert_eq!(fs::read_dir(output).unwrap().count(), 0);
}
#[test]
fn cleanup_effect_is_applied_once_for_interrupted_teardown() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("in.xml");
    fs::write(
        &path,
        xml("case").replace(
            "</suite></suite>",
            r#"</suite><kw name="Disconnect" type="TEARDOWN"/></suite>"#,
        ),
    )
    .unwrap();
    let b = load(&[path], 1).unwrap();
    assert_eq!(b.candidates[0].test_results[0].status, "FAIL");
    let output = b.merge(&[0], dir.path(), &Options::default()).unwrap();
    let loaded = load(&[output.merged_xml_path], 1).unwrap();
    assert_eq!(
        loaded.candidates[0].test_results[0]
            .failure_reason
            .matches("Parent suite teardown failed")
            .count(),
        1
    );
}

#[test]
fn reports_share_one_root_teardown_before_trimming_keywords() {
    let dir = tempdir().unwrap();
    let input = dir.path().join("roots.xml");
    let log = dir.path().join("log.html");
    let page = dir.path().join("report.html");
    let options = Options {
        remove_keywords: "passed".into(),
        ..Options::default()
    };
    for (last, expected) in [
        ("FAIL", (0, 2, 0)),
        ("SKIP", (0, 0, 2)),
        ("PASS", (2, 0, 0)),
    ] {
        fs::write(
            &input,
            format!(r#"<robot generator="Robot 6.1.1" schemaversion="4">
            <suite name="A"><suite name="Child"><test name="Nested"><status status="PASS"/></test></suite>
            <kw type="TEARDOWN" name="First"><status status="FAIL">first</status></kw></suite>
            <suite name="B"><test name="Direct"><status status="PASS"/></test>
            <kw type="TEARDOWN" name="Last"><status status="{last}">last</status></kw></suite></robot>"#),
        ).unwrap();
        for with_log in [false, true] {
            let (counts, _) =
                report::write(&input, with_log.then_some(&log), Some(&page), &options).unwrap();
            assert_eq!((counts.pass, counts.fail, counts.skip), expected, "{last}");
        }
    }
}

#[test]
fn extension_attributes_do_not_alias_rf_fields_or_redirect_selection() {
    let dir = tempdir().unwrap();
    let input = dir.path().join("metadata.xml");
    let source = r#"<robot xmlns:m="urn:meta" m:schemaversion="5" schemaversion="4">
        <suite name="Root">
          <suite m:name="B" name="A" m:id="s1-s2"><test m:name="Other" name="Failed">
            <status m:status="PASS" status="FAIL">reason</status></test>
            <status m:status="PASS" status="FAIL"/></suite>
          <suite name="B" id="s1-s2"><test name="Passed"><status status="PASS"/></test>
            <status status="PASS"/></suite>
        </suite></robot>"#;
    fs::write(&input, source).unwrap();
    let batch = load(std::slice::from_ref(&input), 1).unwrap();
    assert_eq!(batch.recommended(), [0, 1]);
    assert!(batch.conflicts.is_empty());
    let first = &batch.candidates[0];
    assert_eq!(first.suite_id, None);
    assert_eq!(first.suite_name, "A");
    assert_eq!(first.test_names, ["Failed"]);
    assert_eq!(first.test_results[0].status, "FAIL");
    let selected = batch.export_single(1, &dir.path().join("b.xml")).unwrap();
    let contents = fs::read_to_string(selected).unwrap();
    assert!(contents.contains(r#"name="Passed""#));
    assert!(!contents.contains(r#"name="Failed""#));
    let merged = batch.export_selected(&[0, 1], dir.path()).unwrap();
    let contents = fs::read_to_string(&merged).unwrap();
    let doc = Document::parse(&contents).unwrap();
    let extension = doc
        .descendants()
        .find(|n| n.has_tag_name("status"))
        .unwrap();
    assert_eq!(extension.attribute(("urn:meta", "status")), Some("PASS"));
    let (counts, _) = report::write(
        &merged,
        None,
        Some(&dir.path().join("report.html")),
        &Options::default(),
    )
    .unwrap();
    assert_eq!((counts.pass, counts.fail), (1, 1));
    assert_eq!(fs::read_to_string(input).unwrap(), source);
}

#[test]
fn selected_xml_and_report_ignore_unselected_sources_that_later_change() {
    let dir = tempdir().unwrap();
    let inputs = ["first", "second"].map(|name| {
        let p = dir.path().join(format!("{name}.xml"));
        fs::write(&p, xml(name)).unwrap();
        p
    });
    let b = load(&inputs, 1).unwrap();
    fs::write(&inputs[1], xml("other")).unwrap();
    let merged = b.merge(&[0], dir.path(), &Options::default()).unwrap();
    assert!(merged.log_path.exists());
    assert!(
        !fs::read_to_string(merged.merged_xml_path)
            .unwrap()
            .contains("other")
    );
    assert!(b.export_single(0, &inputs[1]).is_err());
}

#[test]
fn literal_markup_inside_cdata_is_text() {
    let dir = tempdir().unwrap();
    let p = dir.path().join("doc.xml");
    fs::write(
        &p,
        xml("text").replace("原始日志", "<![CDATA[<!DOCTYPE html> & </script>]]>"),
    )
    .unwrap();
    let log = dir.path().join("log.html");
    let (counts, _) =
        xml_merge_core::report::write(&p, Some(&log), None, &Options::default()).unwrap();
    assert_eq!(counts.total(), 1);
    assert!(Path::new(&log).exists());
    assert!(
        fs::read_to_string(log)
            .unwrap()
            .contains("&lt;!DOCTYPE html&gt; &amp; &lt;/script&gt;")
    );
}

#[test]
fn time_display_uses_only_a_valid_start() {
    assert_eq!(
        time_label(Some("20260415 13:15:17.123456")),
        "2026-04-15 13:15:17"
    );
    for v in [
        None,
        Some("N/A"),
        Some("20260230 12:12:12"),
        Some("not a time at all"),
    ] {
        assert_eq!(time_label(v), "—");
    }
}
#[test]
fn detached_subtrees_keep_extension_namespaces() {
    let dir = tempdir().unwrap();
    let source = xml("case")
        .replace("<robot ", r#"<robot xmlns:x="urn:example" "#)
        .replace(
            "<suite name=\"根\">",
            r#"<suite name="根" xmlns:y="urn:child">"#,
        )
        .replace("<test name=", r#"<test x:id="abc" name="#)
        .replace("<kw ", r#"<y:trace x:key="A"/><kw "#)
        .replace(
            "<errors/>",
            r#"<errors><msg x:key="warn" level="WARN">warning</msg></errors>"#,
        );
    for (index, data) in [
        source.clone(),
        format!(
            r#"<!DOCTYPE robot [<!ENTITY msg "more">]>{}"#,
            source.replace("原始日志", "&msg;")
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let input = dir.path().join(format!("{index}.xml"));
        fs::write(&input, data).unwrap();
        let batch = load(&[input], 1).unwrap();
        let output = batch
            .export_single(0, &dir.path().join("export.xml"))
            .unwrap();
        let result = fs::read_to_string(output).unwrap();
        let doc = Document::parse(&result).unwrap();
        let test = doc.descendants().find(|n| n.has_tag_name("test")).unwrap();
        assert_eq!(test.attribute(("urn:example", "id")), Some("abc"));
        assert_eq!(
            doc.descendants()
                .find(|n| n.has_tag_name(("urn:child", "trace")))
                .unwrap()
                .attribute(("urn:example", "key")),
            Some("A")
        );
        assert!(
            doc.descendants()
                .any(|n| n.attribute(("urn:example", "key")) == Some("warn"))
        );
    }
}
#[derive(Default)]
struct TestWriter {
    active: bool,
    cancel: bool,
    batches: std::sync::Mutex<Vec<Vec<PathBuf>>>,
}

impl xml_merge_core::OutputWriter for TestWriter {
    fn active_for(&self, _: &Path) -> bool {
        self.active
    }
    fn publish(&self, files: &[xml_merge_core::StagedFile]) -> anyhow::Result<()> {
        self.batches
            .lock()
            .unwrap()
            .push(files.iter().map(|f| f.source.to_path_buf()).collect());
        anyhow::ensure!(!self.cancel, "cancelled");
        for file in files {
            assert!(file.replace || !file.target.exists());
            fs::create_dir_all(file.target.parent().unwrap())?;
            fs::copy(&file.source, &file.target)?;
        }
        Ok(())
    }
}
impl TestWriter {
    fn output<'a>(&'a self, path: &'a Path) -> xml_merge_core::Destination<'a> {
        xml_merge_core::Destination {
            path,
            writer: Some(self),
        }
    }
}

#[test]
fn a_writable_destination_never_starts_a_writer() {
    let temp = tempdir().unwrap();
    let source = temp.path().join("input.xml");
    fs::write(&source, xml("原始")).unwrap();
    let b = load(std::slice::from_ref(&source), 1).unwrap();
    let writer = TestWriter::default();
    let output = writer.output(temp.path());
    b.merge(&[0], output, &Options::default()).unwrap();
    b.excel(&[0], writer.output(&temp.path().join("case.xlsx")))
        .unwrap();
    b.export_single(0, writer.output(&temp.path().join("one.xml")))
        .unwrap();
    b.export_selected(&[0], output).unwrap();
    b.preview(0, output, &Options::default()).unwrap();
    let invalid = temp.path().join("one.xml").join("out");
    assert!(
        b.merge(&[0], writer.output(&invalid), &Options::default())
            .is_err()
    );
    assert!(writer.batches.lock().unwrap().is_empty());
}

#[test]
fn active_writer_preserves_selection_split_files_names_and_source_protection() {
    let temp = tempdir().unwrap();
    let source = temp.path().join("input.xml");
    fs::write(&source, xml("case")).unwrap();
    let b = load(std::slice::from_ref(&source), 1).unwrap();
    let dir = temp.path().join("受保护 输出");
    let writer = TestWriter {
        active: true,
        ..Default::default()
    };
    let destination = writer.output(&dir);
    let options = Options {
        split_log: true,
        ..Options::default()
    };
    let merged = b.merge(&[0], destination, &options).unwrap();
    assert!(merged.log_path.is_file() && merged.report_path.is_file());
    assert!(merged.merged_xml_path.is_file() && merged.conflict_report_path.is_file());
    let single = b.preview(0, destination, &options).unwrap();
    let next = b.preview(0, destination, &options).unwrap();
    assert_eq!(single, dir.join("single-log.html"));
    assert_eq!(next, dir.join("single-log-2.html"));
    assert!(dir.join("single-log-1.js").is_file());
    assert!(!dir.join(".single-log-input.xml").exists());
    let path = dir.join("导出.xml");
    fs::write(&path, "old").unwrap();
    b.export_single(0, writer.output(&path)).unwrap();
    assert!(fs::read_to_string(&path).unwrap().contains("case"));
    b.excel(&[0], writer.output(&dir.join("结果.xlsx")))
        .unwrap();
    b.export_selected(&[0], destination).unwrap();
    assert!(b.export_single(0, writer.output(&source)).is_err());
    let link = dir.join("hard-link.xml");
    fs::hard_link(&source, &link).unwrap();
    assert!(b.export_single(0, writer.output(&link)).is_err());
    fs::write(&source, xml("rerun")).unwrap();
    assert!(b.merge(&[0], destination, &options).is_err());
    let batches = writer.batches.lock().unwrap();
    assert_eq!(batches.len(), 6);
    assert!(batches[0].len() > 4);
    assert!(batches.iter().flatten().all(|f| !f.exists()));
}

#[test]
fn cancelled_publication_drops_staging_and_does_not_replace_old_exports() {
    let dir = tempdir().unwrap();
    let source = dir.path().join("source.xml");
    fs::write(&source, xml("case")).unwrap();
    let batch = load(&[source], 1).unwrap();
    let writer = TestWriter {
        active: true,
        cancel: true,
        ..Default::default()
    };
    let out = dir.path().join("结果");
    fs::create_dir(&out).unwrap();
    let old = out.join("old.xml");
    fs::write(&old, "old").unwrap();
    let error = batch
        .merge(&[0], writer.output(&out), &Options::default())
        .unwrap_err();
    assert_eq!(error.to_string(), "cancelled");
    assert!(batch.export_single(0, writer.output(&old)).is_err());
    assert_eq!(fs::read_to_string(&old).unwrap(), "old");
    assert_eq!(fs::read_dir(&out).unwrap().count(), 1);
    let batches = writer.batches.lock().unwrap();
    assert_eq!(batches.len(), 2);
    assert!(batches.iter().flatten().all(|p| !p.exists()));
}
