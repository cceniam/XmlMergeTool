//! A single owner for all open files. Interleave bounded reads, command
//! handling and search slices. Only visible rows cross the UI boundary.
use super::ssh;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::Arc};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender, SyncSender},
    time::{Duration, Instant},
};
use xml_merge_core::live::{Action, Bookmark, Detail, Id, Page, Session, Summary};

pub(super) const MAX_FILES: usize = 16;
const POLL: Duration = Duration::from_millis(500);
const DISCOVER: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Plan {
    pub files: Vec<PathBuf>,
    pub remotes: Vec<ssh::Target>,
    pub ignored_remote: Vec<ssh::Target>,
    pub pins: std::collections::BTreeMap<String, String>,
    pub directories: Vec<PathBuf>,
    pub excluded: Vec<PathBuf>,
    pub selected: Option<PathBuf>,
    pub bookmarks: Vec<(PathBuf, Bookmark)>,
    pub visible: bool,
    pub timestamps: bool,
}

impl Plan {
    pub fn explicit_count(&self) -> usize {
        self.files.len() + self.remotes.iter().filter(|t| t.file()).count()
    }
    fn covers(&self, t: &ssh::Target) -> bool {
        self.remotes.iter().any(|root| root.discovers(t))
            && !self
                .ignored_remote
                .iter()
                .any(|item| item.path == t.path && item.same_account(t))
    }
    pub fn select_remote(&mut self, target: ssh::Target) {
        let key = target.key();
        if !target.path.is_empty() {
            self.remotes
                .retain(|t| !t.path.is_empty() || !t.same_account(&target));
        }
        self.ignored_remote
            .retain(|t| t.key() != key && !target.discovers(t));
        if self.remote(&key).is_none() {
            self.remotes.push(target);
        }
        self.selected = Some(key);
    }
    pub fn remove_remote(&mut self, target: &ssh::Target) {
        self.remove(&target.key());
        if self.covers(target) {
            self.ignored_remote.push(target.clone());
        }
        self.ignored_remote
            .retain(|file| self.remotes.iter().any(|r| r.discovers(file)));
    }

    pub fn remote(&self, path: &Path) -> Option<&ssh::Target> {
        if path.is_absolute() {
            return None;
        }
        self.remotes.iter().find(|t| t.key() == path)
    }
    pub fn empty(&self) -> bool {
        self.files.is_empty() && self.remotes.is_empty() && self.directories.is_empty()
    }

    pub fn add(&mut self, paths: Vec<PathBuf>, directory: bool) {
        for path in paths {
            let path = std::path::absolute(&path).unwrap_or(path);
            if directory {
                self.excluded.retain(|p| !p.starts_with(&path));
                if !self.directories.contains(&path) {
                    self.directories.push(path);
                }
            } else {
                self.excluded.retain(|p| p != &path);
                self.selected = Some(path.clone());
                if !self.files.contains(&path) {
                    self.files.push(path);
                }
            }
        }
    }
    pub fn remove(&mut self, path: &Path) {
        self.remotes.retain(|t| t.key() != path);
        self.files.retain(|p| p != path);
        self.bookmarks.retain(|(p, _)| p != path);
        if self.directories.iter().any(|d| path.starts_with(d))
            && !self.excluded.iter().any(|p| p == path)
        {
            self.excluded.push(path.to_owned());
        }
        if self.selected.as_deref() == Some(path) {
            self.selected = None;
        }
    }
    fn monitors(&self, path: &Path) -> bool {
        self.files.iter().any(|p| p == path)
            || (self.directories.iter().any(|d| path.starts_with(d))
                && !self.excluded.iter().any(|p| p == path))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub path: PathBuf,
    pub generation: u64,
}

#[derive(Clone, Copy)]
pub enum Inspect {
    Show,
    Copy,
    Failure,
    Arguments,
    Source,
}

pub enum Command {
    Watch(Plan),
    Login(PathBuf, ssh::Password),
    Browse(PathBuf, String),
    Trust(Key, String),
    Disconnect(Key),
    Action(Key, Action),
    Scroll(Key, usize),
    Position(Key, usize),
    Inspect(Key, Id, Inspect),
    Reload(Key),
}

#[derive(Default)]
pub struct Snapshot {
    pub targets: HashMap<PathBuf, ssh::Target>,
    pub listing: Option<Arc<ssh::directory::Listing>>,
    pub scanning: bool,
    pub connections: HashMap<PathBuf, ssh::State>,
    pub files: Vec<(PathBuf, Summary)>,
    pub key: Option<Key>,
    pub page: Page,
    pub warning: String,
    pub top: usize,
}

pub enum Update {
    View(Box<Snapshot>),
    Detail(Key, Inspect, Box<Detail>),
    Error(String),
}

pub struct Worker {
    pub tx: Sender<Command>,
    pub rx: Receiver<Update>,
}

impl Worker {
    pub fn start() -> std::io::Result<Self> {
        let (tx, commands) = mpsc::channel();
        let (updates, rx) = mpsc::sync_channel(2);
        std::thread::Builder::new()
            .name("xml-live".into())
            .spawn(move || {
                Manager::default().run(commands, updates);
            })?;
        Ok(Self { tx, rx })
    }
}

struct Watch {
    remote: Option<ssh::Target>,
    token: u64,
    file_state: ssh::State,
    halted: bool,
    session: Session,
    top: usize,
    due: Instant,
}
impl Watch {
    fn file(&self) -> bool {
        self.remote.as_ref().is_none_or(ssh::Target::file)
    }
    fn change(&mut self, change: ssh::Change) {
        if self.halted {
            return;
        }
        let generation = self.session.summary().generation;
        match change {
            ssh::Change::Status(state) => self.file_state = state,
            ssh::Change::Reset => self.session.reload(),
            ssh::Change::Data {
                offset,
                length,
                modified,
                bytes,
            } => {
                if offset == 0
                    && (self.session.summary().consumed > 0
                        || self.session.summary().error.is_some())
                {
                    self.session.reload();
                }
                if let Err(e) = self.session.push(offset, length, modified, &bytes) {
                    self.file_state = ssh::State::Unreadable(format!("缓存或解析失败 · {e}"));
                    self.halted = true;
                }
            }
        }
        if generation != self.session.summary().generation {
            self.top = 0;
        }
    }

    fn key(&self) -> Key {
        Key {
            path: self.session.path().to_owned(),
            generation: self.session.summary().generation,
        }
    }
}

// Directory traversal yields between slices, so polling and UI commands
// keep progressing even when a workspace contains many unrelated files.
#[derive(Default)]
struct Scan {
    dirs: Vec<PathBuf>,
    entries: Option<fs::ReadDir>,
    warning: String,
}
impl Scan {
    fn next_entry(&mut self) -> Option<fs::DirEntry> {
        loop {
            if let Some(entry) = self.entries.as_mut().and_then(Iterator::next) {
                match entry {
                    Ok(entry) => return Some(entry),
                    Err(e) => self.warning = format!("目录读取失败 · {e}"),
                }
                continue;
            }
            let dir = self.dirs.pop()?;
            match fs::read_dir(&dir) {
                Ok(entries) => self.entries = Some(entries),
                Err(e) => self.warning = format!("无法扫描 {} · {e}", dir.display()),
            }
        }
    }
}

#[derive(Default)]
struct Manager {
    accounts: HashMap<PathBuf, ssh::Monitor>,
    next_token: u64,
    remote_full: bool,
    plan: Plan,
    files: Vec<Watch>,
    discovery: Option<Instant>,
    scan: Option<Scan>,
    warning: String,
    searching: bool,
    dirty: bool,
    urgent: bool,
}

impl Manager {
    fn active(&self) -> Option<usize> {
        self.files
            .iter()
            .position(|w| Some(w.session.path()) == self.plan.selected.as_deref())
            .or_else(|| {
                let key = self.plan.selected.as_deref().filter(|p| p.is_relative())?;
                self.files.iter().position(|w| {
                    w.remote
                        .as_ref()
                        .is_some_and(|t| t.directory() && t.owns_key(key))
                })
            })
            .or_else(|| (!self.files.is_empty()).then_some(0))
    }
    fn open(&mut self, path: PathBuf) {
        let remote = self.plan.remote(&path).cloned();
        self.create(path, remote);
    }
    fn create(&mut self, path: PathBuf, remote: Option<ssh::Target>) {
        if self.files.iter().any(|w| w.session.path() == path) {
            return;
        }
        let mark = self
            .plan
            .bookmarks
            .iter()
            .find(|(p, _)| p == &path)
            .map(|(_, m)| m.clone());
        self.next_token += 1;
        let session = if remote.is_some() {
            Session::stream(path, mark)
        } else {
            Session::restore(path, mark)
        };
        self.files.push(Watch {
            token: self.next_token,
            file_state: ssh::State::Online,
            halted: false,
            remote,
            session,
            top: 0,
            due: Instant::now(),
        });
        self.dirty = true;
    }

    fn discover(&mut self) {
        if self.scan.is_none() {
            // Pin explicit files and keep tracked paths across a temporary
            // disconnect. An explicit request outranks a discovered run.
            let n = self.files.len();
            let explicit = self
                .plan
                .remotes
                .iter()
                .map(ssh::Target::key)
                .chain(self.plan.files.iter().cloned())
                .collect::<Vec<_>>();
            let mut slots = MAX_FILES.saturating_sub(self.plan.explicit_count());
            self.files.retain(|w| {
                let path = w.session.path();
                if explicit.iter().any(|p| p == path) {
                    return true;
                }
                let covered = w
                    .remote
                    .as_ref()
                    .map_or_else(|| self.plan.monitors(path), |t| self.plan.covers(t));
                if slots == 0 || !covered {
                    return false;
                }
                slots -= 1;
                true
            });
            self.dirty |= n != self.files.len();
            for path in explicit {
                self.open(path);
            }
            self.scan = Some(Scan {
                dirs: self.plan.directories.clone(),
                ..Default::default()
            });
        }
        let mut scan = self.scan.take().unwrap();
        let start = Instant::now();
        let mut full = self.plan.files.len() > MAX_FILES;
        while !full {
            if start.elapsed() >= Duration::from_millis(12) {
                self.scan = Some(scan);
                return;
            }
            let Some(entry) = scan.next_entry() else {
                break;
            };
            let Ok(ty) = entry.file_type() else { continue };
            if ty.is_dir() {
                scan.dirs.push(entry.path());
            } else if ty.is_file() && entry.file_name().eq_ignore_ascii_case("output.xml") {
                let path = entry.path();
                if self.plan.excluded.contains(&path)
                    || self.files.iter().any(|w| w.session.path() == path)
                {
                    continue;
                }
                if self.files.iter().filter(|w| w.file()).count() >= MAX_FILES {
                    full = true;
                } else {
                    self.open(path);
                }
            }
        }
        let warning = if full {
            format!("最多同时监听 {MAX_FILES} 个文件，请移除不需要的监听或缩小目录范围")
        } else {
            scan.warning
        };
        if self.warning != warning {
            self.dirty = true;
            self.warning = warning;
        }
        self.discovery = Some(Instant::now() + DISCOVER);
    }

    fn command(&mut self, cmd: Command, updates: &SyncSender<Update>) {
        self.urgent = true;
        if let Command::Watch(plan) = cmd {
            if self.plan.remotes != plan.remotes
                || self.plan.ignored_remote != plan.ignored_remote
                || self.plan.files != plan.files
                || self.plan.directories != plan.directories
                || self.plan.excluded != plan.excluded
            {
                self.discovery = None;
                self.scan = None;
                self.remote_full = false;
            }
            self.plan = plan;
            self.accounts
                .retain(|id, _| self.plan.remotes.iter().any(|t| t.account() == *id));
            for t in &self.plan.remotes {
                self.accounts.entry(t.account()).or_default();
            }
            if self.discovery.is_none() {
                self.discover();
            }
            self.configure_remotes();
            self.dirty = true;
            self.searching = true;
            return;
        }
        if let Command::Login(path, password) = cmd {
            if let Some(target) = self
                .files
                .iter()
                .find(|w| w.session.path() == path)
                .and_then(|w| w.remote.clone())
            {
                let account = target.account();
                for w in &mut self.files {
                    if w.remote.as_ref().is_some_and(|t| t.same_account(&target)) {
                        w.halted = false;
                        w.file_state = ssh::State::Online;
                    }
                }
                if let Some(monitor) = self.accounts.get_mut(&account) {
                    monitor.login(
                        target.clone(),
                        password,
                        self.plan.pins.get(&target.authority()).cloned(),
                    );
                    if target.path.is_empty() {
                        monitor.browse(String::new());
                    }
                }
                self.configure_remotes();
                self.dirty = true;
            }
            return;
        }
        if let Command::Browse(path, dir) = cmd {
            if let Some(target) = self
                .files
                .iter()
                .find(|w| w.session.path() == path)
                .and_then(|w| w.remote.as_ref())
                && let Some(monitor) = self.accounts.get_mut(&target.account())
            {
                monitor.browse(dir);
                self.dirty = true;
            }
            return;
        }
        let Some(i) = self.active() else { return };
        let w = &mut self.files[i];
        if matches!(cmd, Command::Inspect(..) | Command::Scroll(..)) && w.session.poll(256 << 10) {
            self.dirty = true;
            self.searching = true;
        }
        let current = w.key();
        match cmd {
            Command::Trust(key, fingerprint) if key == current => {
                if let Some(remote) = w
                    .remote
                    .as_ref()
                    .and_then(|t| self.accounts.get_mut(&t.account()))
                {
                    remote.trust(fingerprint);
                }
            }
            Command::Disconnect(key) if key == current => {
                if let Some(remote) = w
                    .remote
                    .as_ref()
                    .and_then(|t| self.accounts.get_mut(&t.account()))
                {
                    *remote = ssh::Monitor::default();
                }
            }
            Command::Action(key, action) if current == key => {
                w.session.action(action);
                self.searching = true;
            }
            Command::Position(key, top) if current == key => {
                w.top = top;
                return;
            }
            Command::Scroll(key, top) if current == key => {
                w.top = top;
            }
            Command::Reload(key) if current == key && w.remote.is_none() => {
                w.session.reload();
                w.top = 0;
                w.due = Instant::now();
            }
            Command::Inspect(key, id, kind) if current == key => {
                let _ = updates.send(match w.session.detail(id) {
                    Ok(d) => Update::Detail(key, kind, Box::new(d)),
                    Err(e) => Update::Error(e.to_string()),
                });
                return;
            }
            _ => return,
        }
        self.dirty = true;
    }

    // Rebuild routing only on login, a plan change, discovery or a failed
    // parser. A busy transfer never needs to re-encode all remote keys.
    fn configure_remotes(&mut self) {
        let mut configs = HashMap::<PathBuf, ssh::Config>::new();
        for w in &self.files {
            let Some(t) = &w.remote else { continue };
            let config = configs.entry(t.account()).or_default();
            if t.directory() {
                config.roots.push(t.path.clone());
            } else if t.file() && !w.halted {
                config.files.push(ssh::FileSpec {
                    id: w.token,
                    path: t.path.clone(),
                    auto: self.plan.remote(w.session.path()).is_none(),
                });
            }
        }
        for (account, monitor) in &mut self.accounts {
            monitor.configure(configs.remove(account).unwrap_or_default());
        }
    }

    fn poll_remote(&mut self) -> bool {
        let mut more = false;
        let mut found = Vec::new();
        let mut halted = false;
        for (account, monitor) in &mut self.accounts {
            for i in 0..8 {
                let Some(event) = monitor.next() else { break };
                more |= i == 7;
                match event {
                    ssh::Event::Found(paths) => {
                        if let Some(t) = self.plan.remotes.iter().find(|r| r.account() == *account)
                        {
                            found.extend(paths.into_iter().map(|path| t.at(path)));
                        }
                    }
                    ssh::Event::File(id, change) => {
                        if let Some(w) = self.files.iter_mut().find(|w| w.token == id) {
                            w.change(change);
                            halted |= w.halted;
                            self.dirty = true;
                            self.searching = true;
                        }
                    }
                    _ => self.dirty = true,
                }
            }
        }
        let added = self.add_discovered(found);
        if added || halted {
            self.configure_remotes();
        }
        added || more
    }

    // A scan may complete after a root has been removed, or while a user is
    // choosing an explicit file. Resolve ownership against the current plan.
    fn add_discovered(&mut self, found: Vec<ssh::Target>) -> bool {
        let mut added = false;
        for target in found {
            if !self.plan.covers(&target) {
                continue;
            }
            let key = target.key();
            if self.files.iter().any(|w| w.session.path() == key) {
                continue;
            }
            if self.files.iter().filter(|w| w.file()).count() >= MAX_FILES {
                self.dirty |= !self.remote_full;
                self.remote_full = true;
                break;
            }
            self.create(key, Some(target));
            added = true;
        }
        added
    }

    fn tick(&mut self) -> anyhow::Result<bool> {
        if self.discovery.is_none_or(|t| Instant::now() >= t) {
            self.discover();
        }
        let mut more = self.poll_remote() || self.scan.is_some();
        let active = self.active();
        let due = self
            .files
            .iter()
            .filter(|w| w.remote.is_none() && w.due <= Instant::now())
            .count();
        let budget = (2 << 20) / due.max(1);
        for (i, w) in self.files.iter_mut().enumerate() {
            if w.remote.is_some() {
                continue;
            }
            if Instant::now() < w.due {
                continue;
            }
            let generation = w.session.summary().generation;
            if w.session.poll(budget) {
                if generation != w.session.summary().generation {
                    w.top = 0;
                }
                self.dirty = true;
                self.searching |= active == Some(i);
            }
            if w.session.summary().catching_up() {
                more = true;
            } else {
                w.due = Instant::now() + POLL;
            }
        }
        if self.searching
            && let Some(i) = active
        {
            self.searching = false;
            self.searching = self.files[i].session.search_step(4096)?;
            self.dirty = true;
            more |= self.searching;
        }
        Ok(more)
    }

    fn snapshot(&mut self) -> anyhow::Result<Snapshot> {
        let mut view = Snapshot {
            targets: self
                .files
                .iter()
                .filter_map(|w| Some((w.session.path().to_owned(), w.remote.clone()?)))
                .collect(),
            connections: self
                .files
                .iter()
                .filter_map(|w| {
                    let monitor = self.accounts.get(&w.remote.as_ref()?.account())?;
                    let state = if monitor.state == ssh::State::Online {
                        &w.file_state
                    } else {
                        &monitor.state
                    };
                    Some((w.session.path().to_owned(), state.clone()))
                })
                .collect(),
            files: self
                .files
                .iter()
                .map(|w| (w.session.path().to_owned(), w.session.summary().clone()))
                .collect(),
            warning: self.warning.clone(),
            ..Default::default()
        };
        if self.remote_full {
            view.warning = format!("最多同时监听 {MAX_FILES} 个文件，移除文件后将继续发现");
        }
        if let Some(i) = self.active() {
            let w = &mut self.files[i];
            if let Some(t) = &w.remote
                && let Some(m) = self.accounts.get(&t.account())
            {
                view.listing = m.listing.clone();
                view.scanning = m.scanning;
                if !m.warning.is_empty() {
                    if !view.warning.is_empty() {
                        view.warning.push_str(" · ");
                    }
                    view.warning.push_str(&m.warning);
                }
            }
            view.key = Some(w.key());
            view.page = w.session.page(w.top, 128)?;
            if let Some(target) = view.page.target {
                w.top = target;
            }
            view.top = w.top;
        }
        Ok(view)
    }

    fn run(mut self, commands: Receiver<Command>, updates: SyncSender<Update>) {
        let mut delay = Duration::ZERO;
        let mut last = Instant::now();
        loop {
            match commands.recv_timeout(delay) {
                Ok(cmd) => self.command(cmd, &updates),
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Err(mpsc::RecvTimeoutError::Timeout) => (),
            }
            for cmd in commands.try_iter() {
                self.command(cmd, &updates);
            }
            let more = match self.tick() {
                Ok(more) => more,
                Err(e) => {
                    if updates.send(Update::Error(e.to_string())).is_err() {
                        return;
                    }
                    false
                }
            };
            if self.dirty && (!more || self.urgent || last.elapsed() >= Duration::from_millis(120))
            {
                let update = match self.snapshot() {
                    Ok(snapshot) => Update::View(Box::new(snapshot)),
                    Err(e) => Update::Error(e.to_string()),
                };
                if updates.send(update).is_err() {
                    return;
                }
                self.dirty = false;
                last = Instant::now();
            }
            self.urgent = false;
            delay = if more {
                Duration::ZERO
            } else {
                Duration::from_millis(100)
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xml_merge_core::live::{Filter, Level};

    fn update(manager: &mut Manager, cmd: Command) {
        let (tx, _) = mpsc::sync_channel(2);
        manager.command(cmd, &tx);
        while manager.tick().unwrap() {}
    }

    fn remote(path: &str) -> ssh::Target {
        ssh::Target {
            host: "example.invalid".into(),
            port: 2222,
            username: "robot".into(),
            path: path.into(),
        }
    }

    #[test]
    fn shared_directory_keeps_explicit_files_and_drops_stale_results() {
        let mut m = Manager::default();
        let mut plan = Plan::default();
        let root = remote("/项目/");
        let nested = remote("/项目/build/");
        let child = remote("/项目/build/OUTPUT.xml");
        let manual = remote("/项目/manual.xml");
        let sibling = remote("/项目-old/output.xml");
        let other_user = ssh::Target {
            username: "user2".into(),
            ..child.clone()
        };
        plan.select_remote(remote(""));
        plan.select_remote(root.clone());
        plan.select_remote(nested.clone());
        assert_eq!(plan.remotes.len(), 2);
        assert_eq!(plan.explicit_count(), 0);
        assert!(root.owns_key(&child.key()) && nested.owns_key(&child.key()));
        for ignored in [&manual, &sibling, &other_user] {
            assert!(!root.owns_key(&ignored.key()));
            assert!(!plan.covers(ignored));
        }
        update(&mut m, Command::Watch(plan.clone()));
        assert!(m.add_discovered(vec![
            sibling,
            manual.clone(),
            other_user,
            child.clone(),
            child.clone()
        ]));
        assert_eq!(m.files.len(), 3);
        assert_eq!(m.accounts.len(), 1);
        let id = m.files.last().unwrap().token;
        plan.select_remote(manual.clone());
        plan.remove_remote(&nested);
        update(&mut m, Command::Watch(plan.clone()));
        assert!(m.files.iter().any(|w| w.token == id));
        plan.remove_remote(&child);
        update(&mut m, Command::Watch(plan.clone()));
        assert!(!m.add_discovered(vec![child.clone()]));
        assert_eq!(m.files.len(), 2);
        plan.select_remote(root.clone());
        update(&mut m, Command::Watch(plan.clone()));
        assert!(m.add_discovered(vec![child.clone()]));
        assert_ne!(m.files.last().unwrap().token, id);
        plan.remove_remote(&root);
        update(&mut m, Command::Watch(plan));
        assert!(!m.add_discovered(vec![child]));
        assert_eq!(m.files.len(), 1);
        assert_eq!(m.files[0].remote.as_ref(), Some(&manual));
    }

    #[test]
    fn restored_child_selects_its_offline_root_until_rediscovered() {
        let mut plan = Plan::default();
        let root = remote("/runs/");
        let child = remote("/runs/new/output.xml");
        let ignored = remote("/runs/old/output.xml");
        plan.select_remote(remote("/manual.xml"));
        plan.select_remote(root.clone());
        plan.remove_remote(&ignored);
        plan.selected = Some(child.key());
        let mut m = Manager::default();
        let saved = serde_json::to_vec(&plan).unwrap();
        update(
            &mut m,
            Command::Watch(serde_json::from_slice(&saved).unwrap()),
        );
        let view = m.snapshot().unwrap();
        assert_eq!(view.key.unwrap().path, root.key());
        assert!(view.connections.values().all(|s| *s == ssh::State::Offline));
        assert!(m.add_discovered(vec![ignored.clone(), child.clone()]));
        let view = m.snapshot().unwrap();
        assert_eq!(view.key.unwrap().path, child.key());
        assert!(!view.targets.contains_key(&ignored.key()));
        assert_eq!(m.plan.explicit_count(), 1);
    }

    #[test]
    fn shared_limit_counts_files_and_prioritizes_explicit_selections() {
        let mut plan = Plan::default();
        let mut m = Manager::default();
        let root = remote("/runs/");
        plan.select_remote(root.clone());
        update(&mut m, Command::Watch(plan.clone()));
        let files = (0..MAX_FILES + 1)
            .map(|i| remote(&format!("/runs/{i}/output.xml")))
            .collect::<Vec<_>>();
        assert!(m.add_discovered(files.clone()));
        assert!(m.remote_full);
        assert_eq!(m.files.iter().filter(|w| w.file()).count(), MAX_FILES);
        let last = files.last().unwrap();
        plan.select_remote(last.clone());
        update(&mut m, Command::Watch(plan.clone()));
        assert_eq!(m.files.len(), MAX_FILES + 1);
        assert_eq!(m.snapshot().unwrap().key.unwrap().path, last.key());
        plan.remove_remote(&files[0]);
        update(&mut m, Command::Watch(plan));
        assert!(m.add_discovered(files.clone()));
        assert!(!m.remote_full);
        assert_eq!(m.files.len(), MAX_FILES + 1);
        assert!(!m.snapshot().unwrap().targets.contains_key(&files[0].key()));
    }

    #[test]
    fn discovers_new_nested_outputs_deduplicates_and_respects_removal() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = Manager::default();
        let mut plan = Plan::default();
        plan.add(vec![dir.path().to_owned()], true);
        update(&mut m, Command::Watch(plan.clone()));
        assert!(m.files.is_empty());
        fs::create_dir(dir.path().join("child")).unwrap();
        let path = dir.path().join("child/OUTPUT.XML");
        fs::write(&path, "<robot><suite name='one'>").unwrap();
        fs::write(dir.path().join("unrelated.xml"), "").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.path(), dir.path().join("child/loop")).unwrap();
        m.discover();
        m.tick().unwrap();
        assert_eq!(m.files.len(), 1);
        assert_eq!(m.files[0].session.summary().title, "one");
        plan.add(vec![path.clone()], false);
        update(&mut m, Command::Watch(plan.clone()));
        assert_eq!(m.files.len(), 1);
        plan.remove(&path);
        update(&mut m, Command::Watch(plan.clone()));
        m.discover();
        assert!(m.files.is_empty());
        plan.add(vec![path], false);
        update(&mut m, Command::Watch(plan.clone()));
        assert_eq!(m.files.len(), 1);
        plan.files.clear();
        plan.directories.clear();
        update(&mut m, Command::Watch(plan));
        assert!(m.files.is_empty());
    }

    #[test]
    fn switching_stays_local_and_stale_commands_do_not_target_another_run() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.xml");
        let b = dir.path().join("b.xml");
        fs::write(
            &a,
            "<robot><suite name='alpha'><test name='never serialize this'><msg>private</msg>",
        )
        .unwrap();
        fs::write(&b,"<robot><suite name='beta'><test name='b'><status status='PASS'/></test><status status='PASS'/></suite></robot>").unwrap();
        let mut plan = Plan::default();
        plan.add(vec![b.clone(), a.clone()], false);
        let mut m = Manager::default();
        update(&mut m, Command::Watch(plan.clone()));
        let key = m.snapshot().unwrap().key.unwrap();
        assert_eq!(key.path, a);
        update(
            &mut m,
            Command::Action(
                key.clone(),
                Action::Filter(Filter {
                    query: "private".into(),
                    ..Default::default()
                }),
            ),
        );
        let frame = m.snapshot().unwrap();
        assert_eq!(frame.page.matches, 1);
        plan.bookmarks
            .push((a.clone(), frame.page.bookmark.unwrap()));
        let data = serde_json::to_string(&plan).unwrap();
        assert!(!data.contains("never serialize this") && !data.contains("private\""));
        let mut restored = Manager::default();
        update(
            &mut restored,
            Command::Watch(serde_json::from_str(&data).unwrap()),
        );
        let view = restored.snapshot().unwrap();
        assert_eq!(view.page.selected, Some(2));
        assert!(!view.page.following && !view.page.filter.enabled());
        plan.selected = Some(b);
        update(&mut m, Command::Watch(plan.clone()));
        update(&mut m, Command::Action(key.clone(), Action::Follow(true)));
        assert!(!m.snapshot().unwrap().page.following);
        plan.selected = Some(a);
        update(&mut m, Command::Watch(plan));
        assert_eq!(m.snapshot().unwrap().page.matches, 1);
        update(&mut m, Command::Reload(key.clone()));
        update(
            &mut m,
            Command::Action(
                key,
                Action::Filter(Filter {
                    level: Level::Error,
                    ..Default::default()
                }),
            ),
        );
        assert!(!m.snapshot().unwrap().page.filter.enabled());
    }
}
