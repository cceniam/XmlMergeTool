use anyhow::{Context, Result, bail, ensure};
use std::{path::PathBuf, process::ExitCode, time::Instant};
use xml_merge_core::{Options, report};

const HELP: &str = "Usage: rf-report input.xml [--outputdir DIR] [--log FILE|NONE]
  [--report FILE|NONE] [--loglevel TRACE|DEBUG|INFO|WARN|NONE[:VISIBLE]]
  [--logtitle TITLE] [--reporttitle TITLE] [--splitlog]
  [--removekeywords passed|wuks|for|while|all]
  [--flattenkeywords for|while|iteration] [--suitestatlevel N]
  [--reportbackground PASS:FAIL[:SKIP]]";

fn run() -> Result<u8> {
    let mut args = std::env::args().skip(1);
    let mut input = None;
    let mut dir = PathBuf::from(".");
    let mut log = "log.html".to_owned();
    let mut report = "report.html".to_owned();
    let mut options = Options::default();
    let mut positional = false;
    while let Some(arg) = args.next() {
        if positional || !arg.starts_with('-') {
            ensure!(input.is_none(), "Expected exactly one XML input");
            input = Some(PathBuf::from(arg));
            continue;
        }
        match arg.as_str() {
            "--" => {
                positional = true;
                continue;
            }
            "--splitlog" => {
                options.split_log = true;
                continue;
            }
            "--help" | "--version" => {
                println!(
                    "rf-report {} (Robot Framework schema 3/4, RF 6.1.1 HTML)",
                    env!("CARGO_PKG_VERSION")
                );
                if arg == "--help" {
                    println!("{HELP}");
                }
                return Ok(0);
            }
            _ => (),
        }
        let (key, value) = match arg.split_once('=') {
            Some((k, v)) => (k, v.to_owned()),
            None => (
                arg.as_str(),
                args.next()
                    .with_context(|| format!("Missing value for {arg}"))?,
            ),
        };
        match key {
            "--outputdir" => dir = PathBuf::from(value),
            "--log" => log = value,
            "--report" => report = value,
            "--logtitle" => options.log_title = value,
            "--reporttitle" => options.report_title = value,
            "--removekeywords" => options.remove_keywords = value,
            "--flattenkeywords" => options.flatten_keywords = value,
            "--reportbackground" => options.report_background = value,
            "--suitestatlevel" => {
                options.suite_stat_level = value.parse().context("Invalid --suitestatlevel")?
            }
            "--loglevel" => {
                let value = value.to_ascii_uppercase();
                let (level, visible) = value.split_once(':').unwrap_or((&value, &value));
                ensure!(
                    !value.contains(':') || visible != "NONE",
                    "Invalid --loglevel visible level"
                );
                options.level = level.into();
                options.visible = visible.into();
            }
            _ => bail!("Unsupported option: {key}"),
        }
    }
    let input = input.context("An input XML is required. Use --help.")?;
    ensure!(
        !log.is_empty() && !report.is_empty(),
        "Output filename cannot be empty. Use NONE to disable"
    );
    ensure!(input.is_file(), "Cannot open input: {}", input.display());
    let target = |name: &str| (!name.eq_ignore_ascii_case("NONE")).then(|| dir.join(name));
    let start = Instant::now();
    let (counts, parse) = report::write(
        &input,
        target(&log).as_deref(),
        target(&report).as_deref(),
        &options,
    )?;
    let total = start.elapsed().as_secs_f64() * 1000.;
    println!(
        "Tests: {}, passed: {}, failed: {}, skipped: {}",
        counts.total(),
        counts.pass,
        counts.fail,
        counts.skip
    );
    eprintln!(
        "Timing (ms): parse={parse:.3} generate={:.3} total={total:.3}",
        total - parse
    );
    Ok(counts.fail.min(250) as u8)
}

fn main() -> ExitCode {
    match std::thread::Builder::new()
        .name("report".into())
        .stack_size(32 << 20)
        .spawn(run)
        .expect("start report thread")
        .join()
    {
        Ok(Ok(code)) => ExitCode::from(code),
        Ok(Err(error)) => {
            if error.is::<std::io::Error>() {
                eprintln!("Generation error: {error:#}");
                ExitCode::from(255)
            } else {
                eprintln!("Input error: {error:#}");
                ExitCode::from(252)
            }
        }
        Err(_) => ExitCode::from(255),
    }
}
