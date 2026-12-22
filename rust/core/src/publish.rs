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

pub(crate) fn atomic(
    path: &Path,
    inputs: &[PathBuf],
    write: impl FnOnce(&mut fs::File) -> Result<()>,
) -> Result<PathBuf> {
    ensure!(!path.as_os_str().is_empty(), "请选择有效的导出路径。");
    let path = std::path::absolute(path)?;
    protect(&path, inputs)?;
    let dir = path.parent().context("缺少输出目录")?;
    fs::create_dir_all(dir)?;
    let mut stage = NamedTempFile::new_in(dir)?;
    write(stage.as_file_mut())?;
    stage.flush()?;
    protect(&path, inputs)?;
    stage.persist(&path)?;
    Ok(path)
}

pub(crate) struct Slot {
    pub key: String,
    pub stage: TempDir,
    pub dir: PathBuf,
}
impl Slot {
    /// An exclusive staging directory also reserves a name across processes.
    /// Recheck after acquiring it in case an earlier writer just finished.
    pub fn reserve(
        dir: &Path,
        base: &str,
        occupied: impl Fn(&Path, &str) -> Result<bool>,
    ) -> Result<Self> {
        ensure!(!dir.as_os_str().is_empty(), "请选择输出目录。");
        let dir = std::path::absolute(dir)?;
        fs::create_dir_all(&dir)?;
        for seq in 1u32.. {
            let key = if seq == 1 {
                base.into()
            } else {
                format!("{base}-{seq}")
            };
            if occupied(&dir, &key)? {
                continue;
            }
            let stage = match tempfile::Builder::new()
                .prefix(&format!(".merge-{key}"))
                .rand_bytes(0)
                .tempdir_in(&dir)
            {
                Ok(stage) => stage,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            };
            if !occupied(&dir, &key)? {
                return Ok(Self { key, stage, dir });
            }
        }
        bail!("无法保留输出文件名")
    }

    pub fn publish(self, batch: &Batch) -> Result<()> {
        let mut files = fs::read_dir(self.stage.path())?.collect::<io::Result<Vec<_>>>()?;
        // Make split files visible before the page that refers to them.
        files.sort_by_key(|entry| entry.path().extension().is_some_and(|s| s == "html"));
        for entry in &files {
            let path = self.dir.join(entry.file_name());
            protect(&path, &batch.input_paths)?;
            ensure!(!occupied(&path), "输出文件已存在: {}", path.display());
        }
        for entry in files {
            TempPath::try_from_path(entry.path())?
                .persist_noclobber(self.dir.join(entry.file_name()))?;
        }
        Ok(())
    }
}

pub(crate) fn occupied(path: &Path) -> bool {
    path.exists() || path.is_symlink()
}
pub(crate) fn has_parts(dir: &Path, stem: &str, sources: &[PathBuf]) -> Result<bool> {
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
