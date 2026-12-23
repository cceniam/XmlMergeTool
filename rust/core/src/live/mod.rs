//! Read-only monitoring of local files and externally supplied streams.
//! Each polling turn has a byte budget so one file cannot starve other runs.
mod index;
mod parser;
mod tree;

use anyhow::{Context, Result, ensure};
pub use index::{Id, Kind, Node, Status};
use parser::Parser;
use same_file::Handle;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};
pub use tree::*;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Counts {
    pub passed: usize,
    pub failed: usize,
    pub skipped: usize,
    pub other: usize,
}
impl Counts {
    fn counter(&mut self, status: Status) -> &mut usize {
        match status {
            Status::Pass => &mut self.passed,
            Status::Fail => &mut self.failed,
            Status::Skip => &mut self.skipped,
            _ => &mut self.other,
        }
    }
    fn add(&mut self, status: Status) {
        *self.counter(status) += 1;
    }
    fn remove(&mut self, status: Status) {
        *self.counter(status) -= 1;
    }
    pub fn total(&self) -> usize {
        self.passed + self.failed + self.skipped + self.other
    }
}

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub title: String,
    pub counts: Counts,
    pub outcome: Status,
    pub nodes: usize,
    pub current: Option<Id>,
    pub active: String,
    pub first_failure: Option<Id>,
    pub consumed: u64,
    pub length: u64,
    pub complete: bool,
    pub modified: Option<SystemTime>,
    pub generation: u64,
    pub error: Option<String>,
}

impl Summary {
    pub fn catching_up(&self) -> bool {
        self.consumed < self.length && self.error.is_none()
    }
    pub fn state(&self) -> &'static str {
        if self.error.is_some() {
            "读取异常"
        } else if self.modified.is_none() && self.length == 0 {
            "等待文件"
        } else if self.catching_up() {
            "正在索引"
        } else if self.complete {
            self.outcome.label()
        } else if self.nodes == 0 {
            "等待写入"
        } else {
            "未闭合"
        }
    }
}

/// Persist positions only, never log text or searches. An appended file is
/// eligible for restoration only after its indexed prefix matches exactly.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmark {
    length: u64,
    digest: [u8; 32],
    pub anchor: Id,
}

struct Source {
    hash: Sha256,
    handle: Handle,
    head: Vec<u8>,
    tail: Vec<u8>,
    parser: Parser,
    invalid: bool,
}

const SAMPLE: usize = 4096;
impl Source {
    fn open(path: &Path, handle: Handle) -> Result<Self> {
        let xml = File::open(path)?;
        ensure!(
            Handle::from_file(xml.try_clone()?)? == handle,
            "打开时文件已替换"
        );
        Self::with_reader(handle, xml)
    }
    fn with_reader(handle: Handle, xml: File) -> Result<Self> {
        Ok(Self {
            hash: Sha256::new(),
            invalid: false,
            handle,
            head: Vec::new(),
            tail: Vec::new(),
            parser: Parser::new(xml)?,
        })
    }
    fn unchanged(&self, mut file: &File, consumed: u64) -> Result<bool> {
        let mut bytes = [0; SAMPLE];
        for (offset, expected) in [
            (0, &self.head),
            (consumed - self.tail.len() as u64, &self.tail),
        ] {
            file.seek(SeekFrom::Start(offset))?;
            file.read_exact(&mut bytes[..expected.len()])?;
            if bytes[..expected.len()] != **expected {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn append(&mut self, info: &mut Summary, budget: usize) -> Result<()> {
        self.handle
            .as_file_mut()
            .seek(SeekFrom::Start(info.consumed))?;
        let mut remaining = (info.length - info.consumed).min(budget as u64) as usize;
        let mut data = vec![0; remaining.min(256 << 10)];
        while remaining > 0 {
            let n = data.len().min(remaining);
            self.handle.as_file_mut().read_exact(&mut data[..n])?;
            self.head
                .extend_from_slice(&data[..n.min(SAMPLE - self.head.len())]);
            self.tail
                .extend_from_slice(&data[n.saturating_sub(SAMPLE)..n]);
            self.tail.drain(..self.tail.len().saturating_sub(SAMPLE));
            self.feed(info, &data[..n])?;
            remaining -= n;
        }
        Ok(())
    }

    fn feed(&mut self, info: &mut Summary, data: &[u8]) -> Result<()> {
        self.hash.update(data);
        info.consumed += data.len() as u64;
        if let Err(e) = self.parser.feed(data) {
            self.invalid = true;
            return Err(e);
        }
        Ok(())
    }
}

/// A session follows a path, not a stale descriptor. No writes to that path.
pub struct Session {
    path: PathBuf,
    source: Option<Source>,
    info: Summary,
    tree: Tree,
    resume: Option<Bookmark>,
    streamed: bool,
}
impl Session {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            source: None,
            info: Summary::default(),
            tree: Tree::default(),
            resume: None,
            streamed: false,
        }
    }
    pub fn restore(path: PathBuf, position: Option<Bookmark>) -> Self {
        Self {
            resume: position,
            ..Self::new(path)
        }
    }

    /// The key is a logical identity only. Never open it as a local path.
    pub fn stream(key: PathBuf, position: Option<Bookmark>) -> Self {
        Self {
            streamed: true,
            ..Self::restore(key, position)
        }
    }

    /// Cache the received bytes in an anonymous file. The index uses an
    /// independent read cursor for message bodies, including while offline.
    pub fn push(
        &mut self,
        offset: u64,
        length: u64,
        modified: Option<SystemTime>,
        data: &[u8],
    ) -> Result<()> {
        ensure!(self.streamed, "本地文件不能写入流数据");
        ensure!(
            self.info.consumed == offset
                && offset <= length
                && data.len() as u64 <= length - offset,
            "远程 XML 偏移不一致"
        );
        if self.source.is_none() {
            let cache = tempfile::NamedTempFile::new()?;
            let reader = cache.reopen()?;
            self.source = Some(Source::with_reader(
                Handle::from_file(cache.into_file())?,
                reader,
            )?);
        }
        let source = self.source.as_mut().unwrap();
        ensure!(!source.invalid, "请重新加载 XML");
        self.info.length = length;
        self.info.modified = modified;
        let result = (|| -> Result<()> {
            source.handle.as_file_mut().write_all(data)?;
            let mut rest = data;
            if let Some(mark) = &self.resume {
                if mark.length > length {
                    self.resume = None;
                } else if mark.length <= offset + data.len() as u64 {
                    let (prefix, suffix) = data.split_at((mark.length - offset) as usize);
                    source.feed(&mut self.info, prefix)?;
                    rest = suffix;
                    if source.hash.clone().finalize().as_slice() == mark.digest
                        && (mark.anchor as usize) < source.parser.index.entries.len()
                    {
                        self.tree.restore(&source.parser.index.entries, mark.anchor);
                    }
                    self.resume = None;
                }
            }
            source.feed(&mut self.info, rest)
        })();
        self.info.error = result.as_ref().err().map(|e| format!("{e:#}"));
        self.refresh();
        result
    }

    pub fn summary(&self) -> &Summary {
        &self.info
    }
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn reset(&mut self) {
        self.source = None;
        self.resume = None;
        self.info = Summary {
            generation: self.info.generation + 1,
            ..Default::default()
        };
        self.tree = Tree::default();
    }

    pub fn reload(&mut self) {
        self.reset();
    }

    /// Returns true when a new snapshot is available. A temporary EOF is
    /// never a failure, and a malformed suffix preserves the valid prefix.
    pub fn poll(&mut self, budget: usize) -> bool {
        if self.streamed {
            return false;
        }
        let before = self.info.clone();
        if let Err(e) = self.advance(budget) {
            self.info.complete = false;
            self.info.error = Some(format!("{e:#}"));
        }
        if before == self.info {
            return false;
        }
        self.refresh();
        true
    }
    fn refresh(&mut self) {
        if let Some(source) = &mut self.source {
            let parser = &source.parser;
            self.info.nodes = parser.index.entries.len();
            self.info.current = parser.index.current();
            self.info.first_failure = parser.first_failure;
            self.info.counts = parser.counts;
            self.info.outcome = parser.outcome;
            self.info.title.clone_from(&parser.title);
            self.info.active = parser
                .index
                .open
                .iter()
                .filter(|(id, _)| {
                    Some(**id) == self.info.current
                        || parser.index.entries[**id as usize].kind == Kind::Test
                })
                .map(|(_, n)| {
                    if n.name.is_empty() {
                        n.label.as_str()
                    } else {
                        &n.name
                    }
                })
                .collect::<Vec<_>>()
                .join(" › ");
            self.info.complete =
                self.info.error.is_none() && !self.info.catching_up() && parser.complete();
            self.tree.changed(parser, &self.info);
        }
    }

    fn advance(&mut self, budget: usize) -> Result<()> {
        let meta = match fs::metadata(&self.path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if self.source.is_some() || self.info.error.is_some() {
                    self.reset();
                }
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        };
        ensure!(meta.is_file(), "请选择 XML 文件");
        let handle = Handle::from_file(File::open(&self.path)?)?;
        let meta = handle.as_file().metadata()?;
        let modified = meta.modified().ok();
        let changed = self.info.length != meta.len() || self.info.modified != modified;
        if let Some(src) = &self.source {
            if src.handle != handle
                || meta.len() < self.info.length
                || changed
                    && (meta.len() == self.info.length
                        || self.info.error.is_some()
                        || !src.unchanged(handle.as_file(), self.info.consumed)?)
            {
                self.reset();
            } else if !changed
                && (src.invalid || (self.info.consumed == meta.len() && self.info.error.is_none()))
            {
                return Ok(());
            }
        }
        if self.source.is_none() {
            self.source = Some(Source::open(&self.path, handle)?);
        }
        self.info.length = meta.len();
        self.info.modified = modified;
        self.info.error = None;
        let src = self.source.as_mut().unwrap();
        if let Some(mark) = &self.resume {
            if mark.length <= self.info.length && mark.length > self.info.consumed {
                let n = (mark.length - self.info.consumed).min(budget as u64) as usize;
                src.append(&mut self.info, n).context("重新读取 XML 失败")?;
                if self.info.consumed < mark.length {
                    return Ok(());
                }
                if src.hash.clone().finalize().as_slice() == mark.digest
                    && (mark.anchor as usize) < src.parser.index.entries.len()
                {
                    self.tree.restore(&src.parser.index.entries, mark.anchor);
                }
                self.resume = None;
                return Ok(());
            }
            self.resume = None;
        }
        if self.info.consumed == self.info.length {
            return Ok(());
        }
        src.append(&mut self.info, budget)
            .context("读取实时 XML 失败")
    }
}
