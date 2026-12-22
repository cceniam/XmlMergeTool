use super::Options;
use crate::{
    selection::parse_date,
    teardown::Resolved,
    xml::{attr, child, elements, text},
};
use anyhow::{Context, Result, bail, ensure};

use roxmltree::Node;
use std::collections::BTreeMap;

pub(super) const LEVELS: [&str; 8] = [
    "TRACE", "DEBUG", "INFO", "WARN", "ERROR", "FAIL", "SKIP", "NONE",
];
pub(super) fn level(name: &str) -> Result<usize> {
    LEVELS
        .iter()
        .position(|s| *s == name)
        .with_context(|| format!("Invalid log level: {name}"))
}
pub(super) fn normalize(s: &str) -> String {
    s.chars()
        .filter(|c| *c != '_' && !c.is_whitespace() && !('\u{1c}'..='\u{1f}').contains(c))
        .flat_map(char::to_lowercase)
        .collect()
}

fn timestamp(value: &str) -> Result<Option<i64>> {
    if value.is_empty() || value == "N/A" {
        return Ok(None);
    }
    let naive = parse_date(value).with_context(|| format!("Invalid RF timestamp: {value}"))?;
    let seconds = crate::selection::local_datetime(naive)
        .map(|d| d.timestamp())
        .with_context(|| format!("RF timestamp is outside the platform time range: {value}"))?;
    if cfg!(windows) && !(0..=32_535_215_999).contains(&seconds) {
        bail!("RF timestamp is outside the platform time range: {value}");
    }
    let ms = (naive.and_utc().timestamp_subsec_micros() as f64 / 1000.).round_ties_even() as i64;
    Ok(Some(seconds * 1000 + ms))
}

#[derive(Default, Debug)]
pub(super) struct Status {
    pub code: u8,
    pub message: String,
    pub start: Option<i64>,
    pub elapsed: i64,
    timed: bool,
}
fn code(s: &str) -> Result<u8> {
    match s {
        "FAIL" => Ok(0),
        "PASS" => Ok(1),
        "SKIP" => Ok(2),
        "NOT RUN" => Ok(3),
        _ => bail!("Invalid status: {s}"),
    }
}
fn status(n: Node<'_, '_>) -> Result<Status> {
    let start = timestamp(attr(n, "starttime"))?;
    let end = timestamp(attr(n, "endtime"))?;
    Ok(Status {
        code: code(n.attribute("status").unwrap_or("FAIL"))?,
        message: text(n),
        start,
        elapsed: start.zip(end).map_or(0, |(a, b)| b - a),
        timed: start.is_some() && end.is_some(),
    })
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Counts {
    pub pass: usize,
    pub fail: usize,
    pub skip: usize,
    pub elapsed: i64,
}
impl Counts {
    pub fn total(&self) -> usize {
        self.pass + self.fail + self.skip
    }
    pub(super) fn add(&mut self, s: &Status) {
        match s.code {
            1 => self.pass += 1,
            2 => self.skip += 1,
            _ => self.fail += 1,
        }
        self.elapsed += s.elapsed;
    }
}
#[derive(Default)]
pub(super) struct Suite {
    pub name: String,
    pub source: String,
    pub doc: String,
    pub meta: BTreeMap<String, (String, String)>,
    pub status: Status,
    pub suites: Vec<Suite>,
    pub tests: Vec<Test>,
    pub fixtures: Vec<Item>,
    pub counts: Counts,
}
#[derive(Default)]
pub(super) struct Test {
    pub name: String,
    pub doc: String,
    pub timeout: String,
    pub status: Status,
    pub tags: Vec<String>,
    pub body: Vec<Item>,
}
pub(super) enum Item {
    Keyword(Box<Keyword>),
    Message(Message),
}
#[derive(Default)]
pub(super) struct Keyword {
    pub kind: u8,
    pub name: String,
    pub library: String,
    pub timeout: String,
    pub doc: String,
    pub tags: String,
    pub args: String,
    pub assign: String,
    pub status: Status,
    pub body: Vec<Item>,
}
pub(super) struct Message {
    pub text: String,
    pub level: usize,
    pub html: bool,
    pub time: Option<i64>,
}
pub(super) struct Run {
    pub suite: Suite,
    pub errors: Vec<Message>,
    pub rpa: bool,
}

fn message(n: Node<'_, '_>) -> Result<Message> {
    Ok(Message {
        text: text(n),
        level: level(n.attribute("level").unwrap_or("INFO"))?,
        html: matches!(attr(n, "html"), "true" | "yes"),
        time: timestamp(attr(n, "timestamp"))?,
    })
}
fn warn(n: Node<'_, '_>) -> bool {
    n.descendants()
        .any(|m| m.has_tag_name("msg") && matches!(attr(m, "level"), "WARN" | "ERROR"))
}
fn tag(tags: &mut BTreeMap<String, String>, node: Node<'_, '_>) {
    let label = text(node);
    let key = normalize(&label);
    if !key.is_empty() && key != "none" {
        tags.entry(key).or_insert(label);
    }
}
fn append_doc(doc: &mut String, note: &str) {
    *doc = format!("{doc}\n\n{note}").trim().to_owned()
}
const REMOVED: &str = "_Keyword data removed using --RemoveKeywords option._";

fn kind(n: Node<'_, '_>) -> Result<u8> {
    let key = match n.tag_name().name() {
        "kw" => n.attribute("type").unwrap_or("KEYWORD"),
        "iter" => "ITERATION",
        "for" => "FOR",
        "while" => "WHILE",
        "return" => "RETURN",
        "continue" => "CONTINUE",
        "break" => "BREAK",
        "error" => "ERROR",
        "branch" => n.attribute("type").unwrap_or(
            if n.parent_element().is_some_and(|p| p.has_tag_name("try")) {
                "TRY"
            } else {
                "IF"
            },
        ),
        other => bail!("Unsupported body element: {other}"),
    };
    [
        "KEYWORD",
        "SETUP",
        "TEARDOWN",
        "FOR",
        "ITERATION",
        "IF",
        "ELSE IF",
        "ELSE",
        "RETURN",
        "TRY",
        "EXCEPT",
        "FINALLY",
        "WHILE",
        "CONTINUE",
        "BREAK",
        "ERROR",
    ]
    .iter()
    .position(|v| *v == key)
    .map(|i| i as u8)
    .with_context(|| format!("Unsupported body type: {key}"))
}

impl Keyword {
    fn finish(&mut self, n: Node<'_, '_>, vars: Vec<String>, mut values: Vec<String>) {
        match n.tag_name().name() {
            "kw" => self.assign = vars.join(", "),
            "for" => {
                let mut extra = values.join(" | ");
                for key in ["start", "mode", "fill"] {
                    if let Some(v) = n.attribute(key) {
                        extra.push_str(&format!(" | {key}={v}"));
                    }
                }
                self.name = format!(
                    "{} {} [ {extra} ]",
                    vars.join(" | "),
                    n.attribute("flavor").unwrap_or("IN")
                );
            }
            "while" => {
                let mut parts = Vec::new();
                if let Some(condition) = n.attribute("condition").filter(|s| !s.is_empty()) {
                    parts.push(condition.to_owned());
                }
                for key in ["limit", "on_limit", "on_limit_message"] {
                    if let Some(v) = n.attribute(key).filter(|s| !s.is_empty()) {
                        parts.push(format!("{key}={v}"));
                    }
                }
                self.name = parts.join(" | ");
            }
            "iter" => {
                if !n.parent_element().is_some_and(|p| p.has_tag_name("while")) {
                    self.name = vars.join(", ");
                }
            }
            "branch" if n.parent_element().is_some_and(|p| p.has_tag_name("if")) => {
                self.name = attr(n, "condition").into()
            }
            "branch" => {
                if let Some(pt) = n.attribute("pattern_type").filter(|s| !s.is_empty()) {
                    values.push(format!("type={pt}"));
                }
                self.name = values.join(" | ");
                if let Some(v) = n.attribute("variable").filter(|s| !s.is_empty()) {
                    if !self.name.is_empty() {
                        self.name.push(' ');
                    }
                    self.name.push_str("AS ");
                    self.name.push_str(v);
                }
            }
            "return" | "error" => self.args = values.join(", "),
            _ => {}
        }
        if !n.has_tag_name("kw") {
            self.status.message.clear()
        }
    }
    fn clear(&mut self) {
        self.body
            .retain(|i| matches!(i,Item::Keyword(k) if k.kind==2));
        append_doc(&mut self.doc, REMOVED);
    }
}

// Interpret transformations while the XML still distinguishes fixtures,
// IF/TRY wrappers and loops. Message filtering is a later encoding step.
struct Reader<'a> {
    resolved: &'a Resolved,
    remove: &'a str,
    flatten: &'a str,
    keywords: bool,
}
impl Reader<'_> {
    fn append(
        &self,
        body: &mut Vec<Item>,
        n: Node<'_, '_>,
        clear: bool,
        depth: usize,
    ) -> Result<()> {
        match n.tag_name().name() {
            "msg" => body.push(Item::Message(message(n)?)),
            "if" | "try" => {
                for c in elements(n) {
                    match c.tag_name().name() {
                        "branch" | "msg" | "kw" => {
                            if !clear {
                                self.append(body, c, false, depth + 1)?;
                            }
                        }
                        "status" | "doc" => (),
                        other => bail!("Unsupported <{other}> inside <{}>", n.tag_name().name()),
                    }
                }
            }
            _ => body.push(Item::Keyword(self.keyword(n, clear, depth)?)),
        }
        Ok(())
    }

    fn keyword(&self, n: Node<'_, '_>, clear: bool, depth: usize) -> Result<Box<Keyword>> {
        ensure!(
            depth <= 512,
            "XML nesting exceeds the supported limit (512)"
        );
        let ty = n.tag_name().name();
        let mut kw = Box::new(Keyword {
            kind: kind(n)?,
            ..Default::default()
        });
        if ty == "kw" {
            kw.name = attr(n, "name").into();
            kw.library = attr(n, "library").into();
        }
        let clear = clear
            || (self.remove == "ALL"
                && (matches!(ty, "kw" | "for")
                    || (ty == "branch"
                        && n.parent_element().is_some_and(|p| p.has_tag_name("if")))));
        let flatten = matches!(
            (self.flatten, ty),
            ("FOR", "for") | ("WHILE", "while") | ("ITERATION", "iter")
        );
        let remove_loop = matches!((self.remove, ty), ("FOR", "for") | ("WHILE", "while"));
        let wuks = self.remove == "WUKS"
            && kw.library == "BuiltIn"
            && kw.name == "Wait Until Keyword Succeeds";
        let mut steps = Vec::new();
        let mut teardown = None;
        let mut tags = BTreeMap::new();
        let (mut vars, mut vals, mut args) = (Vec::new(), Vec::new(), Vec::new());
        for c in elements(n) {
            match c.tag_name().name() {
                "status" => kw.status = status(c)?,
                "doc" => kw.doc = text(c),
                "timeout" => kw.timeout = attr(c, "value").into(),
                "tag" => tag(&mut tags, c),
                "arg" => args.push(text(c)),
                "value" | "pattern" => vals.push(text(c)),
                "var" if ty == "iter" => vars.push(format!("{} = {}", attr(c, "name"), text(c))),
                "var" => vars.push(text(c)),
                "kw" if attr(c, "type") == "TEARDOWN" && !flatten => teardown = Some(c),
                "kw" | "if" | "for" | "try" | "while" | "return" | "break" | "continue"
                | "error" | "iter" | "msg" => {
                    if !clear {
                        steps.push(c);
                    }
                }
                other => bail!("Unsupported <{other}> inside <{ty}>"),
            }
        }
        kw.args = args.join(", ");
        kw.tags = tags.into_values().collect::<Vec<_>>().join(", ");
        kw.finish(n, vars, vals);
        if flatten {
            append_doc(&mut kw.doc, "_*Content flattened.*_");
        }
        if clear {
            append_doc(&mut kw.doc, REMOVED);
        }
        let mut removed = 0;
        let mut remaining = steps.iter().filter(|s| !s.has_tag_name("msg")).count();
        let passed =
            |step: Node<'_, '_>| child(step, "status").is_some_and(|s| attr(s, "status") == "PASS");
        let keep = if wuks
            && steps
                .iter()
                .rev()
                .find(|s| !s.has_tag_name("msg"))
                .is_some_and(|s| passed(*s))
        {
            2
        } else {
            1
        };
        for c in steps {
            if !c.has_tag_name("msg") {
                remaining -= 1;
                if flatten
                    && matches!(
                        c.tag_name().name(),
                        "kw" | "for" | "while" | "iter" | "if" | "try"
                    )
                {
                    for m in c.descendants().filter(|m| m.has_tag_name("msg")) {
                        kw.body.push(Item::Message(message(m)?));
                    }
                    continue;
                }
                if (wuks || (remove_loop && passed(c))) && remaining >= keep && !warn(c) {
                    removed += 1;
                    continue;
                }
            }
            self.append(&mut kw.body, c, false, depth + 1)?;
        }
        if removed != 0 {
            let which = if remove_loop { "passing" } else { "failing" };
            let plural = if removed > 1 { "s" } else { "" };
            append_doc(
                &mut kw.doc,
                &format!("_{removed} {which} step{plural} removed using --RemoveKeywords option._"),
            );
        }
        if let Some(td) = teardown.filter(|td| !attr(*td, "name").is_empty()) {
            // Removing a keyword's contents leaves its own teardown intact.
            let nested = Self {
                remove: if clear { "" } else { self.remove },
                ..*self
            };
            kw.body
                .push(Item::Keyword(nested.keyword(td, false, depth + 1)?));
        }
        Ok(kw)
    }

    fn test(&self, n: Node<'_, '_>, depth: usize) -> Result<Test> {
        let mut test = Test {
            name: attr(n, "name").into(),
            ..Default::default()
        };
        let mut tags = BTreeMap::new();
        let (mut setup, mut teardown) = (None, None);
        let mut body = Vec::new();
        for c in elements(n) {
            match c.tag_name().name() {
                "doc" => test.doc = text(c),
                "tag" => tag(&mut tags, c),
                "timeout" => test.timeout = attr(c, "value").into(),
                "status" => test.status = status(c)?,
                "kw" if attr(c, "type") == "SETUP" => setup = Some(c),
                "kw" if attr(c, "type") == "TEARDOWN" => teardown = Some(c),
                "kw" | "if" | "for" | "try" | "while" | "return" | "break" | "continue"
                | "error" | "msg" => body.push(c),
                other => bail!("Unsupported <{other}> inside <test>"),
            }
        }
        if let Some((state, reason)) = self.resolved.tests.get(&n.id()) {
            test.status.code = code(state)?;
            test.status.message = reason.clone();
        }
        test.tags = tags.into_values().collect();
        if self.keywords {
            let clear = self.remove == "PASSED" && test.status.code == 1 && !warn(n);
            let named = |k: &Node<'_, '_>| !attr(*k, "name").is_empty();
            if let Some(c) = setup.filter(named) {
                self.append(&mut test.body, c, false, depth + 1)?;
            }
            for c in body {
                self.append(&mut test.body, c, clear, depth + 1)?;
            }
            if let Some(c) = teardown.filter(named) {
                self.append(&mut test.body, c, false, depth + 1)?;
            }
        }
        Ok(test)
    }

    fn suite(&self, suite: &mut Suite, n: Node<'_, '_>, depth: usize) -> Result<()> {
        ensure!(
            depth <= 512,
            "XML nesting exceeds the supported limit (512)"
        );
        suite.name = attr(n, "name").into();
        suite.source = attr(n, "source").into();
        let mut fixtures: [Option<Box<Keyword>>; 2] = [None, None];
        for c in elements(n) {
            match c.tag_name().name() {
                "doc" => suite.doc = text(c),
                "meta" => {
                    let key = attr(c, "name");
                    suite
                        .meta
                        .entry(normalize(key))
                        .or_insert_with(|| (key.into(), String::new()))
                        .1 = text(c);
                }
                "status" => suite.status = status(c)?,
                "test" => suite.tests.push(self.test(c, depth + 1)?),
                "suite" => {
                    let mut child = Suite::default();
                    self.suite(&mut child, c, depth + 1)?;
                    suite.suites.push(child);
                }
                "kw" => {
                    if !self.keywords {
                        continue;
                    }
                    let role = attr(c, "type");
                    let td = role == "TEARDOWN"
                        || (role.is_empty()
                            && (!suite.suites.is_empty() || !suite.tests.is_empty()));
                    let fixture = &mut fixtures[td as usize];
                    let mut item = self.keyword(c, false, depth + 1)?;
                    if role.is_empty() {
                        let wrapper = fixture.get_or_insert_with(|| {
                            Box::new(Keyword {
                                kind: if td { 2 } else { 1 },
                                name: if td {
                                    "Implicit teardown"
                                } else {
                                    "Implicit setup"
                                }
                                .into(),
                                status: Status {
                                    code: 1,
                                    ..Default::default()
                                },
                                ..Default::default()
                            })
                        });
                        wrapper.body.push(Item::Keyword(item));
                    } else {
                        if let Some(previous) = fixture.take() {
                            item.body.splice(0..0, previous.body);
                        }
                        *fixture = Some(item);
                    }
                }
                other => bail!("Unsupported <{other}> inside <suite>"),
            }
        }
        for fixture in fixtures
            .into_iter()
            .flatten()
            .filter(|kw| !kw.name.is_empty())
        {
            suite.fixtures.push(Item::Keyword(fixture));
        }
        Ok(())
    }
}

fn has_warning(body: &[Item]) -> bool {
    body.iter().any(|item| match item {
        Item::Message(m) => matches!(m.level, 3 | 4),
        Item::Keyword(k) => has_warning(&k.body),
    })
}
fn calculate(suite: &mut Suite, trim: bool) {
    let mut elapsed = 0;
    let counts = &mut suite.counts;
    for child in &mut suite.suites {
        calculate(child, trim);
        counts.pass += child.counts.pass;
        counts.fail += child.counts.fail;
        counts.skip += child.counts.skip;
        counts.elapsed += child.counts.elapsed;
        elapsed += child.status.elapsed;
    }
    for test in &suite.tests {
        counts.add(&test.status);
        elapsed += test.status.elapsed;
    }
    for fixture in &mut suite.fixtures {
        if let Item::Keyword(k) = fixture {
            elapsed += k.status.elapsed;
            if trim && counts.fail == 0 && !has_warning(&k.body) {
                k.clear();
            }
        }
    }
    suite.status.code = if counts.fail > 0 {
        0
    } else if counts.pass > 0 {
        1
    } else {
        2
    };
    if !suite.status.timed {
        suite.status.elapsed = elapsed;
    }
}

pub(super) fn read(root: Node<'_, '_>, options: &Options, keywords: bool) -> Result<Run> {
    let reader = Reader {
        resolved: &Resolved::for_root(root)?,
        keywords,
        remove: &options.remove_keywords.trim().to_ascii_uppercase(),
        flatten: &options.flatten_keywords.trim().to_ascii_uppercase(),
    };
    let mut suite = Suite::default();
    let mut errors = Vec::new();
    for c in elements(root) {
        match c.tag_name().name() {
            "suite" => reader.suite(&mut suite, c, 0)?,
            "statistics" => (),
            "errors" => {
                for m in elements(c) {
                    ensure!(m.has_tag_name("msg"), "Invalid <errors> element");
                    errors.push(message(m)?);
                }
            }
            other => bail!("Unsupported <{other}> inside <robot>"),
        }
    }
    calculate(&mut suite, reader.remove == "PASSED");
    ensure!(suite.counts.total() != 0, "Suite contains no tests");
    Ok(Run {
        suite,
        errors,
        rpa: attr(root, "rpa") == "true",
    })
}
