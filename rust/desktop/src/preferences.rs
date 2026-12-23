use crate::review::Columns;
use directories::{ProjectDirs, UserDirs};
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::PathBuf};
use xml_merge_core::Options;

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Preferences {
    pub live: crate::live::Plan,
    pub tree: bool,
    pub compact: bool,
    pub columns: [Columns; 2],
    pub dark: Option<bool>,
    pub reports: Options,
    pub output: PathBuf,
    pub visible_follows_level: bool,
}

impl Preferences {
    fn file() -> Option<PathBuf> {
        if cfg!(all(debug_assertions, feature = "ui-driver"))
            && std::env::var_os("GPUI_KIT_DRIVER").is_some()
        {
            return None;
        }

        ProjectDirs::from("org", "RobotFramework", "XmlMergeTool")
            .map(|p| p.config_dir().join("workspace.json"))
    }
    pub fn load(isolated: bool) -> Self {
        let mut prefs = (!isolated)
            .then(Self::file)
            .flatten()
            .and_then(|p| fs::read(p).ok())
            .and_then(|s| serde_json::from_slice::<Self>(&s).ok())
            .unwrap_or_else(|| Self {
                visible_follows_level: true,
                ..Self::default()
            });
        for cols in &mut prefs.columns {
            cols.validate();
        }
        if prefs.reports.validate().is_err() {
            prefs.reports = Options::default();
        }
        if prefs.output.as_os_str().is_empty() {
            prefs.output = UserDirs::new()
                .map(|d| d.download_dir().unwrap_or(d.home_dir()).to_owned())
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| ".".into()));
        }
        prefs
    }
    pub fn save(&self) -> anyhow::Result<()> {
        let Some(path) = Self::file() else {
            return Ok(());
        };
        let dir = path.parent().unwrap();
        fs::create_dir_all(dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(&mut temp, self)?;
        temp.flush()?;
        temp.persist(path)?;
        Ok(())
    }
    pub fn columns(&self) -> &Columns {
        &self.columns[self.tree as usize]
    }
    pub fn columns_mut(&mut self) -> &mut Columns {
        &mut self.columns[self.tree as usize]
    }

    pub fn report_options(&self) -> Options {
        // NONE suppresses the level selector, without losing the user's
        // explicit display level when normal logging is restored.
        let mut options = self.reports.clone();
        if self.visible_follows_level || options.level == "NONE" {
            options.visible.clone_from(&options.level);
        }
        options
    }
}
