//! A growing file has no final EOF until </robot>. Give quick-xml a valid
//! UTF-8 prefix, retain only the unfinished token and check the element stack
//! ourselves across slices. Neither partial messages nor statistics are events.
use super::{Counts, index::*};
use crate::{selection::parse_date, teardown::generated_by_robot};
use anyhow::{Context, Result, bail, ensure};
use quick_xml::{
    Error, Reader, XmlVersion,
    errors::{IllFormedError, SyntaxError},
    events::{BytesRef, BytesStart, Event},
};
use std::{collections::HashMap, fs::File};

const MAX_FIELD: usize = 16 << 20;
const VERSION: XmlVersion = XmlVersion::Implicit1_0;

struct Frame {
    tag: String,
    value: Value,
}

enum Value {
    Robot,
    Ignore,
    Errors,
    Node(Id, Status),
    Field(String),
    Message {
        label: String,
        time: String,
        offset: u64,
        status: Status,
    },
}

pub(super) struct Parser {
    pub index: Index,
    pub counts: Counts,
    closed: bool,
    pub outcome: Status,
    pub title: String,
    pub first_failure: Option<Id>,
    pub fixtures: HashMap<Id, (Status, String)>,
    robot: bool,
    failed_children: HashMap<Id, Id>,
    stack: Vec<Frame>,
    pending: Vec<u8>,
    offset: u64,
}

fn reference(r: BytesRef<'_>) -> Result<char> {
    Ok(match r.as_ref() {
        "amp" => '&',
        "gt" => '>',
        "lt" => '<',
        "apos" => '\'',
        "quot" => '"',
        _ => r.resolve_char_ref()?.context("不支持自定义 XML 实体")?,
    })
}

pub(super) fn decode_body(bytes: &[u8]) -> Result<String> {
    let text = std::str::from_utf8(bytes)?;
    if !text.contains('<') {
        return Ok(quick_xml::escape::unescape(text)?.into_owned());
    }
    let mut reader = Reader::from_str(text);
    let mut out = String::new();
    loop {
        match reader.read_event()? {
            Event::Text(t) => out.push_str(&t.xml_content(VERSION)),
            Event::CData(t) => out.push_str(&t.xml_content(VERSION)),
            Event::GeneralRef(r) => out.push(reference(r)?),
            Event::Comment(_) | Event::PI(_) => (),
            Event::Eof => break,
            _ => bail!("日志正文已变化"),
        }
    }
    Ok(out)
}

type Attrs = HashMap<String, String>;
fn attr<'a>(attrs: &'a Attrs, key: &str) -> &'a str {
    attrs.get(key).map(String::as_str).unwrap_or_default()
}

fn attributes(e: &BytesStart<'_>) -> Result<Attrs> {
    let mut attrs = Attrs::new();
    for a in e.attributes() {
        let a = a?;
        attrs.insert(
            a.key.as_ref().to_string(),
            a.normalized_value(VERSION)?.into_owned(),
        );
    }
    Ok(attrs)
}

fn make_node(tag: &str, attrs: &Attrs) -> Option<(Kind, Node)> {
    let ty = attr(attrs, "type");
    let kind = match tag {
        "suite" => Kind::Suite,
        "test" => Kind::Test,
        "kw" | "for" | "iter" | "if" | "branch" | "try" | "while" | "return" | "continue"
        | "break" | "error" => Kind::Keyword,
        _ => return None,
    };
    let label = match tag {
        "kw" if ty.is_empty() => "KEYWORD".into(),
        "kw" | "branch" if !ty.is_empty() => ty.into(),
        "iter" => "ITERATION".into(),
        _ => tag.to_uppercase(),
    };
    let mut name = attr(attrs, "name").to_owned();
    let library = attr(attrs, "library");
    if !library.is_empty() {
        name = format!("{library}.{name}");
    }
    if name.is_empty() {
        name = attr(attrs, "condition").into();
    }
    let mut node = Node {
        label,
        name,
        args: attr(attrs, "flavor").into(),
        source: attr(attrs, "source").into(),
        line: attr(attrs, "line").into(),
        ..Default::default()
    };
    for key in [
        "limit",
        "mode",
        "variable",
        "pattern_type",
        "start",
        "fill",
        "on_limit",
    ] {
        if let Some(v) = attrs.get(key) {
            node.details.push_str(&format!("{key} = {v}\n"));
        }
    }
    Some((kind, node))
}

impl Parser {
    pub fn new(xml: File) -> Result<Self> {
        Ok(Self {
            index: Index::new(xml)?,
            counts: Counts::default(),
            closed: false,
            outcome: Status::Open,
            title: String::new(),
            first_failure: None,
            fixtures: HashMap::new(),
            failed_children: HashMap::new(),
            robot: false,
            stack: Vec::new(),
            pending: Vec::new(),
            offset: 0,
        })
    }

    pub fn complete(&self) -> bool {
        self.closed && self.pending.is_empty()
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Result<()> {
        ensure!(!bytes.contains(&0), "实时监听仅支持 UTF-8 XML");
        let mut data = std::mem::take(&mut self.pending);
        data.extend_from_slice(bytes);
        let valid = match std::str::from_utf8(&data) {
            Ok(text) => text,
            Err(err) if err.error_len().is_none() => {
                std::str::from_utf8(&data[..err.valid_up_to()])?
            }
            Err(_) => bail!("实时监听仅支持 UTF-8 XML"),
        };
        // Account for the UTF-8 signature in source offsets even when its
        // three bytes arrive separately. U+FEFF elsewhere is ordinary text.
        let bom = if self.offset == 0 && valid.starts_with('\u{feff}') {
            3
        } else {
            0
        };
        let mut reader = Reader::from_str(&valid[bom..]);
        reader.config_mut().check_end_names = false;
        reader.config_mut().allow_unmatched_ends = true;
        reader.config_mut().check_comments = true;
        let mut used = bom;
        loop {
            let start = self.offset + used as u64;
            let event = match reader.read_event() {
                Ok(Event::Eof) => break,
                Err(Error::Syntax(SyntaxError::InvalidBangMarkup)) if valid.len() - used > 2 => {
                    bail!("无效 XML 标记")
                }
                Err(Error::Syntax(_)) => break,
                Err(Error::IllFormed(IllFormedError::UnclosedReference))
                    if !valid[used..].contains(['<', ';']) =>
                {
                    break;
                }
                other => other.with_context(|| format!("XML 字节 {start}"))?,
            };
            used = bom + reader.buffer_position() as usize;
            let end = self.offset + used as u64;
            match event {
                Event::Start(e) => self.start(&e, end)?,
                Event::Empty(e) => {
                    self.start(&e, end)?;
                    self.end(e.name().as_ref(), end)?;
                }
                Event::End(e) => self.end(e.name().as_ref(), start)?,
                Event::GeneralRef(r) => self.text(&reference(r)?.to_string())?,
                Event::CData(t) => self.text(&t.xml_content(VERSION))?,
                Event::Text(t) => self.text(&t.xml_content(VERSION))?,
                Event::DocType(_) => bail!("实时监听不接受 DTD"),
                Event::PI(_) | Event::Comment(_) | Event::Decl(_) => (),
                Event::Eof => unreachable!(),
            }
        }
        data.drain(..used);
        ensure!(data.len() <= MAX_FIELD, "未闭合 XML 标记超过 16 MiB");
        self.pending = data;
        self.offset += used as u64;
        Ok(())
    }

    fn text(&mut self, text: &str) -> Result<()> {
        match self.stack.last_mut().map(|f| &mut f.value) {
            Some(Value::Field(s)) => {
                ensure!(s.len() + text.len() <= MAX_FIELD, "XML 字段超过 16 MiB");
                s.push_str(text);
            }
            None => ensure!(text.trim().is_empty(), "XML 根节点外存在文本"),
            _ => (),
        }
        Ok(())
    }

    fn start(&mut self, e: &BytesStart<'_>, end: u64) -> Result<()> {
        ensure!(self.stack.len() < 512, "XML 嵌套超过 512 层");
        let name = e.name();
        let tag = name.as_ref();
        let a = attributes(e)?;
        let value = match self.stack.last_mut().map(|f| &mut f.value) {
            None => {
                ensure!(!self.closed && tag == "robot", "缺少唯一的 robot 根节点");
                let schema = attr(&a, "schemaversion");
                ensure!(
                    matches!(schema, "" | "3" | "4"),
                    "不支持 XML schema {schema}，仅支持 3 和 4"
                );
                self.robot = generated_by_robot(attr(&a, "generator"));
                Value::Robot
            }
            Some(Value::Ignore) => Value::Ignore,
            Some(Value::Field(_) | Value::Message { .. }) => bail!("XML 文本中包含嵌套元素"),
            Some(Value::Robot) if tag == "errors" => Value::Errors,
            Some(Value::Robot) if tag != "suite" => Value::Ignore,
            Some(parent) if tag == "msg" => {
                if matches!(parent, Value::Errors) {
                    let id = self.index.start(
                        Kind::Errors,
                        Node {
                            label: "ERRORS".into(),
                            name: "执行期间的错误和警告".into(),
                            ..Default::default()
                        },
                    )?;
                    *parent = Value::Node(id, Status::Log);
                }
                let (label, status) = match attr(&a, "level") {
                    "FAIL" => ("FAIL", Status::Fail),
                    "ERROR" | "FATAL" | "E" => ("ERROR", Status::Error),
                    "WARN" | "W" | "WARNING" => ("WARN", Status::Warn),
                    "" => ("INFO", Status::Log),
                    other => (other, Status::Log),
                };
                Value::Message {
                    label: label.into(),
                    time: attr(&a, "timestamp").into(),
                    offset: end,
                    status,
                }
            }
            Some(Value::Node(id, status)) if tag == "status" => {
                let node = self.index.open.get_mut(id).unwrap();
                *status = match attr(&a, "status") {
                    "PASS" => Status::Pass,
                    "FAIL" => Status::Fail,
                    "SKIP" => Status::Skip,
                    "NOT RUN" => Status::NotRun,
                    _ => Status::Incomplete,
                };
                node.time = attr(&a, "starttime").into();
                node.elapsed_ms = attr(&a, "elapsedtime").parse().ok().or_else(|| {
                    let end = parse_date(attr(&a, "endtime"))?;
                    Some((end - parse_date(&node.time)?).num_milliseconds())
                });
                Value::Field(String::new())
            }
            Some(Value::Node(..))
                if matches!(
                    tag,
                    "doc" | "tag" | "arg" | "var" | "value" | "pattern" | "meta"
                ) =>
            {
                let name = attr(&a, "name");
                Value::Field(if name.is_empty() {
                    String::new()
                } else {
                    format!("{name} = ")
                })
            }
            _ => {
                if let Some((kind, node)) = make_node(tag, &a) {
                    if self.stack.len() == 1 {
                        self.title.clone_from(&node.name);
                    }
                    Value::Node(self.index.start(kind, node)?, Status::Incomplete)
                } else {
                    Value::Ignore
                }
            }
        };
        self.stack.push(Frame {
            tag: tag.into(),
            value,
        });
        Ok(())
    }

    fn end(&mut self, tag: &str, start: u64) -> Result<()> {
        let frame = self.stack.pop().context("多余的 XML 结束标签")?;
        ensure!(
            frame.tag == tag,
            "XML 标签不匹配，期望 </{}>，读到 </{tag}>",
            frame.tag
        );
        match frame.value {
            Value::Robot => {
                ensure!(
                    self.index
                        .entries
                        .first()
                        .is_some_and(|e| e.kind == Kind::Suite),
                    "未找到测试套件"
                );
                self.closed = true;
            }
            Value::Ignore | Value::Errors => (),
            Value::Message {
                label,
                time,
                offset,
                status,
            } => {
                let len = start - offset;
                ensure!(len <= MAX_FIELD as u64, "单条 XML 消息超过 16 MiB");
                let node = Node {
                    label,
                    time,
                    body: Some((offset, len as u32)),
                    ..Default::default()
                };
                let id = self.index.start(Kind::Message, node)?;
                self.finish(id, status)?;
            }
            Value::Field(text) => {
                let id = self.index.current().context("字段缺少父节点")?;
                let n = self.index.open.get_mut(&id).unwrap();
                ensure!(
                    n.args.len() + n.details.len() + text.len() <= MAX_FIELD,
                    "节点字段超过 16 MiB"
                );
                match tag {
                    "status" => n.reason = text,
                    "var" if matches!(n.label.as_str(), "ITERATION" | "FOR") => {
                        if !n.name.is_empty() {
                            n.name.push_str(", ");
                        }
                        n.name.push_str(&text);
                    }
                    "arg" | "value" | "pattern" => {
                        if !n.args.is_empty() {
                            n.args.push_str("    ");
                        }
                        n.args.push_str(&text);
                    }
                    _ if !text.is_empty() => {
                        let label = match tag {
                            "doc" => "文档",
                            "tag" => "标签",
                            "var" => "赋值",
                            _ => "元数据",
                        };
                        n.details.push_str(&format!("{label}  {text}\n"));
                    }
                    _ => (),
                }
            }
            Value::Node(id, status) => self.finish(id, status)?,
        }
        Ok(())
    }

    fn finish(&mut self, id: Id, status: Status) -> Result<()> {
        let entry = self.index.entries[id as usize];
        // Propagate only through failed branches. A surrounding PASS (e.g.
        // Run Keyword And Ignore Error) consumes its inner failure.
        let leaf = self.failed_children.remove(&id).unwrap_or(id);
        if status == Status::Fail && entry.kind != Kind::Message {
            if entry.parent != ROOT {
                self.failed_children.entry(entry.parent).or_insert(leaf);
            }
            if entry.kind == Kind::Test
                || entry.parent == ROOT
                || (self.index.entries[entry.parent as usize].kind == Kind::Suite
                    && matches!(self.index.open[&id].label.as_str(), "SETUP" | "TEARDOWN"))
            {
                self.first_failure.get_or_insert(leaf);
            }
        }
        if entry.kind == Kind::Test {
            self.counts.add(status);
        } else if entry.kind == Kind::Suite && entry.parent == ROOT {
            self.outcome = status;
        } else if self.robot
            && entry.kind == Kind::Keyword
            && matches!(status, Status::Fail | Status::Skip)
            && self.index.open[&id].label == "TEARDOWN"
            && !self.index.open[&id].name.is_empty()
            && entry.parent != ROOT
            && self.index.entries[entry.parent as usize].kind == Kind::Suite
        {
            // RF writes test statuses before executing the suite teardown.
            // SKIP supersedes even earlier failed tests within this suite.
            if status == Status::Skip
                && self
                    .first_failure
                    .is_some_and(|leaf| leaf > entry.parent && leaf < id)
            {
                self.first_failure = None;
            }
            self.fixtures
                .insert(entry.parent, (status, self.index.open[&id].reason.clone()));
            for item in &mut self.index.entries[entry.parent as usize + 1..id as usize] {
                if matches!(item.kind, Kind::Test | Kind::Suite) && item.status != Status::Skip {
                    if item.kind == Kind::Test {
                        self.counts.remove(item.status);
                        self.counts.add(status);
                    }
                    item.status = status;
                }
            }
        }
        self.index.finish(id, status)
    }
}
