//! Remote paths always use POSIX separators, including on Windows. Only
//! descend into literal child directories; never interpret a name as a path.
use super::{ErrorCode, Failure, Sftp, Transfer};
use std::{
    collections::{HashSet, VecDeque},
    path::Path,
    time::{Duration, Instant},
};

#[derive(Clone, Debug)]
pub struct Item {
    pub name: String,
    pub directory: bool,
    pub size: Option<u64>,
}

#[derive(Default, Debug)]
pub struct Listing {
    pub path: String,
    pub entries: Vec<Item>,
    pub error: Option<String>,
}

pub fn normalize(path: &str) -> Option<String> {
    if !path.starts_with('/') || path.contains('\\') || path.contains(char::is_control) {
        return None;
    }
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => (),
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    Some(format!("/{}", parts.join("/")))
}

pub fn parent(path: &str) -> String {
    let base = path
        .trim_end_matches('/')
        .rsplit_once('/')
        .map_or("", |p| p.0);
    if base.is_empty() {
        "/".into()
    } else {
        base.into()
    }
}

pub fn join(base: &str, name: &str) -> String {
    format!("{}/{}", base.trim_end_matches('/'), name)
}

pub fn is_output(path: &str) -> bool {
    path.rsplit('/')
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case("output.xml"))
}

fn valid_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && !name.contains(['/', '\\'])
        && !name.contains(char::is_control)
}

fn classify(error: ssh2::Error) -> Failure {
    match error.code() {
        ErrorCode::SFTP(2 | 10) => Failure::Permanent("目录不存在"),
        ErrorCode::SFTP(3) => Failure::Permanent("没有读取目录的权限"),
        ErrorCode::SFTP(4 | 8 | 19) => Failure::Permanent("无法列出该目录"),
        _ => error.into(),
    }
}

struct Cursor {
    path: String,
    handle: ssh2::File,
}

impl Cursor {
    fn open(sftp: &Sftp, path: String) -> Transfer<Self> {
        let handle = sftp.opendir(&path).map_err(classify)?;
        Ok(Self { path, handle })
    }

    // Yield regularly so a large workspace cannot monopolize the SFTP session.
    fn step(&mut self, sftp: &Sftp, mut visit: impl FnMut(Item)) -> Transfer<bool> {
        let start = Instant::now();
        for _ in 0..256 {
            let (name, mut attrs) = match self.handle.readdir() {
                Ok(pair) => pair,
                // File::readdir uses LIBSSH2_ERROR_FILE to indicate EOF.
                Err(e) if e.code() == ErrorCode::Session(-16) => return Ok(true),
                Err(e) => return Err(classify(e)),
            };
            let Some(name) = name.to_str().filter(|s| valid_name(s)) else {
                continue;
            };
            if attrs.perm.is_none_or(|mode| mode & 0o170000 == 0) {
                attrs = match sftp.lstat(Path::new(&join(&self.path, name))) {
                    Ok(attrs) => attrs,
                    Err(e) if matches!(e.code(), ErrorCode::SFTP(_)) => continue,
                    Err(e) => return Err(e.into()),
                };
            }
            if attrs.is_dir() || (attrs.is_file() && name.to_ascii_lowercase().ends_with(".xml")) {
                visit(Item {
                    name: name.into(),
                    directory: attrs.is_dir(),
                    size: attrs.size,
                });
            }
            if start.elapsed() >= Duration::from_millis(30) {
                break;
            }
        }
        Ok(false)
    }
}

pub(super) struct Browse {
    pub request: u64,
    pub listing: Listing,
    cursor: Option<Cursor>,
}
impl Browse {
    pub fn new(request: u64, path: String) -> Self {
        Self {
            request,
            listing: Listing {
                path,
                ..Default::default()
            },
            cursor: None,
        }
    }
    pub fn step(&mut self, sftp: &Sftp) -> Transfer<bool> {
        if self.cursor.is_none() {
            let path = &mut self.listing.path;
            if path.is_empty() {
                *path = sftp
                    .realpath(Path::new("."))
                    .ok()
                    .and_then(|p| p.to_str().and_then(normalize))
                    .unwrap_or_else(|| "/".into());
            }
            let Some(valid) = normalize(path) else {
                return Err(Failure::Permanent("请输入绝对路径"));
            };
            *path = valid;
            self.cursor = Some(Cursor::open(sftp, path.clone())?);
        }
        let done = self
            .cursor
            .as_mut()
            .unwrap()
            .step(sftp, |entry| self.listing.entries.push(entry))?;
        if done {
            self.listing
                .entries
                .sort_by(|a, b| b.directory.cmp(&a.directory).then(a.name.cmp(&b.name)));
        }
        Ok(done)
    }
}

/// Breadth-first, one open directory handle at a time, with overlapping
/// roots coalesced. Scans are restarted after reconnect or a root change.
#[derive(Default)]
pub(super) struct Scan {
    queue: VecDeque<String>,
    visited: HashSet<String>,
    current: Option<Cursor>,
    pub warnings: usize,
    pub first_error: Option<String>,
    pub found: Vec<String>,
}
impl Scan {
    pub fn new(roots: &[String]) -> Self {
        let mut scan = Self::default();
        for root in roots {
            if let Some(path) = normalize(root)
                && scan.visited.insert(path.clone())
            {
                scan.queue.push_back(path);
            }
        }
        scan
    }
    pub fn step(&mut self, sftp: &Sftp) -> Transfer<bool> {
        if self.current.is_none() {
            let Some(path) = self.queue.pop_front() else {
                return Ok(true);
            };
            // A directory may have been replaced by a link after readdir.
            match sftp
                .lstat(Path::new(&path))
                .map_err(classify)
                .and_then(|attrs| {
                    if attrs.is_dir() {
                        Cursor::open(sftp, path.clone())
                    } else {
                        Err(Failure::Permanent("路径不是普通目录"))
                    }
                }) {
                Ok(cursor) => self.current = Some(cursor),
                Err(Failure::Permanent(reason)) => {
                    self.warn(&path, reason);
                    return Ok(false);
                }
                Err(e) => return Err(e),
            }
        }
        let cursor = self.current.as_mut().unwrap();
        let base = cursor.path.clone();
        match cursor.step(sftp, |item| {
            let path = join(&base, &item.name);
            if item.directory {
                if self.visited.insert(path.clone()) {
                    self.queue.push_back(path);
                }
            } else if is_output(&item.name) {
                self.found.push(path);
            }
        }) {
            Ok(true) => self.current = None,
            Ok(false) => (),
            Err(Failure::Permanent(reason)) => {
                self.current = None;
                self.warn(&base, reason);
            }
            Err(e) => return Err(e),
        }
        Ok(false)
    }
    fn warn(&mut self, path: &str, reason: &str) {
        self.warnings += 1;
        self.first_error
            .get_or_insert_with(|| format!("{path} · {reason}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remote_components_stay_beneath_their_parent() {
        for invalid in [".", "..", "/etc", "one/two", "..\\outside", "bad\nname", ""] {
            assert!(!valid_name(invalid));
        }
        assert!(valid_name("构建 1"));
        assert_eq!(normalize("/a//b/../c/").as_deref(), Some("/a/c"));
        assert_eq!(parent("/a/"), "/");
        assert_eq!(parent("/"), "/");
        assert_eq!(join("/", "构建 1"), "/构建 1");
    }
}
