"""Differential checks for the Rust CLI and the desktop's shared XML service."""

import csv
import dataclasses
import json
import os
from pathlib import Path
import subprocess
import sys

from lxml import etree
from openpyxl import load_workbook
import pytest
from robot.api import ExecutionResult

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "cpp/tests"))
from test_app_compat import plain, semantic_xml
from test_compat import ROOT, compare, model
from xml_merge_tool.application.merge_service import XmlMergeService

BIN = ROOT / "rust/target/release"
EXT = ".exe" if os.name == "nt" else ""
REPORT = Path(os.environ.get("RF_REPORT_CPP", BIN / ("rf-report" + EXT))).resolve()
DRIVER = Path(
    os.environ.get("XML_MERGE_DRIVER", BIN / ("xml-merge-driver" + EXT))
).resolve()


def driver(*args):
    return json.loads(
        subprocess.check_output([DRIVER, *args], encoding="utf-8", timeout=60)
    )


def write(path, suites, generator="Robot 6.1.1"):
    path.write_text(
        f'<robot generator="{generator}" schemaversion="4">{suites}<errors/></robot>',
        encoding="utf-8",
    )
    return path


def case_xml(name, state):
    return (
        f'<test name="{name}"><kw name="Body"><msg level="INFO">{name} body</msg>'
        f'<status status="PASS"/></kw><status status="{state}">{name} result</status></test>'
    )


def teardown_xml(name, state):
    if not state:
        return ""
    status = (
        ""
        if state == "interrupted"
        else f'<status status="{state}">{name} reason</status>'
    )
    return (
        f'<kw name="{name}" type="TEARDOWN"><arg>{name}</arg>'
        f'<msg level="INFO">{name} body</msg>{status}</kw>'
    )


@pytest.mark.parametrize("remove", ["", "all", "passed", "for", "while", "wuks"])
@pytest.mark.parametrize("state", ["", "FAIL", "SKIP"])
def test_multiple_root_suites_with_keyword_removal(tmp_path, state, remove):
    source = write(
        tmp_path / "roots.xml",
        f'<suite name="RootA">{case_xml("DirectA", "FAIL")}'
        f'<suite name="ChildA">{case_xml("NestedA", "PASS")}</suite></suite>'
        f'<suite name="RootB">{case_xml("DirectB", "PASS")}'
        f'<suite name="ChildB">{case_xml("NestedB", "FAIL")}</suite>'
        f"{teardown_xml('Cleanup', state)}</suite>",
    )
    compare(source, tmp_path, executable=REPORT, remove=remove, split=True)


@pytest.mark.parametrize("log", ["log.html", "NONE"])
@pytest.mark.parametrize(
    "first,last",
    [
        ("FAIL", ""),
        ("SKIP", "FAIL"),
        ("FAIL", "SKIP"),
        ("FAIL", "PASS"),
        ("FAIL", "NOT RUN"),
        ("PASS", "interrupted"),
        ("", "interrupted"),
    ],
)
def test_reconfigured_root_fixture_and_nested_teardown(tmp_path, first, last, log):
    # Rebot keeps a single fixture object. Later declarations reconfigure it
    # without discarding the earlier fixture body or applying it a second time.
    source = write(
        tmp_path / "shared.xml",
        f'<suite name="A">{case_xml("A", "PASS")}'
        f'<suite name="Nested">{case_xml("Inner", "FAIL")}'
        f"{teardown_xml('Nested cleanup', 'FAIL')}</suite>{teardown_xml('First', first)}</suite>"
        f'<suite name="B">{case_xml("B", "SKIP")}{teardown_xml("Last", last)}</suite>',
    )
    compare(source, tmp_path, executable=REPORT, log=log, remove="passed")


def test_implicit_and_explicit_root_fixtures(tmp_path):
    source = write(
        tmp_path / "listener.xml",
        '<suite name="A"><kw name="Before"><status status="PASS"/></kw>'
        f'{case_xml("A", "PASS")}<kw name="After"><status status="PASS"/></kw>'
        f"{teardown_xml('First', 'FAIL')}</suite>"
        '<suite name="B"><kw name="Setup" type="SETUP"><status status="PASS"/></kw>'
        f'{case_xml("B", "PASS")}<kw name="Last" type="TEARDOWN">'
        '<status status="SKIP"/></kw></suite>',
    )
    compare(source, tmp_path, executable=REPORT)


@pytest.mark.parametrize("log", ["log.html", "NONE"])
@pytest.mark.parametrize("role", ["", 'type=""', 'type="KEYWORD"'])
def test_listener_before_interrupted_teardown(tmp_path, role, log):
    # Without a log Rebot drops the listener keyword before parsing the
    # interrupted teardown. With a log the implicit fixture already exists.
    source = write(
        tmp_path / "interrupted.xml",
        f'<suite name="A">{case_xml("A", "PASS")}'
        f'<kw name="After" {role}><status status="PASS"/></kw></suite>'
        f'<suite name="B">{case_xml("B", "PASS")}{teardown_xml("Last", "interrupted")}</suite>',
    )
    compare(source, tmp_path, executable=REPORT, log=log)


@pytest.mark.parametrize("state", ["FAIL", "SKIP"])
def test_rebot_does_not_reapply_root_teardown(tmp_path, state):
    source = write(
        tmp_path / "postprocessed.xml",
        f'<suite name="A">{case_xml("A", "PASS")}</suite>'
        f'<suite name="B">{case_xml("B", state)}{teardown_xml("Cleanup", state)}</suite>',
        generator="Rebot 6.1.1",
    )
    compare(source, tmp_path, executable=REPORT, split=True)


@pytest.mark.parametrize("state", ["FAIL", "SKIP"])
@pytest.mark.parametrize("reverse", [False, True])
def test_merging_distinct_sources_keeps_teardown_local_and_idempotent(
    tmp_path, state, reverse
):
    clean = write(
        tmp_path / "clean.xml", f'<suite name="Clean">{case_xml("OK", "PASS")}</suite>'
    )
    bad = write(
        tmp_path / "bad.xml",
        f'<suite name="Bad"><suite name="Leaf">{case_xml("Affected", "PASS")}</suite>'
        f"{teardown_xml('Parent cleanup', state)}</suite>",
    )
    expected = {}
    for source in [clean, bad]:
        for test in ExecutionResult(str(source)).suite.all_tests:
            expected[test.name] = (test.status, test.message)
    sources = [bad, clean] if reverse else [clean, bad]
    for iteration in range(2):
        result = driver("merge", tmp_path / f"merge-{iteration}", *sources)
        merged = Path(result["merged_xml_path"])
        tests = etree.parse(str(merged)).xpath("//test")
        assert len(tests) == 2
        assert {
            t.get("name"): (t.find("status").get("status"), t.findtext("status"))
            for t in tests
        } == expected
        compare(merged, tmp_path / f"verify-{iteration}", executable=REPORT)
        sources = [merged]


@pytest.mark.parametrize("metadata_first", [False, True])
@pytest.mark.parametrize("cleanup", [False, True])
def test_report_ignores_namespaced_attributes(tmp_path, metadata_first, cleanup):
    def attrs(name, value, extension):
        pair = [f'{name}="{value}"', f'meta:{name}="{extension}"']
        return " ".join(reversed(pair) if metadata_first else pair)

    fixture = (
        '<kw type="TEARDOWN" name="Cleanup"><status meta:status="SKIP" status="FAIL">cleanup</status></kw>'
        if cleanup
        else ""
    )
    source = tmp_path / "report.xml"
    source.write_text(
        f'<robot xmlns:meta="urn:metadata" {attrs("schemaversion", "4", "5")} '
        f"{attrs('generator', 'Robot 6.1.1', 'Rebot')} {attrs('rpa', 'false', 'true')}>"
        f"<suite {attrs('name', 'Suite', 'Other suite')}><test {attrs('name', 'Failed test', 'Other test')}>"
        '<kw name="Body" meta:type="TEARDOWN"><msg meta:level="ERROR">info</msg>'
        '<status status="PASS"/></kw>'
        f"<status {attrs('status', 'FAIL', 'PASS')}>Failure</status></test>"
        f"{fixture}</suite><errors/></robot>",
        encoding="utf-8",
    )
    compare(source, tmp_path, executable=REPORT)


@pytest.mark.parametrize(
    "id_attrs",
    ['id="s1-s1" meta:id="s1-s2"', 'meta:id="s1-s2" id="s1-s1"', 'meta:id="s1-s2"'],
)
@pytest.mark.parametrize("repair", [False, True])
def test_namespaced_attributes_do_not_change_selected_suite(tmp_path, id_attrs, repair):
    source = tmp_path / "suites.xml"
    content = f"""<robot generator="Robot 6.1.1" schemaversion="4" xmlns:meta="urn:metadata">
<suite name="Root" id="s1"><suite meta:name="B" name="A" {id_attrs}>
<test meta:name="B test" name="A test"><status meta:status="PASS" status="FAIL">Important failure</status></test>
<status meta:status="PASS" status="FAIL"/></suite>
<suite name="B" id="s1-s2"><test name="B test"><status status="PASS"/></test><status status="PASS"/></suite>
<status status="FAIL"/></suite><statistics/><errors/></robot>"""
    source.write_text(content + ("trailing junk" if repair else ""), encoding="utf-8")
    before = source.read_bytes()
    service = XmlMergeService()
    candidates = service.load_candidates([str(source)]).candidates
    suggestion = service.suggest_selection(candidates)
    batch = driver("load", source)
    assert [(c.suite_name, c.status) for c in candidates] == [
        ("A", "FAIL"),
        ("B", "PASS"),
    ]
    assert batch["candidates"] == plain([dataclasses.asdict(c) for c in candidates])
    assert batch["selected_ids"] == list(suggestion.selected_ids)
    assert batch["conflicts"] == []
    assert [issue["stage"] for issue in batch["issues"]] == (
        ["repair"] if repair else []
    )

    for index, candidate in enumerate(candidates):
        expected = tmp_path / f"expected-{index}.xml"
        service.export_single_candidate_xml(candidate, str(expected))
        actual = driver(
            "xml", tmp_path / f"actual-{index}.xml", "--select", str(index), source
        )
        assert semantic_xml(actual["output_path"]) == semantic_xml(expected)
    for selection in ((0,), (1,), (0, 1)):
        chosen = [candidates[i] for i in selection]
        key = ",".join(map(str, selection))
        expected = tmp_path / f"expected-merge-{key}.xml"
        service._write_merged_xml(chosen, str(expected))
        result = driver("merge", tmp_path / key, "--select", key, source)
        assert semantic_xml(result["merged_xml_path"]) == semantic_xml(expected)
        with open(result["conflict_report_path"], newline="", encoding="utf-8") as f:
            rows = list(csv.DictReader(f))
        assert [(r["suite_key"], r["status"], r["selected"]) for r in rows] == [
            (c.suite_path, c.status, "yes" if i in selection else "no")
            for i, c in enumerate(candidates)
        ]
        for page in ("report_path", "log_path"):
            output = model(Path(result[page]))["output"]
            total = output["stats"][0][0]
            assert (total["pass"], total["fail"]) == (
                int(1 in selection),
                int(0 in selection),
            )
            assert [s[7][0][0] for s in output["suite"][6]] == [
                c.test_names[0] for c in chosen
            ]
    assert source.read_bytes() == before


def test_metadata_id_cannot_steal_another_occurrence_of_the_same_path(tmp_path):
    # A distinct path would mask an index bug via SuiteIndex's path fallback.
    source = tmp_path / "same-path.xml"
    source.write_text(
        """<robot xmlns:m="urn:ext" m:rpa="true" rpa="false" schemaversion="4">
<suite name="Root">
  <suite name="Same" m:id="s2" id="s1">
    <test name="First"><status status="FAIL">failed</status></test><status status="FAIL"/>
  </suite>
  <suite name="Same" id="s2">
    <test name="Second"><status status="PASS"/></test><status status="PASS"/>
  </suite>
</suite></robot>""",
        encoding="utf-8",
    )
    service = XmlMergeService()
    candidates = service.load_candidates([str(source)]).candidates
    suggestion = service.suggest_selection(candidates)
    batch = driver("load", source)
    assert (
        batch["selected_ids"]
        == list(suggestion.selected_ids)
        == [candidates[1].candidate_id]
    )
    assert batch["conflicts"] == plain(
        [dataclasses.asdict(c) for c in suggestion.conflicts]
    )
    expected = tmp_path / "expected.xml"
    service._write_merged_xml([candidates[1]], str(expected))
    result = driver("merge", tmp_path / "out", source)
    assert semantic_xml(result["merged_xml_path"]) == semantic_xml(expected)


@pytest.mark.parametrize("original", ["PASS", "FAIL"])
def test_namespaced_teardown_status_and_original_failure_survive_export(
    tmp_path, original
):
    source = tmp_path / "cleanup.xml"
    source.write_text(
        f"""<robot xmlns:m="urn:ext" generator="Robot 6.1.1" schemaversion="4">
<suite name="Root"><suite name="Leaf">
  <test name="Case"><status m:status="SKIP" status="{original}">original</status></test>
  <status status="{original}"/>
</suite>
<kw m:type="SETUP" type="TEARDOWN" name="Cleanup"><status m:status="PASS" status="FAIL">failure</status></kw>
</suite></robot>""",
        encoding="utf-8",
    )
    # The raw Python scanner sees only the original status. ExecutionResult
    # also applies parent cleanup and is the oracle for the final verdict.
    test = next(iter(ExecutionResult(str(source)).suite.all_tests))
    assert test.status == "FAIL"
    assert test.message == "original\n\nAlso parent suite teardown failed:\nfailure"
    candidate = driver("load", source)["candidates"][0]
    case = candidate["test_results"][0]
    assert (case["status"], case["failure_reason"]) == (test.status, test.message)
    result = driver("merge", tmp_path / "out", source)
    merged = Path(result["merged_xml_path"])
    status = etree.parse(str(merged)).find(".//test/status")
    assert (status.get("status"), status.text) == (test.status, test.message)
    assert status.get("{urn:ext}status") == "SKIP"
    compare(merged, tmp_path, executable=REPORT)
    book = driver("excel", tmp_path / "selected.xlsx", source)
    workbook = load_workbook(book["output_path"], read_only=True)
    try:
        row = next(workbook.active.iter_rows(min_row=2, values_only=True))
        assert (row[0], row[2], row[4]) == (test.name, test.status, test.message)
    finally:
        workbook.close()
