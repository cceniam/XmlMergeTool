//! Most RF outputs consist almost entirely of keyword bodies. During file
//! selection stream those past the parser and retain only the small skeleton
//! needed by the shared suite/test and teardown code.
use crate::xml::Fingerprint;
use anyhow::{Result, bail, ensure};
use quick_xml::{Reader, Writer, XmlVersion, events::Event};

use sha2::{Digest, Sha256};
use std::io::{self, BufReader, Read};
use std::path::Path;

struct Source {
    file: std::fs::File,
    hash: Sha256,
    nul: bool,
}
impl Read for Source {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.file.read(buf)?;
        self.hash.update(&buf[..count]);
        self.nul |= buf[..count].contains(&0);
        Ok(count)
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Outside,
    Robot,
    Suite,
    Test,
    Fixture,
    Status,
    Skip,
}
impl Scope {
    fn child(self, tag: &str) -> Self {
        use Scope::*;
        match (self, tag) {
            (Outside, "robot") => Robot,
            (Robot | Suite, "suite") => Suite,
            (Suite, "test") => Test,
            (Suite, "kw") => Fixture,
            (Test | Suite | Fixture, "status") | (Status, _) => Status,
            _ => Skip,
        }
    }
}
pub(crate) fn metadata(path: &Path) -> Result<(String, Fingerprint)> {
    let source = Source {
        file: std::fs::File::open(path)?,
        hash: Sha256::new(),
        nul: false,
    };
    let mut reader = Reader::from_reader(BufReader::with_capacity(128 * 1024, source));
    reader.config_mut().check_comments = true;
    let mut writer = Writer::new(Vec::new());
    let mut buf = Vec::with_capacity(4096);
    let mut stack = Vec::new();
    let mut root_seen = false;
    loop {
        buf.clear();
        let event = reader.read_event_into(&mut buf)?;
        let parent = stack.last().copied().unwrap_or(Scope::Outside);
        let keep = match &event {
            Event::Eof => break,
            Event::DocType(_) => bail!("DTD requires the full XML parser"),
            Event::Start(e) | Event::Empty(e) => {
                let scope = parent.child(e.name().as_ref());
                if parent == Scope::Outside {
                    ensure!(
                        !root_seen && scope == Scope::Robot,
                        "Expected a single robot root"
                    );
                    root_seen = true;
                }
                if matches!(event, Event::Start(_)) {
                    ensure!(
                        stack.len() < 512,
                        "XML nesting exceeds the supported limit (512)"
                    );
                    stack.push(scope);
                }
                if scope == Scope::Skip {
                    // Validate entity references even in discarded bodies.
                    for attribute in e.attributes() {
                        let attr = attribute?;
                        if attr.value.contains('&') {
                            attr.normalized_value(XmlVersion::Implicit1_0)?;
                        }
                    }
                }
                scope != Scope::Skip
            }
            Event::End(_) => stack.pop().is_some_and(|scope| scope != Scope::Skip),
            Event::GeneralRef(e) => {
                ensure!(
                    e.resolve_char_ref()?.is_some()
                        || matches!(e.as_ref(), "amp" | "lt" | "gt" | "quot" | "apos"),
                    "Unknown XML entity"
                );
                parent == Scope::Status
            }
            Event::Text(t) => {
                ensure!(
                    parent != Scope::Outside || t.trim().is_empty(),
                    "Text outside the root"
                );
                parent == Scope::Status
            }
            Event::CData(_) => parent == Scope::Status,
            Event::Comment(_) | Event::PI(_) | Event::Decl(_) => false,
        };
        if keep {
            writer.write_event(event)?;
        }
    }
    let source = reader.into_inner().into_inner();
    ensure!(
        !source.nul && stack.is_empty() && root_seen,
        "Incomplete XML document"
    );
    let compact = String::from_utf8(writer.into_inner())?;

    Ok((compact, source.hash.finalize().into()))
}
