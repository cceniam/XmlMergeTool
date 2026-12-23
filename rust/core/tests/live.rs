use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
};
use xml_merge_core::live::*;

fn append(path: &Path, data: &[u8]) {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap()
        .write_all(data)
        .unwrap();
}
fn load(xml: &str) -> (tempfile::TempDir, Session) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("output.xml");
    fs::write(&path, xml).unwrap();
    let mut s = Session::new(path);
    assert!(s.poll(8 << 20));
    assert_eq!(s.summary().error, None);
    (dir, s)
}

const XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<robot generator="Robot 6.1.1" schemaversion="4"><suite id="s1" name="设备" source="a.robot">
<test name="部署" line="18"><kw name="Wait &amp; Check" library="Remote"><arg>中文 &lt;1&gt;</arg><doc>a &amp; b</doc>
<msg timestamp="20261221 11:12:13.456" level="WARN">部分 &amp; 文本&#xA;<![CDATA[<tag>]]>🌳</msg>
<msg level="FAIL">second</msg><status status="FAIL" starttime="20261221 11:12:13.456" endtime="20261221 11:12:15.001">超时</status></kw>
<status status="FAIL">调用失败</status></test><test name="跳过"><status status="SKIP"/></test><status status="FAIL"/></suite>
<statistics><suite><stat>not a suite</stat></suite></statistics><errors><msg level="ERROR">error in library</msg></errors></robot>"#;

#[test]
fn every_byte_can_be_a_temporary_eof() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("等待.xml");
    let mut s = Session::new(path.clone());
    assert!(!s.poll(1024));
    for (i, byte) in XML.as_bytes().iter().enumerate() {
        append(&path, &[*byte]);
        assert!(s.poll(16));
        assert_eq!(s.summary().error, None, "at {i}");
        assert_eq!(s.summary().complete, i == XML.len() - 1);
        assert!(!s.poll(16));
    }
    assert_eq!(s.summary().nodes, 8);
    assert_eq!(s.summary().counts.failed, 1);
    assert_eq!(s.summary().counts.skipped, 1);
    assert_eq!(s.summary().first_failure, Some(2));
    assert_eq!(s.detail(3).unwrap().node.name, "部分 & 文本\n<tag>🌳");
    let kw = s.detail(2).unwrap();
    assert_eq!(kw.node.source, "a.robot:18");
    assert_eq!(kw.node.name, "Remote.Wait & Check");
    assert_eq!(kw.node.elapsed_ms, Some(1545));
    assert_eq!(kw.node.args, "中文 <1>");
    assert_eq!(kw.node.reason, "超时");
    assert_eq!(kw.path, ["设备", "部署"]);
    assert_eq!(fs::read_to_string(path).unwrap(), XML);
}

fn ids(s: &mut Session) -> Vec<Id> {
    s.page(0, 100).unwrap().rows.iter().map(|r| r.id).collect()
}

#[test]
fn search_keeps_paths_expands_target_and_restores_context() {
    let (_d, mut s) = load(XML);
    assert_eq!(ids(&mut s), [0, 1, 2, 3, 4, 5, 6, 7]);
    s.action(Action::Toggle(1));
    assert_eq!(ids(&mut s), [0, 1, 5, 6, 7]);
    s.action(Action::Expand(Expansion::None));
    assert_eq!(ids(&mut s), [0, 6]);
    s.action(Action::Locate(4));
    assert_eq!(ids(&mut s), [0, 1, 2, 3, 4, 5, 6]);
    for (level, expected) in [
        (Level::Failed, vec![0, 1, 2, 3, 4]),
        (Level::Warn, vec![0, 1, 2, 3]),
        (Level::Error, vec![6, 7]),
    ] {
        s.action(Action::Filter(Filter {
            level,
            ..Default::default()
        }));
        assert_eq!(ids(&mut s), expected);
    }
    s.action(Action::Filter(Filter {
        query: "中文".into(),
        ..Default::default()
    }));
    while s.search_step(2).unwrap() {}
    assert_eq!(ids(&mut s), [0, 1, 2, 3, 4]);
    s.action(Action::Filter(Filter {
        query: "e".into(),
        scope: Scope::Message,
        ..Default::default()
    }));
    while s.search_step(2).unwrap() {}
    let p = s.page(0, 30).unwrap();
    assert_eq!((p.matches, p.selected), (2, Some(4)));
    s.action(Action::Step(true));
    assert_eq!(s.page(0, 30).unwrap().selected, Some(7));
    s.action(Action::Step(false));
    s.action(Action::Context);
    let p = s.page(0, 30).unwrap();
    assert_eq!(p.selected, Some(4));
    assert_eq!(p.rows[p.target.unwrap()].id, 4);
    assert_eq!(p.total, 8);
    s.action(Action::Parent(4));
    assert_eq!(s.page(0, 30).unwrap().selected, Some(2));
}

#[test]
fn pause_does_not_pause_ingestion_and_replacement_never_reuses_the_tree() {
    let (d, mut s) = load("<robot><suite name='A'><test name='case'><kw name='k'><msg>尚");
    assert!(s.page(0, 30).unwrap().following);
    assert_eq!(s.summary().active, "case › k");
    assert_eq!(s.summary().nodes, 3);
    s.action(Action::Follow(false));
    append(s.path(), "未结束</msg><msg>next</msg>".as_bytes());
    assert!(s.poll(1024));
    let p = s.page(0, 30).unwrap();
    assert_eq!((p.unread, p.following, p.target), (2, false, None));
    s.action(Action::Follow(true));
    let p = s.page(0, 30).unwrap();
    assert_eq!(p.target, Some(4));
    assert_eq!(p.rows[3].node.name, "尚未结束");
    fs::write(s.path(), "<robot><suite name='B'>").unwrap();
    s.poll(1024);
    assert_eq!(s.summary().generation, 1);
    assert_eq!(s.summary().nodes, 1);
    fs::write(s.path(), "<robot><suite name='C'>extra padding to grow").unwrap();
    s.poll(1024);
    assert_eq!(s.summary().title, "C");
    assert_eq!(s.summary().generation, 2);
    let old = d.path().join("old.xml");
    fs::rename(s.path(), old).unwrap();
    fs::write(s.path(), XML).unwrap();
    while s.poll(27) {}
    assert_eq!(s.summary().generation, 3);
    assert_eq!(s.summary().nodes, 8);
    fs::remove_file(s.path()).unwrap();
    assert!(s.poll(1024));
    assert_eq!(s.summary().state(), "等待文件");
    assert!(ids(&mut s).is_empty());
}

#[test]
fn only_a_valid_root_can_complete_and_errors_keep_prior_events() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::new(dir.path().join("err.xml"));
    for xml in [
        "<robot><suite name='a'></test>",
        "<notrobot/>",
        "<!DOCTYPE robot><robot/>",
        "<robot schemaversion='5'/>",
        "<robot><suite><msg>&bad;</msg></suite></robot>",
    ] {
        fs::write(s.path(), xml).unwrap();
        s.reload();
        s.poll(1024);
        assert!(s.summary().error.is_some(), "{xml}");
        assert!(!s.summary().complete);
        if xml.contains("</test>") {
            assert_eq!(s.summary().nodes, 1);
        }
    }
}

#[test]
fn robot_suite_teardown_revises_prior_tests_only() {
    let (_d, mut s) = load(
        r#"<robot generator="Robot 6.1.1"><suite name="a"><test name="t"><status status="PASS"/></test><test name="s"><status status="SKIP"/></test>"#,
    );
    assert_eq!(s.summary().counts.passed, 1);
    append(s.path(),br#"<kw type="TEARDOWN" name="cleanup"><status status="FAIL">disk full</status></kw><status status="FAIL"/></suite></robot>"#);
    s.poll(1024);
    assert_eq!(
        s.summary().counts,
        Counts {
            failed: 1,
            skipped: 1,
            ..Default::default()
        }
    );
    let t = s.detail(1).unwrap();
    assert_eq!(t.status, Status::Fail);
    assert!(t.failure.contains("disk full"));
    assert_eq!(s.detail(2).unwrap().status, Status::Skip);
}

// Reproducible, opt-in large-file workload. Avoid allocating the XML in RAM.
fn large_fixture(path: &Path) {
    use std::io::{BufWriter, Seek};
    let mut file = BufWriter::new(fs::File::create(path).unwrap());
    write!(
        file,
        r#"<robot generator="Robot 6.1.1" schemaversion="4"><suite name="Demo">"#
    )
    .unwrap();
    let kw = format!(r#"<kw name="Request" library="Remote"><arg>GET /api/status</arg><msg level="INFO" timestamp="20261223 10:22:30.123">{}</msg><status status="PASS" starttime="20261223 10:22:30.123" endtime="20261223 10:22:31.040"/></kw>
"#,"x".repeat(512)).repeat(500);
    let mut i = 0;
    while file.stream_position().unwrap() < 800 * 1024 * 1024 {
        write!(
            file,
            r#"<test name="test {i}">{kw}<status status="PASS"/></test>"#
        )
        .unwrap();
        i += 1;
    }
    write!(file,r#"<test name="Final"><kw name="End"><msg level="FAIL">live_test_tail_982</msg><status status="FAIL"/></kw><status status="FAIL"/></test><status status="FAIL"/></suite></robot>"#).unwrap();
    file.flush().unwrap();
}

#[test]
#[ignore = "generates an 800 MiB fixture unless LIVE_XML points to a local Robot XML"]
fn measure_live_index() {
    let dir = tempfile::tempdir().unwrap();
    let input = std::env::var_os("LIVE_XML");
    let generated = input.is_none();
    let path = input.map(std::path::PathBuf::from).unwrap_or_else(|| {
        let path = dir.path().join("output.xml");
        large_fixture(&path);
        path
    });
    assert!(path.is_file(), "missing input: {}", path.display());
    let start = std::time::Instant::now();
    let mut s = Session::new(path);
    let mut last = start;
    while s.poll(2 << 20) {
        if last.elapsed().as_millis() > 120 {
            s.page(0, 96).unwrap();
            last = std::time::Instant::now();
        }
    }
    assert_eq!(s.summary().error, None);
    assert!(s.summary().complete);
    let info = s.summary();
    eprintln!(
        "{} bytes, {} nodes, {:?} in {:?}",
        info.length,
        info.nodes,
        info.counts,
        start.elapsed()
    );
    let start = std::time::Instant::now();
    s.action(Action::Filter(Filter {
        query: "live_test_tail_982".into(),
        ..Default::default()
    }));
    while s.search_step(4000).unwrap() {}
    let p = s.page(0, 96).unwrap();
    eprintln!("search matches {} in {:?}", p.matches, start.elapsed());
    if generated || std::env::var_os("LIVE_ASSERT_TAIL").is_some() {
        assert_eq!(s.summary().counts.failed, 1);
        assert!(s.summary().nodes > 2_000_000);
        assert_eq!(p.matches, 1);
        assert!(
            p.rows
                .last()
                .unwrap()
                .node
                .name
                .contains("live_test_tail_982")
        );
    }
}

#[test]
fn handled_failure_does_not_steal_the_first_failure_or_pollute_failed_tests() {
    let (_d, mut s) = load(
        r#"<robot><suite name="r">
    <test name="pass"><kw name="ignore"><kw name="bad"><msg level="FAIL">caught</msg><status status="FAIL"/></kw><status status="PASS"/></kw><status status="PASS"/></test>
    <test name="fail"><kw name="broken"><msg level="FAIL">real</msg><status status="FAIL"/></kw><status status="FAIL"/></test>
    <status status="FAIL"/></suite></robot>"#,
    );
    assert_eq!(s.summary().first_failure, Some(6));
    s.action(Action::Filter(Filter {
        level: Level::Failed,
        ..Default::default()
    }));
    assert_eq!(ids(&mut s), [0, 5, 6, 7]);
    let failure = s.detail(6).unwrap().failure;
    assert!(failure.contains("real"));
    assert!(!failure.contains("caught"));
}

#[test]
fn pause_preserves_open_path_even_when_a_test_finishes() {
    let (_d, mut s) = load("<robot><suite><test><kw><msg>one</msg>");
    assert_eq!(ids(&mut s), [0, 1, 2, 3]);
    s.action(Action::Follow(false));
    assert_eq!(ids(&mut s), [0, 1, 2, 3]);
    append(s.path(),br#"<msg>two</msg><status status="PASS"/></kw><status status="PASS"/></test><status status="PASS"/></suite></robot>"#);
    s.poll(1024);
    assert_eq!(ids(&mut s), [0, 1, 2, 3, 4]);
    assert_eq!(s.page(0, 16).unwrap().unread, 1);
}

#[test]
fn query_rescans_open_nodes_and_includes_late_messages() {
    let (_d, mut s) = load("<robot><suite><test><kw>");
    s.action(Action::Filter(Filter {
        query: "needle".into(),
        ..Default::default()
    }));
    while s.search_step(10).unwrap() {}
    assert_eq!(s.page(0, 20).unwrap().matches, 0);
    append(
        s.path(),
        format!(
            "<msg>{}NEEDLE</msg><status status='FAIL'>Needle</status></kw>",
            "测试".repeat(4096)
        )
        .as_bytes(),
    );
    s.poll(65536);
    while s.search_step(1).unwrap() {}
    let p = s.page(0, 20).unwrap();
    assert_eq!(p.matches, 2);
    assert!(p.rows.last().unwrap().node.name.contains("NEEDLE"));
    assert!(s.detail(3).unwrap().node.name.len() > 8192);
}

#[test]
fn restart_validates_the_exact_prefix_before_restoring_a_paused_anchor() {
    let (_d, mut s) = load("<robot><suite><test name='one'><kw><msg>one</msg></kw>");
    s.action(Action::Follow(false));
    let pos = s.page(3, 10).unwrap().bookmark.unwrap();
    let path = s.path().to_owned();
    drop(s);
    append(&path, b"<kw><msg>new</msg><status status='PASS'/></kw>");
    let mut resumed = Session::restore(path.clone(), Some(pos.clone()));
    while resumed.poll(7) {}
    let p = resumed.page(0, 20).unwrap();
    assert!(!p.following);
    assert_eq!(p.unread, 2);
    assert_eq!(p.selected, Some(3));
    assert_eq!(p.rows[p.target.unwrap()].node.name, "one");
    fs::write(
        &path,
        fs::read_to_string(&path).unwrap().replace("one", "two"),
    )
    .unwrap();
    let mut replaced = Session::restore(path, Some(pos));
    while replaced.poll(7) {}
    let p = replaced.page(0, 20).unwrap();
    assert!(p.following);
    assert_eq!(p.selected, Some(5));
}

#[test]
fn irregular_xml_boundaries_preserve_byte_offsets_and_control_flow() {
    let raw = "\u{feff}<?xml version='1.0'?><robot schemaversion='3'><suite name='中文'><test name='a'><for flavor='IN RANGE'><var>${i}</var><value>2</value><iter><var name='${i}'>1</var><if><branch type='IF' condition='a &gt; 0'><msg level='INFO'>前<!--x--><![CDATA[<a>]]>&amp;后</msg><msg level='DEBUG'/> <status status='PASS'/></branch><status status='PASS'/></if><status status='PASS'/></iter><status status='PASS'/></for><status status='PASS'/></test><status status='PASS'/></suite></robot>";
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("output.xml");
    fs::write(&path, raw).unwrap();
    for size in [1, 2, 3, 5, 7, 19, 61, 113, 299, 1024] {
        let mut s = Session::new(path.clone());
        while s.poll(size) {}
        assert_eq!(s.summary().error, None, "size {size}");
        assert!(s.summary().complete, "size {size}");
        assert_eq!(s.detail(2).unwrap().node.name, "${i}");
        assert_eq!(s.detail(3).unwrap().node.name, "${i} = 1");
        assert_eq!(s.detail(5).unwrap().node.name, "a > 0");
        assert_eq!(s.detail(6).unwrap().node.name, "前<a>&后", "size {size}");
        assert_eq!(s.detail(7).unwrap().node.name, "");
    }
}

#[test]
fn virtual_window_and_search_survive_large_sibling_sets() {
    let mut xml = String::from("<robot><suite name='root'><test name='t'><kw name='k'>");
    for i in 0..8000 {
        xml.push_str(&format!("<msg>line {i}</msg>"));
    }
    xml.push_str("<status status='PASS'/></kw><status status='PASS'/></test><status status='PASS'/></suite></robot>");
    let (_d, mut s) = load(&xml);
    s.action(Action::Expand(Expansion::All));
    assert_eq!(s.page(0, 128).unwrap().total, 8003);
    for top in [500, 4000, 7999, 5] {
        let p = s.page(top, 128).unwrap();
        assert_eq!(p.rows.len(), 128);
        assert_eq!(p.rows[top - p.start].node.name, format!("line {}", top - 3));
    }
    s.action(Action::Filter(Filter {
        query: "line 79".into(),
        scope: Scope::Message,
        ..Default::default()
    }));
    assert!(s.search_step(200).unwrap());
    s.action(Action::Filter(Filter {
        query: "line 7999".into(),
        scope: Scope::Message,
        ..Default::default()
    }));
    while s.search_step(129).unwrap() {}
    assert_eq!(ids(&mut s), [0, 1, 2, 8002]);
    s.action(Action::Context);
    let p = s.page(0, 128).unwrap();
    assert_eq!(p.target, Some(8002));
    assert_eq!(p.rows.last().unwrap().node.name, "line 7999");
}

#[test]
fn waiting_for_a_file_keeps_filters_and_invalid_suffix_waits_for_rewrite() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::new(dir.path().join("output.xml"));
    s.action(Action::Filter(Filter {
        level: Level::Warn,
        ..Default::default()
    }));
    fs::write(s.path(), XML).unwrap();
    while s.poll(10) {}
    assert_eq!(ids(&mut s), [0, 1, 2, 3]);
    fs::write(s.path(), "<robot><suite name='new'></oops>").unwrap();
    assert!(s.poll(1024));
    assert!(s.summary().error.is_some());
    assert!(!s.poll(1024));
    fs::write(s.path(), XML).unwrap();
    assert!(s.poll(1024));
    assert_eq!(s.summary().error, None);
    assert_eq!(s.summary().title, "设备");
}

#[test]
fn skipping_a_suite_removes_its_failure_stop_and_refreshes_status_search() {
    let (_d, mut s) = load(
        r#"<robot generator="Robot 6.1.1"><suite name="s"><test name="initial"><kw name="check"><status status="FAIL"/></kw><status status="FAIL"/></test><test name="second"><status status="PASS"/></test>"#,
    );
    assert_eq!(s.summary().first_failure, Some(2));
    s.action(Action::Filter(Filter {
        query: "fail".into(),
        scope: Scope::Test,
        ..Default::default()
    }));
    while s.search_step(100).unwrap() {}
    assert_eq!(s.page(0, 10).unwrap().matches, 1);
    append(s.path(),br#"<kw type="TEARDOWN" name="Skip"><status status="SKIP">stop</status></kw><status status="SKIP"/></suite></robot>"#);
    s.poll(1024);
    while s.search_step(100).unwrap() {}
    assert_eq!(s.page(0, 10).unwrap().matches, 0);
    assert_eq!(
        s.summary().counts,
        Counts {
            skipped: 2,
            ..Default::default()
        }
    );
    assert_eq!(s.summary().first_failure, None);
    s.action(Action::Filter(Filter {
        level: Level::Failed,
        ..Default::default()
    }));
    assert!(ids(&mut s).is_empty());
}

#[test]
fn streamed_xml_uses_only_contiguous_received_bytes_and_never_opens_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let key = dir.path().join("untouched.xml");
    fs::write(&key, "unrelated").unwrap();
    let mut remote = Session::stream(key.clone(), None);
    let n = XML.len() as u64;
    let mut local = Session::new(key.clone());
    assert!(local.push(0, n, None, XML.as_bytes()).is_err());
    assert!(remote.push(1, n, None, b"x").is_err());
    assert!(remote.push(0, 0, None, b"x").is_err());
    for (offset, byte) in XML.as_bytes().iter().enumerate() {
        remote.push(offset as u64, n, None, &[*byte]).unwrap();
        if offset == 4 {
            assert!(remote.push(0, n, None, &[*byte]).is_err());
        }
        assert!(!remote.poll(1024));
    }
    assert!(remote.summary().complete);
    assert_eq!(remote.summary().nodes, 8);
    assert_eq!(remote.summary().counts.failed, 1);
    assert_eq!(remote.detail(3).unwrap().node.name, "部分 & 文本\n<tag>🌳");
    remote.action(Action::Filter(Filter {
        scope: Scope::Message,
        query: "🌳".into(),
        ..Default::default()
    }));
    while remote.search_step(1).unwrap() {}
    assert_eq!(ids(&mut remote), [0, 1, 2, 3]);
    remote.reload();
    let replacement = b"<robot><suite name='replacement'>";
    remote
        .push(0, replacement.len() as u64, None, replacement)
        .unwrap();
    assert_eq!(remote.summary().title, "replacement");
    assert_eq!(remote.summary().nodes, 1);
    assert!(remote.detail(3).is_err());
    assert_eq!(fs::read_to_string(key).unwrap(), "unrelated");
}

#[test]
fn remote_resume_verifies_a_prefix_inside_a_larger_chunk() {
    let path = std::path::PathBuf::from("stream-key");
    let prefix = XML.find("<msg level=\"FAIL").unwrap();
    let mut s = Session::stream(path.clone(), None);
    s.push(0, prefix as u64, None, &XML.as_bytes()[..prefix])
        .unwrap();
    s.action(Action::Locate(3));
    let mark = s.page(0, 10).unwrap().bookmark.unwrap();
    drop(s);
    let mut resumed = Session::stream(path.clone(), Some(mark.clone()));
    resumed
        .push(0, XML.len() as u64, None, XML.as_bytes())
        .unwrap();
    assert_eq!(resumed.page(0, 10).unwrap().selected, Some(3));
    let changed = XML.replace("设备", "重跑");
    let mut other = Session::stream(path, Some(mark));
    other
        .push(0, changed.len() as u64, None, changed.as_bytes())
        .unwrap();
    assert_eq!(other.page(0, 10).unwrap().selected, None);
}
