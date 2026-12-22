use crate::Batch;
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::{NamedTempFile, TempDir, TempPath};

pub(crate) fn protect(path: &Path, inputs: &[PathBuf]) -> Result<()> {
    let exists = path.try_exists()?;
    for input in inputs {
        ensure!(
            path != input
                && !(exists && input.try_exists()? && same_file::is_same_file(path, input)?),
            "导出路径不能覆盖源 XML 文件: {}",
            path.display()
        );
    }
    Ok(())
}

/// Only the interactive desktop supplies a handler. Callers passing a path
/// directly (including both CLIs) always get ordinary filesystem errors.
pub trait OutputWriter: Send + Sync {
    /// Once authorized, keep using the current writer for subsequent exports.
    fn active_for(&self, directory: &Path) -> bool;
    fn publish(&self, files: &[StagedFile]) -> Result<()>;
}

pub struct StagedFile {
    pub source: TempPath,
    pub target: PathBuf,
    pub replace: bool,
}

#[derive(Clone, Copy)]
pub struct Destination<'a> {
    pub path: &'a Path,
    pub writer: Option<&'a dyn OutputWriter>,
}

impl<'a, P: AsRef<Path> + ?Sized> From<&'a P> for Destination<'a> {
    fn from(path: &'a P) -> Self {
        Self {
            path: path.as_ref(),
            writer: None,
        }
    }
}

impl Destination<'_> {
    fn try_local<T>(
        &self,
        dir: &Path,
        create: impl FnOnce() -> io::Result<T>,
    ) -> io::Result<Option<T>> {
        if self.writer.is_some_and(|w| w.active_for(dir)) {
            return Ok(None);
        }
        match create() {
            Err(e) if self.writer.is_some() && denied(&e) => Ok(None),
            result => result.map(Some),
        }
    }
}

fn denied(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied
        || (cfg!(windows) && matches!(error.raw_os_error(), Some(740 | 1314)))
}

fn deliver(
    files: Vec<StagedFile>,
    writer: Option<&dyn OutputWriter>,
    staged_locally: bool,
    inputs: &[PathBuf],
) -> Result<()> {
    for file in &files {
        protect(&file.target, inputs)?;
        ensure!(
            file.replace || !occupied(&file.target),
            "输出文件已存在: {}",
            file.target.display()
        );
    }
    if !staged_locally {
        return writer.context("缺少输出目录的写入权限")?.publish(&files);
    }
    let mut files = files.into_iter();
    while let Some(file) = files.next() {
        let result = if file.replace {
            file.source.persist(&file.target)
        } else {
            file.source.persist_noclobber(&file.target)
        };
        if let Err(e) = result {
            if let Some(handler) = writer.filter(|_| denied(&e.error)) {
                let mut remaining = vec![StagedFile {
                    source: e.path,
                    ..file
                }];
                remaining.extend(files);
                return handler.publish(&remaining);
            }
            return Err(e.error.into());
        }
    }
    Ok(())
}

pub(crate) fn atomic(
    destination: Destination<'_>,
    inputs: &[PathBuf],
    write: impl FnOnce(&mut fs::File) -> Result<()>,
) -> Result<PathBuf> {
    ensure!(
        !destination.path.as_os_str().is_empty(),
        "请选择有效的导出路径。"
    );
    let path = std::path::absolute(destination.path)?;
    protect(&path, inputs)?;
    let replace = path.try_exists()?;
    let dir = path.parent().context("缺少输出目录")?;
    let (mut stage, local) = match destination.try_local(dir, || {
        fs::create_dir_all(dir)?;
        NamedTempFile::new_in(dir)
    })? {
        Some(file) => (file, true),
        None => (NamedTempFile::new()?, false),
    };
    write(stage.as_file_mut())?;
    stage.flush()?;
    let file = StagedFile {
        source: stage.into_temp_path(),
        target: path.clone(),
        replace,
    };
    deliver(vec![file], destination.writer, local, inputs)?;
    Ok(path)
}

pub(crate) struct Slot<'a> {
    pub key: String,
    pub stage: TempDir,
    pub dir: PathBuf,
    local: bool,
    writer: Option<&'a dyn OutputWriter>,
    files: Vec<StagedFile>,
}
impl<'a> Slot<'a> {
    /// An exclusive staging directory also reserves a name across processes.
    /// Keep choosing names relative to the final directory even if staging
    /// has to use the user's temporary folder.
    pub fn reserve(
        destination: Destination<'a>,
        base: &str,
        occupied: impl Fn(&Path, &str) -> Result<bool>,
    ) -> Result<Self> {
        ensure!(!destination.path.as_os_str().is_empty(), "请选择输出目录。");
        let dir = std::path::absolute(destination.path)?;
        let writer = destination.writer;
        let mut local = destination
            .try_local(&dir, || fs::create_dir_all(&dir))?
            .is_some();
        for seq in 1u32.. {
            let key = if seq == 1 {
                base.into()
            } else {
                format!("{base}-{seq}")
            };
            if occupied(&dir, &key)? {
                continue;
            }
            let stage = loop {
                let parent = if local {
                    dir.clone()
                } else {
                    std::env::temp_dir()
                };
                let prefix = if local {
                    format!(".merge-{key}")
                } else {
                    use std::hash::{DefaultHasher, Hash, Hasher};
                    let mut h = DefaultHasher::new();
                    dir.hash(&mut h);
                    format!(".xml-merge-{:016x}-{key}", h.finish())
                };
                match tempfile::Builder::new()
                    .prefix(&prefix)
                    .rand_bytes(0)
                    .tempdir_in(parent)
                {
                    Err(e) if local && denied(&e) && writer.is_some() => local = false,
                    other => break other,
                }
            };
            let stage = match stage {
                Ok(stage) => stage,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            };
            if !occupied(&dir, &key)? {
                return Ok(Self {
                    key,
                    stage,
                    dir,
                    local,
                    writer,
                    files: Vec::new(),
                });
            }
        }
        bail!("无法保留输出文件名")
    }

    /// Register only outputs generated by this operation. A directory scan
    /// could pick up a scratch XML or an unrelated file for privileged copying.
    pub fn output(&mut self, name: impl AsRef<Path>) -> Result<PathBuf> {
        let source = self.stage.path().join(&name);
        self.files.push(StagedFile {
            source: TempPath::try_from_path(&source)?,
            target: self.dir.join(name),
            replace: false,
        });
        Ok(source)
    }

    pub fn publish(mut self, batch: &Batch) -> Result<()> {
        // Make split files visible before the page that refers to them.
        self.files
            .sort_by_key(|f| f.target.extension().is_some_and(|s| s == "html"));
        deliver(self.files, self.writer, self.local, &batch.input_paths)
    }
}

pub(crate) fn occupied(path: &Path) -> bool {
    path.exists() || path.is_symlink()
}
pub(crate) fn has_parts(dir: &Path, stem: &str, sources: &[PathBuf]) -> Result<bool> {
    if !dir.try_exists()? {
        return Ok(false);
    }
    let prefix = format!("{}-", stem.to_ascii_lowercase());
    let mut found = false;
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        if let Some(index) = name
            .strip_prefix(&prefix)
            .and_then(|s| s.strip_suffix(".js"))
            && !index.is_empty()
            && index.bytes().all(|b| b.is_ascii_digit())
        {
            protect(&path, sources)?;
            found = true;
        }
    }
    Ok(found)
}

/// Stage all standalone CLI output beside its destination. A shared suffix
/// lets the target filesystem catch case/normalization aliases of new files.
pub(crate) fn publish_reports(files: Vec<(PathBuf, String)>, input: &Path) -> Result<()> {
    let mut staged = Vec::new();
    let mut identities = std::collections::HashSet::new();
    let mut suffix = None;
    for (target, content) in files {
        let target = std::path::absolute(target)?;
        let dir = target.parent().context("Missing report directory")?;
        fs::create_dir_all(dir)?;
        if target.is_dir() {
            return Err(io::Error::other(format!(
                "Output path is a directory: {}",
                target.display()
            ))
            .into());
        }
        protect(&target, &[input.to_owned()])?;
        if target.exists() {
            ensure!(
                identities.insert(same_file::Handle::from_path(&target)?),
                "Log, report and split files must have different output paths"
            );
        }
        let suffix = suffix.get_or_insert_with(|| {
            format!(
                ".tmp-{}-{}",
                std::process::id(),
                chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
            )
        });
        let mut name = target.as_os_str().to_owned();
        name.push(&*suffix);
        let path = PathBuf::from(name);
        let mut file = match fs::File::create_new(&path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                bail!("Log, report and split files must have different output paths")
            }
            other => other?,
        };
        let pending = TempPath::try_from_path(path)?;
        file.write_all(content.as_bytes())?;
        file.flush()?;
        staged.push((pending, target));
    }
    drop(identities);
    for (temp, target) in staged {
        temp.persist(target).map_err(|e| e.error)?;
    }
    Ok(())
}
