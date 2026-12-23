//! Node ids are preorder positions, independent of expansion and filtering.
//! Keep the small navigation table in RAM. Only open nodes need mutable data.
//! Closed nodes go to an anonymous, disposable disk index. A message points
//! back into the read-only XML, so large bodies aren't copied to the index.
use super::parser::decode_body;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufRead, BufReader, BufWriter, Read, Seek, Write},
};

pub type Id = u32;
pub const ROOT: Id = Id::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Suite,
    Test,
    Keyword,
    Message,
    Errors,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Open,
    Pass,
    Fail,
    Skip,
    NotRun,
    Incomplete,
    Warn,
    Error,
    Log,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "…",
            Self::Pass => "PASS",
            Self::Fail => "FAIL",
            Self::Skip => "SKIP",
            Self::NotRun => "NOT RUN",
            Self::Incomplete => "未完成",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
            Self::Log => "",
        }
    }
    pub fn failed(self) -> bool {
        matches!(self, Self::Fail | Self::Error)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Entry {
    pub parent: Id,
    pub depth: u16,
    pub kind: Kind,
    pub status: Status,
    offset: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Node {
    pub label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub args: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub details: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reason: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub line: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub time: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) body: Option<(u64, u32)>,
}

impl Node {
    pub fn text(&self) -> String {
        let duration = self
            .elapsed_ms
            .map(|v| format!("{v} ms"))
            .unwrap_or_default();
        [
            self.label.as_str(),
            &self.name,
            &self.args,
            &self.details,
            &self.reason,
            &self.source,
            &self.time,
            &duration,
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
    }
    pub(super) fn matches(&self, query: &str) -> bool {
        [
            &self.name,
            &self.args,
            &self.details,
            &self.reason,
            &self.source,
            &self.label,
        ]
        .iter()
        .any(|s| s.to_lowercase().contains(query))
    }
}

pub(super) struct Index {
    pub entries: Vec<Entry>,
    pub open: BTreeMap<Id, Node>,
    writer: BufWriter<File>,
    reader: BufReader<File>,
    xml: BufReader<File>,
    size: u64,
    buffer: Vec<u8>,
}

impl Index {
    pub fn new(xml: File) -> Result<Self> {
        let file = tempfile::NamedTempFile::new()?;
        let reader = BufReader::with_capacity(64 * 1024, file.reopen()?);
        Ok(Self {
            entries: Vec::new(),
            open: BTreeMap::new(),
            writer: BufWriter::with_capacity(64 * 1024, file.into_file()),
            reader,
            xml: BufReader::with_capacity(64 * 1024, xml),
            size: 0,
            buffer: Vec::new(),
        })
    }

    pub fn start(&mut self, kind: Kind, node: Node) -> Result<Id> {
        let id = Id::try_from(self.entries.len())?;
        ensure!(id != ROOT, "日志节点数量超过限制");
        self.entries.push(Entry {
            parent: self.current().unwrap_or(ROOT),
            depth: self.open.len() as u16,
            kind,
            status: Status::Open,
            offset: 0,
        });
        self.open.insert(id, node);
        Ok(id)
    }

    pub fn current(&self) -> Option<Id> {
        self.open.last_key_value().map(|(&id, _)| id)
    }

    pub fn finish(&mut self, id: Id, status: Status) -> Result<()> {
        let node = &self.open[&id];
        self.buffer.clear();
        serde_json::to_writer(&mut self.buffer, node)?;
        self.buffer.push(b'\n');
        self.writer.write_all(&self.buffer)?;
        let entry = &mut self.entries[id as usize];
        entry.status = status;
        entry.offset = self.size;
        self.size += self.buffer.len() as u64;
        self.open.remove(&id);
        Ok(())
    }

    pub fn read(&mut self, id: Id) -> Result<Node> {
        if let Some(node) = self.open.get(&id) {
            return Ok(node.clone());
        }
        self.writer.flush()?;
        let entry = self.entries.get(id as usize).context("日志节点已失效")?;
        seek(&mut self.reader, entry.offset)?;
        self.buffer.clear();
        self.reader.read_until(b'\n', &mut self.buffer)?;
        let mut node: Node = serde_json::from_slice(&self.buffer)?;
        if let Some((start, len)) = node.body {
            seek(&mut self.xml, start)?;
            self.buffer.resize(len as usize, 0);
            self.xml.read_exact(&mut self.buffer)?;
            node.name = decode_body(&self.buffer)?;
        }
        Ok(node)
    }
}

fn seek(file: &mut BufReader<File>, offset: u64) -> Result<()> {
    let at = file.stream_position()?;
    file.seek_relative(offset as i64 - at as i64)?;
    Ok(())
}
