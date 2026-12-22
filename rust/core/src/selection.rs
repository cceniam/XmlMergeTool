use super::Candidate;
use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashSet};
use std::io::Write;

#[derive(Serialize, Debug)]
pub struct Conflict {
    pub suite_key: String,
    pub winner_id: String,
    pub loser_ids: Vec<String>,
    pub reason: &'static str,
    pub winner_time_source: &'static str,
}

pub(crate) fn parse_date(value: &str) -> Option<NaiveDateTime> {
    let value = value.trim();
    if !matches!(value.len(), 17 | 19..=24) || value.starts_with("0000") {
        return None;
    }
    let dt = NaiveDateTime::parse_from_str(value, "%Y%m%d %H:%M:%S%.f").ok()?;
    (dt.and_utc().timestamp_subsec_nanos() < 1_000_000_000).then_some(dt)
}

pub fn time_label(value: Option<&str>) -> String {
    value
        .and_then(parse_date)
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(|| "—".into())
}

// Pick the chronologically first instant in a DST fold. Backends can
// deliver the two offsets in either order. RF normalizes spring gaps with
// the previous offset, just like Python's datetime.timestamp().
pub(crate) fn local_datetime(naive: NaiveDateTime) -> Option<DateTime<Local>> {
    use chrono::{Duration, LocalResult};
    match Local.from_local_datetime(&naive) {
        LocalResult::Single(time) => Some(time),
        LocalResult::Ambiguous(a, b) => Some(a.min(b)),
        LocalResult::None => Local
            .from_local_datetime(&(naive - Duration::days(1)))
            .earliest()
            .map(|d| d + Duration::days(1)),
    }
}

struct Effective {
    dt: DateTime<Local>,
    source: &'static str,
}

fn effective(c: &Candidate) -> Effective {
    for (raw, source) in [
        (&c.suite_endtime, "suite_endtime"),
        (&c.test_endtime, "test_endtime"),
    ] {
        if let Some(dt) = raw.as_deref().and_then(parse_date).and_then(local_datetime) {
            return Effective { dt, source };
        }
    }
    // Python's datetime rounds the fractional second independently.
    let mtime = c.file_mtime.max(0.);
    let us = mtime.trunc() as i64 * 1_000_000 + (mtime.fract() * 1e6).round_ties_even() as i64;
    let dt = DateTime::from_timestamp_micros(us)
        .unwrap_or_default()
        .with_timezone(&Local);
    Effective {
        dt,
        source: "file_mtime",
    }
}

fn groups(all: &[Candidate]) -> BTreeMap<&[String], Vec<&Candidate>> {
    let mut groups: BTreeMap<&[String], Vec<&Candidate>> = BTreeMap::new();
    for c in all {
        groups.entry(&c.suite_path_parts).or_default().push(c);
    }
    groups
}
fn key(parts: &[String]) -> String {
    if parts
        .iter()
        .any(|p| p.contains(" / ") || p.starts_with('['))
    {
        serde_json::to_string(parts).expect("suite paths are strings")
    } else {
        parts.join(" / ")
    }
}
pub(crate) fn suggest(all: &[Candidate]) -> (Vec<String>, Vec<Conflict>) {
    let mut winners = HashSet::new();
    let mut conflicts = Vec::new();
    for (path, group) in groups(all) {
        let winner = group
            .iter()
            .min_by_key(|c| {
                (
                    !matches!(c.status.as_str(), "PASS" | "SKIP"),
                    Reverse(effective(c).dt),
                    &c.file_path,
                    &c.candidate_id,
                )
            })
            .unwrap();
        winners.insert(&winner.candidate_id);
        if group.len() > 1 {
            conflicts.push(Conflict {
                suite_key: key(path),
                winner_id: winner.candidate_id.clone(),
                loser_ids: group
                    .iter()
                    .filter(|c| c.candidate_id != winner.candidate_id)
                    .map(|c| c.candidate_id.clone())
                    .collect(),
                reason: "status-priority-and-latest-time",
                winner_time_source: effective(winner).source,
            });
        }
    }
    (
        all.iter()
            .filter(|c| winners.contains(&c.candidate_id))
            .map(|c| c.candidate_id.clone())
            .collect(),
        conflicts,
    )
}

pub(crate) fn write_csv(
    mut out: impl Write,
    batch: &super::Batch,
    chosen: &[&Candidate],
) -> std::io::Result<()> {
    let defaults: HashSet<_> = batch.selected_ids.iter().collect();
    let chosen: HashSet<_> = chosen.iter().map(|c| &c.candidate_id).collect();
    out.write_all(b"suite_key,candidate_id,file_path,status,suite_endtime,test_endtime,effective_time,effective_time_source,default_selected,selected,decision,group_size\r\n")?;
    for (path, group) in groups(&batch.candidates) {
        let key = key(path);
        let count = group.len().to_string();
        for c in group {
            let time = effective(c);
            let default = defaults.contains(&c.candidate_id);
            let selected = chosen.contains(&c.candidate_id);
            let decision = match (selected, default) {
                (true, true) => "default-selected",
                (true, false) => "user-selected",
                (false, true) => "user-unselected-default",
                (false, false) => "filtered-out",
            };
            let row: [&str; 12] = [
                &key,
                &c.candidate_id,
                &c.file_path.to_string_lossy(),
                &c.status,
                c.suite_endtime.as_deref().unwrap_or_default(),
                c.test_endtime.as_deref().unwrap_or_default(),
                &time.dt.format("%Y-%m-%d %H:%M:%S%.6f").to_string(),
                time.source,
                if default { "yes" } else { "no" },
                if selected { "yes" } else { "no" },
                decision,
                &count,
            ];
            for (i, value) in row.iter().enumerate() {
                if i != 0 {
                    out.write_all(b",")?;
                }
                if value.contains([',', '"', '\n', '\r']) {
                    write!(out, "\"{}\"", value.replace('"', "\"\""))?;
                } else {
                    out.write_all(value.as_bytes())?;
                }
            }
            out.write_all(b"\r\n")?;
        }
    }
    out.flush()
}
