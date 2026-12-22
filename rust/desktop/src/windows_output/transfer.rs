//! The elevated side never opens input XML, reads a user-supplied source
//! path, or executes a command. It only accepts the bytes of finished exports.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf, Prefix},
};
use tempfile::NamedTempFile;
use xml_merge_core::StagedFile;

type Reply = std::result::Result<(), String>;
const HEADER_LIMIT: usize = 16 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
pub(super) struct Plan {
    directory: PathBuf,
    entries: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    name: String,
    size: u64,
    replace: bool,
}

pub(super) fn local_path(directory: &Path) -> bool {
    let mut parts = directory.components();
    matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        && parts.next() == Some(Component::RootDir)
        && parts.all(|part| matches!(part, Component::Normal(_)))
}

fn allowed(name: &str, replace: bool) -> bool {
    if name.contains(['/', '\\', ':', '\0']) || name.chars().any(char::is_control) {
        return false;
    }
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    if stem.is_empty() {
        return false;
    }
    if ext.eq_ignore_ascii_case("xml") || ext.eq_ignore_ascii_case("xlsx") {
        return true;
    }
    // Automatically generated reports, CSVs and split chunks never replace a file.
    if replace {
        return false;
    }
    let numbered = |s: &str| {
        !s.is_empty()
            && s.split('-')
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
    };
    let log = stem.strip_prefix("log-").is_some_and(numbered)
        || stem.strip_prefix("single-log-").is_some_and(numbered);
    match ext {
        "html" => log || stem == "single-log" || stem.strip_prefix("report-").is_some_and(numbered),
        "csv" => stem.strip_prefix("conflict_report-").is_some_and(numbered),
        "js" => log,
        _ => false,
    }
}

impl Plan {
    pub fn new(files: &[StagedFile]) -> Result<Self> {
        let dir = files
            .first()
            .and_then(|f| f.target.parent())
            .context("缺少输出目录")?;
        let mut entries = Vec::with_capacity(files.len());
        for file in files {
            ensure!(file.target.parent() == Some(dir), "写入目录不一致");
            let name = file
                .target
                .file_name()
                .and_then(|n| n.to_str())
                .context("无效的输出文件名")?;
            let metadata = fs::symlink_metadata(&file.source)?;
            ensure!(metadata.is_file(), "暂存结果已变化");
            entries.push(Entry {
                name: name.to_owned(),
                size: metadata.len(),
                replace: file.replace,
            });
        }
        let plan = Self {
            directory: dir.to_owned(),
            entries,
        };
        plan.validate()?;
        Ok(plan)
    }

    fn validate(&self) -> Result<u64> {
        ensure!(
            local_path(&self.directory),
            "仅能为本机输出目录申请管理员权限"
        );
        ensure!(!self.entries.is_empty(), "没有待写入的文件");
        let mut names = HashSet::new();
        let mut length = 0u64;
        for entry in &self.entries {
            ensure!(
                allowed(&entry.name, entry.replace)
                    && (!entry.replace || self.entries.len() == 1)
                    && names.insert(entry.name.to_lowercase()),
                "无效或重复的输出文件名"
            );
            length = length.checked_add(entry.size).context("结果文件过大")?;
        }
        Ok(length)
    }

    pub fn send(&self, pipe: &mut File, files: &[StagedFile]) -> Result<Reply> {
        frame(pipe, self)?;
        for (entry, file) in self.entries.iter().zip(files) {
            let mut input = File::open(&file.source)?.take(entry.size);
            ensure!(
                io::copy(&mut input, pipe)? == entry.size,
                "暂存文件读取不完整"
            );
        }
        receive(pipe)?.context("管理员写入进程未返回结果")
    }

    fn store(&self, input: &mut impl Read) -> Result<()> {
        fs::create_dir_all(&self.directory)?;
        let mut pending = Vec::with_capacity(self.entries.len());
        for entry in &self.entries {
            let target = self.directory.join(&entry.name);
            if target.try_exists()? || target.is_symlink() {
                ensure!(
                    entry.replace && fs::symlink_metadata(&target)?.is_file(),
                    "不能覆盖已有文件或链接 {}",
                    target.display()
                );
            }
            let mut temp = NamedTempFile::new_in(&self.directory)?;
            let mut data = input.take(entry.size);
            ensure!(
                io::copy(&mut data, &mut temp)? == entry.size,
                "接收到的文件不完整"
            );
            temp.flush()?;
            pending.push((temp.into_temp_path(), target, entry.replace));
        }
        // No final files become visible until the complete batch has arrived.
        for (temp, path, replace) in pending {
            if replace {
                temp.persist(&path)?;
            } else {
                temp.persist_noclobber(&path)?;
            }
        }
        Ok(())
    }
}

fn frame(output: &mut impl Write, value: &impl Serialize) -> Result<()> {
    let data = serde_json::to_vec(value)?;
    ensure!(data.len() <= HEADER_LIMIT, "写入清单过大");
    output.write_all(&(data.len() as u32).to_le_bytes())?;
    output.write_all(&data)?;
    Ok(())
}

fn receive<T: DeserializeOwned>(input: &mut impl Read) -> Result<Option<T>> {
    let mut size = [0u8; 4];
    if let Err(e) = input.read_exact(&mut size) {
        if matches!(
            e.kind(),
            io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe
        ) {
            return Ok(None);
        }
        return Err(e.into());
    }
    let size = u32::from_le_bytes(size) as usize;
    ensure!(size <= HEADER_LIMIT, "无效的写入清单长度");
    let mut data = vec![0; size];
    input.read_exact(&mut data)?;
    Ok(Some(serde_json::from_slice(&data)?))
}

pub(super) fn serve(mut pipe: File) -> Result<()> {
    while let Some(plan) = receive::<Plan>(&mut pipe)? {
        let mut payload = Read::by_ref(&mut pipe).take(plan.validate()?);
        let reply: Reply = plan
            .store(&mut payload)
            .map_err(|e| format!("无法写入 {}。{e:#}", plan.directory.display()));
        // Drain the remaining data on a disk/ACL error before sending the
        // response. This keeps the next request on the same frame boundary.
        io::copy(&mut payload, &mut io::sink())?;
        ensure!(payload.limit() == 0, "主窗口已断开");
        frame(&mut pipe, &reply)?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn entry(name: &str, size: u64, replace: bool) -> Entry {
        Entry {
            name: name.to_owned(),
            size,
            replace,
        }
    }

    #[test]
    fn only_application_output_names_and_local_destinations_are_accepted() {
        for name in [
            "结果.xml",
            "明细.XLSX",
            "log-20261222-132000.html",
            "conflict_report-20261222-132000-2.csv",
            "report-20261222-132000.html",
            "single-log.html",
            "single-log-1.js",
            "single-log-2-3.js",
            "log-20261222-132000-1.js",
        ] {
            assert!(allowed(name, false), "{name}");
        }
        for name in [
            "",
            ".xml",
            "../test.xml",
            r"..\test.xlsx",
            "a.xml:b.xml",
            "run.exe",
            "a.js",
            "file.log",
            "log-a.html",
            "log-1.js.exe",
            "evil\0.xml",
        ] {
            assert!(!allowed(name, false), "{name}");
        }
        assert!(!allowed("single-log-2.html", true));
        assert!(!allowed("log-123-1.js", true));
        for path in [
            r"\\host\share",
            r"\\.\pipe\writer",
            r"relative",
            r"C:\folder\..\test",
            r"C:drive-relative",
        ] {
            assert!(!local_path(Path::new(path)), "{path}");
        }
        let plan = Plan {
            directory: PathBuf::from(r"C:\test"),
            entries: vec![entry("1.xml", 1, false), entry("1.XML", 2, false)],
        };
        assert!(plan.validate().is_err());
    }

    #[test]
    fn partial_transfers_and_collisions_do_not_publish_a_batch() {
        let dir = tempdir().unwrap();
        let plan = Plan {
            directory: dir.path().into(),
            entries: vec![entry("first.xml", 3, false), entry("log-1.html", 4, false)],
        };
        assert_eq!(plan.validate().unwrap(), 7);
        assert!(plan.store(&mut &b"abcd"[..]).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        let page = dir.path().join("log-1.html");
        fs::write(&page, b"old").unwrap();
        assert!(plan.store(&mut &b"abcdefg"[..]).is_err());
        assert_eq!(fs::read(&page).unwrap(), b"old");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        fs::remove_file(&page).unwrap();
        plan.store(&mut &b"abcdefg"[..]).unwrap();
        assert_eq!(fs::read(dir.path().join("first.xml")).unwrap(), b"abc");
        assert_eq!(fs::read(page).unwrap(), b"defg");
    }

    #[test]
    fn writer_preserves_only_explicit_overwrite_and_rejects_invalid_frames() {
        let dir = tempdir().unwrap();
        let target = dir.path().join("已有文件.xlsx");
        fs::write(&target, b"prior").unwrap();
        let mut plan = Plan {
            directory: dir.path().into(),
            entries: vec![entry("已有文件.xlsx", 4, true)],
        };
        let mut buf = Vec::new();
        frame(&mut buf, &plan).unwrap();
        let decoded = receive::<Plan>(&mut buf.as_slice()).unwrap().unwrap();
        assert_eq!(decoded.validate().unwrap(), 4);
        decoded.store(&mut &b"next"[..]).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"next");
        plan.entries.push(entry("other.xml", 5, false));
        assert!(plan.validate().is_err());
        assert!(receive::<Plan>(&mut &u32::MAX.to_le_bytes()[..]).is_err());
        assert!(receive::<Plan>(&mut &buf[..buf.len() - 2]).is_err());
        assert!(receive::<Plan>(&mut io::empty()).unwrap().is_none());
    }
}
