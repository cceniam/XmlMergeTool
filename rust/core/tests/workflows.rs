use roxmltree::Document;
use std::{
    fs,
    path::Path,
    sync::{Arc, Barrier},
};
use tempfile::tempdir;
use xml_merge_core::{Options, load, time_label};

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
