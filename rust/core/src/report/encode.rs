//! RF 6.1.1 browser protocol. Build large keyword arrays directly in their
//! destination string instead of allocating a second tree of JSON values.
use super::{
    Options, Pages,
    format::{attribute, doc, html, link, source_name},
    read::*,
};
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::{Compress, Compression, FlushCompress};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    fmt::Write,
    path::{Path, PathBuf},
};

fn js<T: serde::Serialize>(value: T) -> String {
    serde_json::to_string(&value)
        .expect("JSON data model")
        .replace('<', "\\u003c")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}
fn elapsed(ms: i64) -> String {
    let seconds = (ms.unsigned_abs() as f64 / 1000.).round_ties_even() as u64;
    format!(
        "{}{:02}:{:02}:{:02}",
        if ms < 0 { "-" } else { "" },
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}
fn stat(c: &Counts, name: &str, ms: i64) -> Value {
    json!({"pass":c.pass,"fail":c.fail,"skip":c.skip,"label":html(name),"elapsed":elapsed(ms)})
}
#[derive(Default)]
struct Stats {
    tags: BTreeMap<String, (String, Counts)>,
    suites: Vec<Value>,
}
impl Stats {
    fn gather(&mut self, s: &Suite, id: &str, name: &str, depth: i32, limit: i32) {
        if limit <= 0 || depth <= limit {
            let mut entry = stat(&s.counts, name, s.status.elapsed);
            entry["id"] = id.into();
            entry["name"] = html(&s.name).into_owned().into();
            self.suites.push(entry);
        }
        for (i, child) in s.suites.iter().enumerate() {
            let long = if name.is_empty() {
                child.name.clone()
            } else {
                format!("{name}.{}", child.name)
            };
            self.gather(child, &format!("{id}-s{}", i + 1), &long, depth + 1, limit);
        }
        for test in &s.tests {
            for tag in &test.tags {
                let key = normalize(tag);
                if !key.starts_with("robot:") {
                    self.tags
                        .entry(key)
                        .or_insert_with(|| (tag.clone(), Counts::default()))
                        .1
                        .add(&test.status);
                }
            }
        }
    }
    fn json(run: &Run, limit: i32) -> String {
        let mut stats = Self::default();
        stats.gather(&run.suite, "s1", &run.suite.name, 1, limit);
        let tags: Vec<_> = stats
            .tags
            .into_values()
            .map(|(name, c)| stat(&c, &name, c.elapsed))
            .collect();
        let c = &run.suite.counts;
        let all = stat(
            c,
            if run.rpa { "All Tasks" } else { "All Tests" },
            c.elapsed,
        );
        js(([all], tags, stats.suites))
    }
}

#[derive(Default)]
struct Strings {
    indices: HashMap<String, usize>,
    docs: HashMap<String, usize>,
}
impl Strings {
    fn new() -> Self {
        let mut table = Self::default();
        table.intern("".into());
        table
    }
    fn intern(&mut self, value: Cow<'_, str>) -> usize {
        if let Some(&id) = self.indices.get(value.as_ref()) {
            return id;
        }
        let id = self.indices.len();
        self.indices.insert(value.into_owned(), id);
        id
    }
    fn string(&mut self, s: &str) -> usize {
        self.intern(html(s))
    }
    fn attr(&mut self, s: &str) -> usize {
        self.intern(attribute(s))
    }
    fn doc(&mut self, s: &str) -> usize {
        if s.is_empty() {
            return 0;
        }
        if let Some(&v) = self.docs.get(s) {
            return v;
        }
        let id = self.intern(doc(s).into());
        self.docs.insert(s.to_owned(), id);
        id
    }
    fn encode(self) -> Result<Vec<String>> {
        let mut strings = vec![String::new(); self.indices.len()];
        let mut zlib = Compress::new(Compression::best(), true);
        let mut bytes = Vec::new();
        for (s, id) in self.indices {
            let length = s.chars().count();
            if length > 80 {
                bytes.clear();
                bytes.reserve(s.len() + s.len() / 8 + 128);
                zlib.reset();
                let result = zlib.compress_vec(s.as_bytes(), &mut bytes, FlushCompress::Finish)?;
                ensure!(
                    result == flate2::Status::StreamEnd,
                    "incomplete zlib stream"
                );
                if bytes.len().div_ceil(3) * 4 * 11 < length * 10 {
                    strings[id] = STANDARD.encode(&bytes);
                    continue;
                }
            }
            strings[id] = format!("*{s}");
        }
        Ok(strings)
    }
}

type MessageKey = (String, usize, Option<i64>);
fn key(m: &Message) -> MessageKey {
    (m.text.clone(), m.level, m.time)
}

struct Encoder<'a> {
    options: &'a Options,
    log: Option<&'a Path>,
    report: Option<&'a Path>,
    summary: bool,
    threshold: usize,
    min: usize,
    base: Option<i64>,
    links: HashMap<MessageKey, usize>,
    table: Strings,
    outer: Option<Strings>,
    files: Vec<(PathBuf, String)>,
}

impl Encoder<'_> {
    fn time(&mut self, t: Option<i64>) -> String {
        match t {
            Some(t) => {
                let ms = (t as f64 / 1000. * 1000.) as i64;
                (ms - *self.base.get_or_insert(ms)).to_string()
            }
            None => "null".into(),
        }
    }
    fn status(&mut self, s: &Status, out: &mut String) {
        write!(out, "[{},{},{}", s.code, self.time(s.start), s.elapsed).unwrap();
        if !s.message.is_empty() {
            let index = match s.message.strip_prefix("*HTML*") {
                Some(raw) => self.table.intern(raw.trim_start().into()),
                None => self.table.string(&s.message),
            };
            write!(out, ",{index}").unwrap();
        }
        out.push(']');
    }
    fn message(&mut self, m: &Message, parent: Option<&str>, out: &mut String) {
        if let Some(parent) = parent {
            if matches!(m.level, 3 | 4) {
                let global = self.outer.as_mut().unwrap_or(&mut self.table);
                let index = global.intern(parent.into());
                self.links.insert(key(m), index);
            }
            self.min = self.min.min(m.level);
        }
        let index = if m.html {
            self.table.intern(m.text.as_str().into())
        } else {
            self.table.string(&m.text)
        };
        write!(out, "[{},{},{}", self.time(m.time), m.level, index).unwrap();
        if parent.is_none()
            && let Some(id) = self.links.get(&key(m))
        {
            write!(out, ",{id}").unwrap();
        }
        out.push(']');
    }

    fn body(
        &mut self,
        items: &[Item],
        parent: &str,
        filter: bool,
        split: bool,
        split_children: bool,
        out: &mut String,
    ) -> Result<()> {
        if self.summary {
            out.push_str("[]");
            return Ok(());
        }
        let split = split && self.options.split_log;
        let mut part = String::new();
        let data = if split {
            self.outer = Some(std::mem::replace(&mut self.table, Strings::new()));
            &mut part
        } else {
            &mut *out
        };
        data.push('[');
        let mut first = true;
        let mut k = 0;
        for item in items {
            if matches!(item,Item::Message(m) if filter && m.level<self.threshold) {
                continue;
            }
            if !first {
                data.push(',');
            }
            first = false;
            match item {
                Item::Message(m) => self.message(m, Some(parent), data),
                Item::Keyword(kw) => {
                    k += 1;
                    let t = &mut self.table;
                    write!(
                        data,
                        "[{},{},{},{},{},{},{},{},",
                        kw.kind,
                        t.attr(&kw.name),
                        t.attr(&kw.library),
                        t.string(&kw.timeout),
                        t.doc(&kw.doc),
                        t.string(&kw.args),
                        t.string(&kw.assign),
                        t.string(&kw.tags)
                    )
                    .unwrap();
                    self.status(&kw.status, data);
                    data.push(',');
                    self.body(
                        &kw.body,
                        &format!("{parent}-k{k}"),
                        kw.kind <= 2,
                        split_children,
                        false,
                        data,
                    )?;
                    data.push(']');
                }
            }
        }
        data.push(']');
        if split {
            let local = std::mem::replace(&mut self.table, self.outer.take().unwrap());
            let index = self.files.len() + 1;
            let log = self.log.unwrap();
            let filename = format!("{}-{index}.js", log.file_stem().unwrap().to_string_lossy());
            let file = log.with_file_name(&filename);
            let data = format!(
                "window.keywords{index} = {part};\nwindow.strings{index} = {};\nwindow.fileLoading.notify({});\n",
                js(local.encode()?),
                js(filename)
            );
            self.files.push((file, data));
            write!(out, "{index}").unwrap();
        }
        Ok(())
    }
    fn test(&mut self, t: &Test, id: &str, out: &mut String) -> Result<()> {
        let tab = &mut self.table;
        let tags: Vec<_> = t.tags.iter().map(|s| tab.string(s)).collect();
        write!(
            out,
            "[{},{},{},{},",
            tab.attr(&t.name),
            tab.string(&t.timeout),
            tab.doc(&t.doc),
            js(tags)
        )
        .unwrap();
        self.status(&t.status, out);
        out.push(',');
        self.body(&t.body, id, false, true, false, out)?;
        out.push(']');
        Ok(())
    }
    fn suite(&mut self, s: &Suite, id: &str, out: &mut String) -> Result<()> {
        let source = source_name(&s.source);
        let href = self
            .log
            .filter(|_| !source.is_empty() && Path::new(&source).exists())
            .map(|log| link(Path::new(&source), log.parent().unwrap_or(Path::new("."))))
            .unwrap_or_default();
        let tab = &mut self.table;
        let mut meta = Vec::new();
        for (key, value) in s.meta.values() {
            meta.push(tab.string(key));
            meta.push(tab.doc(value));
        }
        write!(
            out,
            "[{},{},{},{},{},",
            tab.attr(&s.name),
            tab.string(&source),
            tab.string(&href),
            tab.doc(&s.doc),
            js(meta)
        )
        .unwrap();
        self.status(&s.status, out);
        out.push_str(",[");
        for (i, child) in s.suites.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            self.suite(child, &format!("{id}-s{}", i + 1), out)?;
        }
        out.push_str("],[");
        for (i, test) in s.tests.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            self.test(test, &format!("{id}-t{}", i + 1), out)?;
        }
        out.push_str("],");
        self.body(&s.fixtures, id, true, false, true, out)?;
        let c = &s.counts;
        write!(out, ",[{},{},{},{}]]", c.total(), c.pass, c.fail, c.skip).unwrap();
        Ok(())
    }
    fn settings(&self, run: &Run, path: &Path) -> Value {
        let dir = path.parent().unwrap_or(Path::new("."));
        if self.summary {
            let mut colors = ["#9e9", "#f66", "#fed84f"];
            if !self.options.report_background.is_empty() {
                for (v, c) in colors
                    .iter_mut()
                    .zip(self.options.report_background.split(':'))
                {
                    *v = c;
                }
            }
            json!({"rpa":run.rpa,"title":html(&self.options.report_title),"logURL":self.log.map(|p|link(p,dir)),
                "background":{"pass":colors[0],"fail":colors[1],"skip":colors[2]}})
        } else {
            json!({"rpa":null,"title":html(&self.options.log_title),"reportURL":self.report.map(|p|link(p,dir)),
                "splitLogBase":path.file_stem().unwrap_or_default().to_string_lossy(),
                "defaultLevel":self.options.visible,"minLevel":LEVELS[self.min]})
        }
    }

    fn page(mut self, run: &Run, path: &Path, stats: &str, pages: &mut Pages) -> Result<()> {
        let mut data = String::from("window.output = {};\nwindow.output.suite = ");
        self.suite(&run.suite, "s1", &mut data)?;
        let mut errors = String::new();
        for (i, message) in run.errors.iter().enumerate() {
            if i != 0 {
                errors.push(',');
            }
            self.message(message, None, &mut errors);
        }
        data.push_str(";\nwindow.output.strings = [];\n");
        let settings = js(self.settings(run, path));
        for chunk in self.table.encode()?.chunks(9500) {
            writeln!(
                data,
                "window.output.strings = window.output.strings.concat({});",
                js(chunk)
            )
            .unwrap();
        }
        let base = self.base.unwrap_or(0);
        let now = chrono::Utc::now().timestamp_millis();
        writeln!(data,"window.output.stats = {stats};\nwindow.output.baseMillis = {base};\nwindow.output.generated = {};\nwindow.output.expand_keywords = null;",now-base).unwrap();
        if !self.summary {
            writeln!(data, "window.output.errors = [{errors}];").unwrap();
        }
        writeln!(data, "window.settings = {settings};").unwrap();
        let template = if self.summary {
            include_str!(concat!(env!("OUT_DIR"), "/report.html"))
        } else {
            include_str!(concat!(env!("OUT_DIR"), "/log.html"))
        };
        pages.files.append(&mut self.files);
        pages.files.push((
            path.to_owned(),
            template.replacen("<!-- MODEL -->", &data, 1),
        ));
        Ok(())
    }
}

pub(super) fn encode(
    run: &Run,
    log: Option<&Path>,
    report: Option<&Path>,
    options: &Options,
    pages: &mut Pages,
) -> Result<()> {
    let stats = Stats::json(run, options.suite_stat_level);
    for (summary, path) in [(false, log), (true, report)] {
        if let Some(path) = path {
            ensure!(path.file_stem().is_some(), "Invalid output filename");
            let encoder = Encoder {
                options,
                log,
                report,
                summary,
                threshold: level(&options.level)?,
                min: 7,
                base: None,
                links: HashMap::new(),
                table: Strings::new(),
                outer: None,
                files: Vec::new(),
            };
            encoder.page(run, path, &stats, pages)?;
        }
    }
    Ok(())
}
