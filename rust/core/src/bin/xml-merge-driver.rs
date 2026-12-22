//! Machine-readable service entry point for the same differential tests as Qt.
use anyhow::{Context, Result, bail};
use serde_json::{json, to_value};
use std::{path::PathBuf, time::Instant};
use xml_merge_core::{Options, load};

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let command = args
        .next()
        .context("Expected load, merge, excel, xml, export or log")?;
    let target = if command == "load" {
        PathBuf::new()
    } else {
        PathBuf::from(args.next().context("Missing destination")?)
    };
    let mut paths = Vec::new();
    let mut workers = 0;
    let mut selection = None;
    let mut options = Options::default();
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .with_context(|| format!("Missing value for {arg}"))
        };
        match arg.as_str() {
            "--workers" => workers = value()?.parse()?,
            "--select" => selection = Some(value()?),
            "--splitlog" => options.split_log = true,
            "--suitestatlevel" => options.suite_stat_level = value()?.parse()?,
            "--reportbackground" => options.report_background = value()?,
            _ => paths.push(arg.into()),
        }
    }
    let batch = load(&paths, workers)?;
    if command != "load" {
        for issue in &batch.issues {
            eprintln!(
                "{} [{}] {}",
                issue.file_path.display(),
                issue.stage,
                issue.message
            );
        }
    }
    let selected = match selection {
        Some(s) if s.is_empty() => Vec::new(),
        Some(s) => s
            .split(',')
            .map(|i| i.parse::<usize>())
            .collect::<Result<Vec<_>, _>>()?,
        None => batch.recommended(),
    };
    let first = || selected.first().copied().context("No selected candidate");
    let output = match command.as_str() {
        "load" => to_value(batch)?,
        "merge" => {
            let start = Instant::now();
            let merge = batch.merge(&selected, &target, &options)?;
            let elapsed = start.elapsed().as_secs_f64() * 1e3;
            let mut result = to_value(merge)?;
            result["merge_ms"] = json!(elapsed);
            result
        }
        "xml" => json!({"output_path":batch.export_single(first()?,&target)?}),
        "export" => json!({"output_path":batch.export_selected(&selected,&target)?}),
        "log" => json!({"output_path":batch.preview(first()?,&target,&options)?}),
        "excel" => to_value(batch.excel(&selected, &target)?)?,
        _ => bail!("Unknown command"),
    };
    println!("{output}");
    Ok(())
}
