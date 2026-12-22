"""Compare Release Rust and Qt service calls using a copy of the same input.

Use the repository test environment and Node. Outputs stay under build/.
Measurements exclude the pre-click load. Check XML/CSV and decoded HTML only
after all measured pairs, keeping browser/table decoding off the timing path.
"""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import statistics
import sys
import tempfile

from lxml import etree

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "cpp/tests"))
from benchmark_app import measured, sha256
from test_compat import model


def canonical_xml(path):
    tree = etree.parse(path, etree.XMLParser(huge_tree=True, no_network=True, resolve_entities=False))
    tree.getroot().attrib.pop("generated", None)
    return hashlib.sha256(etree.tostring(tree, method="c14n")).hexdigest()


def page(result, key):
    data = model(Path(result[key]))
    settings = data["settings"]
    for field, target in (("logURL", "log_path"), ("reportURL", "report_path")):
        if field in settings:
            assert settings[field] == Path(result[target]).name
            settings[field] = target
    if "splitLogBase" in settings:
        assert settings["splitLogBase"] == Path(result["log_path"]).stem
        settings["splitLogBase"] = "log"
    return data


def check_outputs(rust, qt):
    assert rust["selected_count"] == qt["selected_count"]
    assert rust["candidate_count"] == qt["candidate_count"]
    assert sha256(Path(rust["conflict_report_path"])) == sha256(Path(qt["conflict_report_path"]))
    xml = canonical_xml(rust["merged_xml_path"])
    assert xml == canonical_xml(qt["merged_xml_path"]), "merged XML differs"
    evidence = {"canonical_xml_sha256": xml, "csv_sha256": sha256(Path(rust["conflict_report_path"]))}
    for key in ("log_path", "report_path"):
        data = page(rust, key)
        assert data == page(qt, key), f"decoded {key} differs"
        evidence[key] = {"match": True, "counts": data["output"]["suite"][9]}
        del data
    return evidence


def check_load(pair):
    outputs = {lang: json.loads(Path(run["stdout_path"]).read_text(encoding="utf-8"))
               for lang, run in pair.items()}
    assert outputs["rust"] == outputs["qt"], "load or recommendation differs"
    assert not outputs["rust"]["issues"], "use a valid input for timing"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("--rust", type=Path, default=ROOT / "rust/target/release/xml-merge-driver")
    parser.add_argument("--qt", type=Path, default=ROOT / "build/desktop/xml-merge-driver")
    parser.add_argument("--repeats", type=int, default=3)
    parser.add_argument("--load-only", action="store_true",
                        help="Measure process startup, load, selection and JSON serialization only")
    args = parser.parse_args()
    if not __debug__:
        parser.error("verification needs Python assertions enabled")
    if args.repeats < 1:
        parser.error("repeats must be positive")
    source = args.source.resolve(strict=True)
    drivers = {key: path.resolve(strict=True) for key, path in (("rust", args.rust), ("qt", args.qt))}
    (ROOT / "build").mkdir(exist_ok=True)
    base = Path(tempfile.mkdtemp(prefix="compare-gpui-", dir=ROOT / "build"))
    digest = sha256(source)
    sample = base / "input.xml"
    shutil.copy2(source, sample)
    hashes = {lang: sha256(driver) for lang, driver in drivers.items()}
    record = {"input_sha256": digest, "input_bytes": sample.stat().st_size, "load": {},
              "binaries": hashes, "warmup": {}, "runs": [], "median": {}}
    operation = "load" if args.load_only else "merge"
    if not args.load_only:
        for lang, driver in drivers.items():
            record["load"][lang] = measured(
                [str(driver), "load", str(sample)], base / lang / "load", "load")
        check_load(record["load"])
    print(f"Evidence directory: {base}", flush=True)
    for i in range(args.repeats + 1):
        pair = {}
        for lang in (("qt", "rust") if i % 2 else ("rust", "qt")):
            out = base / lang / str(i)
            args_for_driver = [str(drivers[lang]), operation]
            if not args.load_only:
                args_for_driver.append(str(out / "output"))
            pair[lang] = measured([*args_for_driver, str(sample)], out, operation)
        if args.load_only:
            check_load(pair)
        if i == 0:
            record["warmup"] = pair
        else:
            record["runs"].append(pair)
    for lang in drivers:
        runs = [pair[lang] for pair in record["runs"]]
        timing = "wall_ms" if args.load_only else "merge_ms"
        metric = "load_process_seconds" if args.load_only else "service_seconds"
        record["median"][lang] = {
            metric: statistics.median(row[timing] for row in runs) / 1000,
            "process_peak_mib": statistics.median(row["peak_rss_bytes"] for row in runs) / 2**20,
        }
    print(json.dumps(record["median"], indent=2), flush=True)
    (base / "timings.json").write_text(json.dumps(record, indent=2), encoding="utf-8")
    if not args.load_only:
        for pair in record["runs"]:
            pair["comparison"] = check_outputs(pair["rust"]["result"], pair["qt"]["result"])
    assert digest == sha256(source) == sha256(sample)
    assert hashes == {lang: sha256(driver) for lang, driver in drivers.items()}
    (base / "verified.json").write_text(json.dumps(record, indent=2), encoding="utf-8")
    print("Verified all loads." if args.load_only else
          "Source, candidate details, selection, merged XML, CSV and both report models verified.")


if __name__ == "__main__":
    main()
