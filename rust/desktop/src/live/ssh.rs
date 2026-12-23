//! Read-only SFTP. Each connection owns a blocking thread, including DNS,
//! authentication and retries. The UI and the local XML worker never wait
//! on a socket. Only this thread needs the password after login.
pub mod directory;
use anyhow::{Result, ensure};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD},
};
use directory::{Browse, Listing, Scan};
use serde::{Deserialize, Serialize};
use ssh2::{ErrorCode, HashType, Session, Sftp};
use std::{
    collections::VecDeque,
    io::{Read, Seek, SeekFrom},
    net::{Shutdown, TcpStream, ToSocketAddrs},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender, SyncSender},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};
use zeroize::Zeroizing;

pub type Password = Zeroizing<String>;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub path: String,
}

impl Target {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.host.is_empty()
                && !self.host.contains(['/', '@', '\\', '[', ']'])
                && !self.host.contains(char::is_whitespace)
                && !self.host.contains(char::is_control)
                && (!self.host.contains(':') || self.host.parse::<std::net::Ipv6Addr>().is_ok()),
            "请填写主机名或 IP，端口单独填写"
        );
        ensure!(self.port != 0, "端口范围为 1–65535");
        ensure!(
            !self.username.trim().is_empty() && !self.username.contains(char::is_control),
            "请输入 SSH 用户名"
        );
        ensure!(
            self.path.is_empty()
                || (self.path.starts_with('/')
                    && !self.path.contains(char::is_control)
                    && !self.path.contains('\\')
                    && (self.directory() || self.path.to_ascii_lowercase().ends_with(".xml"))),
            "请输入远程文件或目录的绝对路径"
        );
        Ok(())
    }
    // Empty paths are login-only browser entries. Directory roots always
    // have a trailing slash, preserving old single-file keys and preferences.
    pub fn directory(&self) -> bool {
        self.path.ends_with('/')
    }
    pub fn file(&self) -> bool {
        !self.path.is_empty() && !self.directory()
    }
    pub fn at(&self, path: String) -> Self {
        Self {
            path,
            ..self.clone()
        }
    }
    pub fn account(&self) -> PathBuf {
        self.key_for("")
    }
    pub fn same_account(&self, other: &Self) -> bool {
        self.username == other.username
            && self.port == other.port
            && self.host.eq_ignore_ascii_case(&other.host)
    }
    pub fn discovers(&self, other: &Self) -> bool {
        self.directory()
            && self.same_account(other)
            && other.path.starts_with(&self.path)
            && directory::is_output(&other.path)
    }
    // On restart the directory is present before its children can be
    // discovered again. Match saved child positions without opening a socket.
    pub fn owns_key(&self, key: &Path) -> bool {
        if !self.directory() {
            return self.key() == key;
        }
        let Some(encoded) = key.to_str().and_then(|s| s.strip_prefix("ssh-")) else {
            return false;
        };
        let Ok(raw) = URL_SAFE_NO_PAD.decode(encoded) else {
            return false;
        };
        let Ok(value) = std::str::from_utf8(&raw) else {
            return false;
        };
        let prefix = format!("{}\0{}\0{}", self.authority(), self.username, self.path);
        value
            .strip_prefix(&prefix)
            .is_some_and(|suffix| suffix.is_empty() || directory::is_output(suffix))
    }
    pub fn authority(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host.to_ascii_lowercase(), self.port)
        }
    }
    pub fn label(&self) -> String {
        format!("{}@{}{}", self.username, self.authority(), self.path)
    }
    // A relative opaque key cannot collide with absolute local inputs. Never
    // let the OS interpret user-provided remote components as local paths.
    pub fn key(&self) -> PathBuf {
        self.key_for(&self.path)
    }
    fn key_for(&self, path: &str) -> PathBuf {
        let value = format!("{}\0{}\0{path}", self.authority(), self.username);
        PathBuf::from(format!("ssh-{}", URL_SAFE_NO_PAD.encode(value)))
    }
}

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub enum State {
    #[default]
    Offline,
    Connecting,
    Verify(String),
    Changed(String),
    Waiting,
    Online,
    Unreadable(String),
    Retrying(u64),
    Failed(String),
}
impl State {
    pub fn connected(&self) -> bool {
        matches!(self, Self::Online | Self::Waiting | Self::Unreadable(_))
    }
    pub fn label(&self) -> &'static str {
        match self {
            Self::Offline => "未登录",
            Self::Connecting => "连接中",
            Self::Verify(_) => "待确认指纹",
            Self::Changed(_) => "指纹变化",
            Self::Waiting => "等待文件",
            Self::Online => "已连接",
            Self::Unreadable(_) => "读取失败",
            Self::Retrying(_) => "正在重连",
            Self::Failed(_) => "连接失败",
        }
    }
}

#[derive(Default, Clone, PartialEq, Eq)]
pub struct Config {
    pub roots: Vec<String>,
    pub files: Vec<FileSpec>,
}
#[derive(Clone, PartialEq, Eq)]
pub struct FileSpec {
    pub id: u64,
    pub path: String,
    pub auto: bool,
}
enum Control {
    Configure(Config),
    Browse(u64, String),
}
pub enum Event {
    State(State),
    Listing(u64, Arc<Listing>),
    Found(Vec<String>),
    ScanDone(Vec<String>, String),
    File(u64, Change),
}
pub enum Change {
    Status(State),
    Reset,
    Data {
        offset: u64,
        length: u64,
        modified: Option<SystemTime>,
        bytes: Vec<u8>,
    },
}

type Socket = Arc<Mutex<Option<TcpStream>>>;
struct Link {
    commands: Sender<Control>,
    socket: Socket,
    pub events: Receiver<Event>,
    pub trust: Sender<String>,
}
impl Drop for Link {
    fn drop(&mut self) {
        if let Ok(mut socket) = self.socket.lock()
            && let Some(stream) = socket.take()
        {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}
struct Transport {
    commands: Receiver<Control>,
    socket: Socket,
    target: Target,
    password: Password,
    pin: Option<String>,
    events: SyncSender<Event>,
    trust: Receiver<String>,
}

impl Link {
    pub fn start(target: Target, password: Password, pin: Option<String>) -> Result<Self> {
        target.validate()?;
        ensure!(
            !password.is_empty() && !password.contains('\0'),
            "请填写有效密码"
        );
        let socket = Socket::default();
        let interrupt = socket.clone();
        let (tx, events) = mpsc::sync_channel(8);
        let (trust, rx) = mpsc::channel();
        let (commands, control) = mpsc::channel();
        std::thread::Builder::new()
            .name("xml-sftp".into())
            .spawn(move || {
                Transport {
                    commands: control,
                    socket: interrupt,
                    target,
                    password,
                    pin,
                    events: tx,
                    trust: rx,
                }
                .run()
            })?;
        Ok(Self {
            commands,
            events,
            trust,
            socket,
        })
    }
}

// Permanent failures, especially a rejected password, must never enter the
// automatic reconnect loop. Do not forward server-supplied text to the UI.
enum Failure {
    Stop,
    Permanent(&'static str),
    Network,
}
type Transfer<T> = std::result::Result<T, Failure>;
impl From<std::io::Error> for Failure {
    fn from(_: std::io::Error) -> Self {
        Self::Network
    }
}
impl From<ssh2::Error> for Failure {
    fn from(e: ssh2::Error) -> Self {
        match e.code() {
            ErrorCode::SFTP(2 | 10) => Self::Permanent("远程文件或目录不存在"),
            ErrorCode::SFTP(3) => Self::Permanent("没有远程文件读取权限"),
            ErrorCode::SFTP(8) => Self::Permanent("服务器不支持所需的 SFTP 操作"),
            ErrorCode::SFTP(4) => Self::Permanent("SFTP 文件操作失败，请检查远程路径和读取权限"),
            _ => Self::Network,
        }
    }
}

impl Transport {
    fn send(&self, event: Event) -> Transfer<()> {
        self.events.send(event).map_err(|_| Failure::Stop)
    }
    fn state(&self, state: State) -> Transfer<()> {
        self.send(Event::State(state))
    }
    fn wait(&self, delay: Duration) -> Transfer<()> {
        // Closing a watch drops both ends on the manager side, interrupting
        // idle waits, fingerprint confirmation and a blocked channel send.
        match self.trust.recv_timeout(delay) {
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(()),
            _ => Err(Failure::Stop),
        }
    }
    fn login(&mut self) -> Transfer<Sftp> {
        self.wait(Duration::ZERO)?;
        let addrs = (self.target.host.as_str(), self.target.port).to_socket_addrs()?;
        let mut stream = None;
        for addr in addrs {
            self.wait(Duration::ZERO)?;
            if let Ok(tcp) = TcpStream::connect_timeout(&addr, Duration::from_secs(6)) {
                stream = Some(tcp);
                break;
            }
        }
        let socket = stream.ok_or(Failure::Network)?;
        socket.set_nodelay(true)?;
        *self.socket.lock().map_err(|_| Failure::Stop)? = Some(socket.try_clone()?);
        self.wait(Duration::ZERO)?;
        let mut session = Session::new()?;
        session.set_timeout(12_000);
        session.set_tcp_stream(socket);
        session.handshake()?;
        let raw = session
            .host_key_hash(HashType::Sha256)
            .ok_or(Failure::Permanent("服务器未提供主机密钥指纹"))?;
        let fingerprint = format!("SHA256:{}", STANDARD_NO_PAD.encode(raw));
        match &self.pin {
            Some(pin) if pin != &fingerprint => {
                self.state(State::Changed(fingerprint))?;
                return Err(Failure::Stop);
            }
            None => {
                self.state(State::Verify(fingerprint.clone()))?;
                if self
                    .trust
                    .recv_timeout(Duration::from_secs(120))
                    .map_err(|_| Failure::Permanent("确认超时，请重新登录"))?
                    != fingerprint
                {
                    return Err(Failure::Permanent("指纹不一致，已停止登录"));
                }
                self.pin = Some(fingerprint);
                self.state(State::Connecting)?;
            }
            _ => (),
        }
        self.wait(Duration::ZERO)?;
        session
            .userauth_password(&self.target.username, &self.password)
            .map_err(|_| {
                Failure::Permanent("SSH 密码登录失败，请检查用户名、密码及服务器是否允许密码认证")
            })?;
        session
            .sftp()
            .map_err(|_| Failure::Permanent("无法打开 SFTP，请检查服务器是否启用 SFTP 子系统"))
    }
    fn run(mut self) {
        let mut jobs = Jobs::default();
        let mut connected = false;
        let mut delay = 1;
        loop {
            let result = self.login().and_then(|sftp| {
                connected = true;
                self.state(State::Online)?;
                jobs.reconnected();
                loop {
                    let more = jobs.step(&sftp, &self)?;
                    if !more {
                        delay = 1;
                    }
                    let timeout = if more {
                        Duration::ZERO
                    } else {
                        Duration::from_millis(100)
                    };
                    match self.commands.recv_timeout(timeout) {
                        Ok(cmd) => jobs.apply(cmd),
                        Err(mpsc::RecvTimeoutError::Timeout) => (),
                        Err(mpsc::RecvTimeoutError::Disconnected) => return Err(Failure::Stop),
                    }
                    for cmd in self.commands.try_iter() {
                        jobs.apply(cmd);
                    }
                }
            });
            match result {
                Err(Failure::Network) if connected => {
                    if self.state(State::Retrying(delay)).is_err()
                        || self.wait(Duration::from_secs(delay)).is_err()
                    {
                        break;
                    }
                    delay = (delay * 2).min(30);
                }
                Err(Failure::Network) => {
                    let _ = self.state(State::Failed(
                        "无法建立 SSH 连接，请检查主机、端口及网络".into(),
                    ));
                    break;
                }
                Err(Failure::Permanent(reason)) => {
                    let _ = self.state(State::Failed(reason.into()));
                    break;
                }
                Err(Failure::Stop) | Ok(()) => break,
            }
        }
    }
}

#[derive(Default)]
struct Jobs {
    roots: Vec<String>,
    scan: Option<Scan>,
    next_scan: Option<Instant>,
    browse: Option<Browse>,
    tails: VecDeque<Tail>,
}
impl Jobs {
    fn apply(&mut self, command: Control) {
        match command {
            Control::Browse(id, path) => self.browse = Some(Browse::new(id, path)),
            Control::Configure(config) => {
                if self.roots != config.roots {
                    self.roots = config.roots;
                    self.next_scan = None;
                    self.scan = None;
                }
                self.tails
                    .retain(|t| config.files.iter().any(|file| file.id == t.id));
                for FileSpec { id, path, auto } in config.files {
                    if let Some(t) = self.tails.iter_mut().find(|t| t.id == id) {
                        t.auto = auto;
                    } else {
                        self.tails.push_back(Tail {
                            id,
                            path,
                            auto,
                            ..Tail::default()
                        });
                    }
                }
            }
        }
    }
    fn reconnected(&mut self) {
        self.scan = None;
        self.next_scan = None;
        if let Some(request) = self.browse.take() {
            self.browse = Some(Browse::new(request.request, request.listing.path));
        }
        for tail in &mut self.tails {
            tail.file = None;
            tail.due = None;
        }
    }
    fn step(&mut self, sftp: &Sftp, io: &Transport) -> Transfer<bool> {
        io.wait(Duration::ZERO)?;
        if let Some(browse) = &mut self.browse {
            let done = match browse.step(sftp) {
                Ok(done) => done,
                Err(Failure::Permanent(msg)) => {
                    browse.listing.error = Some(msg.into());
                    true
                }
                Err(e) => return Err(e),
            };
            if done {
                let result = self.browse.take().unwrap();
                io.send(Event::Listing(result.request, Arc::new(result.listing)))?;
            }
        }
        if !self.roots.is_empty() && self.next_scan.is_none_or(|t| Instant::now() >= t) {
            let scan = self.scan.get_or_insert_with(|| Scan::new(&self.roots));
            let done = scan.step(sftp)?;
            if !scan.found.is_empty() {
                io.send(Event::Found(std::mem::take(&mut scan.found)))?;
            }
            if done {
                let warning = scan
                    .first_error
                    .take()
                    .map(|msg| format!("{} 个目录不可读 · {msg}", scan.warnings))
                    .unwrap_or_default();
                io.send(Event::ScanDone(self.roots.clone(), warning))?;
                self.scan = None;
                self.next_scan = Some(Instant::now() + Duration::from_secs(3));
            }
        }
        // Round robin, at most one 2 MiB transfer turn between control
        // messages. A slow or malformed XML cannot starve its siblings.
        let now = Instant::now();
        if let Some(i) = self.tails.iter().position(|t| t.ready(now)) {
            self.tails.rotate_left(i);
            let tail = self.tails.front_mut().unwrap();
            let result = tail.sync(sftp, io);
            let more = match result {
                Ok(more) => more,
                Err(Failure::Permanent(msg)) => {
                    tail.file = None;
                    tail.status(io, State::Unreadable(msg.into()))?;
                    false
                }
                Err(e) => return Err(e),
            };
            tail.due = Some(if more {
                now
            } else {
                Instant::now() + Duration::from_secs(1)
            });
            self.tails.rotate_left(1);
        }
        Ok(self.scan.is_some()
            || self.browse.is_some()
            || self.tails.iter().any(|t| t.ready(Instant::now())))
    }
}

const SAMPLE: usize = 4096;
const CHUNK: usize = 256 << 10;
#[derive(Default)]
struct Tail {
    id: u64,
    path: String,
    auto: bool,
    file: Option<ssh2::File>,
    due: Option<Instant>,
    state: Option<State>,
    offset: u64,
    head: Vec<u8>,
    tail: Vec<u8>,
    previous: Option<(u64, Option<u64>)>,
    checked: Option<Instant>,
    missing: bool,
}
impl Tail {
    fn matches(&self, sftp: &Sftp, path: &Path) -> Transfer<bool> {
        let mut data = [0u8; SAMPLE];
        for (offset, expected) in [
            (0, &self.head),
            (self.offset - self.tail.len() as u64, &self.tail),
        ] {
            let mut file = sftp.open(path)?;
            file.seek(SeekFrom::Start(offset))?;
            file.read_exact(&mut data[..expected.len()])?;
            if data[..expected.len()] != **expected {
                return Ok(false);
            }
            if self.offset <= SAMPLE as u64 {
                break;
            }
        }
        Ok(true)
    }
    fn record(&mut self, bytes: &[u8]) {
        self.head
            .extend_from_slice(&bytes[..bytes.len().min(SAMPLE - self.head.len())]);
        self.tail
            .extend_from_slice(&bytes[bytes.len().saturating_sub(SAMPLE)..]);
        self.tail.drain(..self.tail.len().saturating_sub(SAMPLE));
        self.offset += bytes.len() as u64;
    }
    fn ready(&self, now: Instant) -> bool {
        self.due.is_none_or(|t| t <= now)
    }
    fn status(&mut self, io: &Transport, state: State) -> Transfer<()> {
        if self.state.as_ref() != Some(&state) {
            self.state = Some(state.clone());
            io.send(Event::File(self.id, Change::Status(state)))?;
        }
        Ok(())
    }
    fn sync(&mut self, sftp: &Sftp, io: &Transport) -> Transfer<bool> {
        if self.file.is_none() {
            let path = Path::new(&self.path);
            let stat = match if self.auto {
                sftp.lstat(path)
            } else {
                sftp.stat(path)
            } {
                Ok(stat) => stat,
                Err(e) if matches!(e.code(), ErrorCode::SFTP(2 | 10)) => {
                    self.status(io, State::Waiting)?;
                    self.missing = true;
                    return Ok(false);
                }
                Err(e) => return Err(e.into()),
            };
            if stat.perm.is_some() && !stat.is_file() {
                return Err(Failure::Permanent("远程路径不是普通文件"));
            }
            let length = stat
                .size
                .ok_or(Failure::Permanent("无法获取远程文件大小"))?;
            let stamp = (length, stat.mtime);
            let changed = self.previous != Some(stamp);
            let probe = self
                .checked
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(5));
            if self.due.is_some()
                && self.state == Some(State::Online)
                && !changed
                && !probe
                && self.offset == length
            {
                return Ok(false);
            }
            // Verify the old prefix on growth, reconnect and same-size rewrites.
            if (self.missing && self.previous.is_some())
                || length < self.offset
                || self.previous.is_some_and(|(size, time)| {
                    length < size || length == size && time != stat.mtime
                })
                || self.offset > 0 && !self.matches(sftp, path)?
            {
                io.send(Event::File(self.id, Change::Reset))?;
                self.offset = 0;
                self.head.clear();
                self.tail.clear();
            }
            self.missing = false;
            self.checked = Some(Instant::now());
            self.previous = Some(stamp);
            if self.offset < length {
                let mut file = sftp.open(&self.path)?;
                file.seek(SeekFrom::Start(self.offset))?;
                self.file = Some(file);
            }
            self.status(io, State::Online)?;
            if self.offset == length && (length != 0 || !changed) {
                return Ok(false);
            }
        }
        let (length, mtime) = self.previous.unwrap();
        let modified =
            mtime.and_then(|t| SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(t)));
        for _ in 0..8 {
            io.wait(Duration::ZERO)?;
            let mut bytes = vec![0; (length - self.offset).min(CHUNK as u64) as usize];
            if let Some(file) = &mut self.file {
                file.read_exact(&mut bytes)?;
            }
            let offset = self.offset;
            self.record(&bytes);
            io.send(Event::File(
                self.id,
                Change::Data {
                    offset,
                    length,
                    modified,
                    bytes,
                },
            ))?;
            if self.offset == length {
                self.file = None;
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// Manager-side state. Dropping the link also revokes the outstanding
/// fingerprint prompt. Authentication material never enters a view snapshot.
#[derive(Default)]
pub struct Monitor {
    pub state: State,
    link: Option<Link>,
    config: Config,
    pub listing: Option<Arc<Listing>>,
    request: u64,
    pub warning: String,
    pub scanning: bool,
}
impl Monitor {
    pub fn login(&mut self, target: Target, password: Password, pin: Option<String>) {
        *self = Self::default();
        match Link::start(target, password, pin) {
            Ok(link) => {
                self.link = Some(link);
                self.state = State::Connecting;
            }
            Err(e) => self.state = State::Failed(e.to_string()),
        }
    }
    pub fn trust(&mut self, fingerprint: String) {
        if self.state == State::Verify(fingerprint.clone())
            && let Some(link) = &self.link
            && link.trust.send(fingerprint).is_ok()
        {
            self.state = State::Connecting;
        }
    }
    pub fn configure(&mut self, config: Config) {
        if self.config != config
            && let Some(link) = &self.link
        {
            if self.config.roots != config.roots {
                self.warning.clear();
                self.scanning = !config.roots.is_empty();
            }
            let _ = link.commands.send(Control::Configure(config.clone()));
            self.config = config;
        }
    }
    pub fn browse(&mut self, path: String) {
        self.request += 1;
        self.listing = None;
        if let Some(link) = &self.link {
            let _ = link.commands.send(Control::Browse(self.request, path));
        }
    }
    pub fn next(&mut self) -> Option<Event> {
        let event = match self.link.as_ref()?.events.try_recv() {
            Ok(event) => event,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.link = None;
                if matches!(self.state, State::Failed(_) | State::Changed(_)) {
                    return None;
                }
                Event::State(State::Failed("连接已结束，请重新登录".into()))
            }
        };
        match event {
            Event::State(ref state) => {
                if *state == State::Online {
                    self.scanning = !self.config.roots.is_empty();
                }
                self.state = state.clone();
            }
            Event::Listing(id, ref listing) if id == self.request => {
                self.listing = Some(listing.clone());
            }
            Event::ScanDone(ref roots, ref text) if roots == &self.config.roots => {
                self.scanning = false;
                self.warning.clone_from(text);
            }
            _ => (),
        }
        Some(event)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::worker::Plan;
    fn target() -> Target {
        Target {
            host: "example.invalid".into(),
            port: 22,
            username: "robot".into(),
            path: "/测试 run/输出.xml".into(),
        }
    }

    #[test]
    fn targets_are_isolated_and_passwords_never_enter_the_plan() {
        let a = target();
        a.validate().unwrap();
        let b = Target {
            username: "other".into(),
            ..a.clone()
        };
        let c = Target {
            port: 2222,
            ..a.clone()
        };
        let d = Target {
            host: "::1".into(),
            ..a.clone()
        };
        d.validate().unwrap();
        assert_eq!(d.authority(), "[::1]:22");
        assert_ne!(a.key(), b.key());
        assert_ne!(a.key(), c.key());
        assert_ne!(a.key(), d.key());
        assert_eq!(a.authority(), b.authority());
        assert_ne!(a.authority(), c.authority());
        let mut plan = Plan {
            remotes: vec![a.clone(), b],
            selected: Some(a.key()),
            ..Default::default()
        };
        plan.pins.insert(a.authority(), "SHA256:fixture".to_owned());
        let json = serde_json::to_string(&plan).unwrap();
        assert!(!json.contains("password"));
        let mut restored = serde_json::from_str::<Plan>(&json).unwrap();
        assert_eq!(restored, plan);
        restored.remove(&a.key());
        assert!(restored.remote(&a.key()).is_none());
        assert!(restored.selected.is_none());
        assert_eq!(restored.remotes.len(), 1);
        assert_eq!(restored.pins.len(), 1);
        let legacy: Plan = serde_json::from_str(r#"{"files":[],"directories":[]}"#).unwrap();
        assert!(legacy.empty());
    }

    #[test]
    fn invalid_targets_fail_before_connecting() {
        for host in ["", "user@host", "host:22", "ssh://host", "host\nname"] {
            assert!(
                Target {
                    host: host.into(),
                    ..target()
                }
                .validate()
                .is_err()
            );
        }
        for path in ["relative.xml", "/tmp/output.txt", "/path/\0.xml"] {
            assert!(
                Target {
                    path: path.into(),
                    ..target()
                }
                .validate()
                .is_err()
            );
        }
        assert!(
            Target {
                port: 0,
                ..target()
            }
            .validate()
            .is_err()
        );
        assert!(
            Target {
                username: String::new(),
                ..target()
            }
            .validate()
            .is_err()
        );
        assert!(Link::start(target(), Password::default(), None).is_err());
    }

    #[test]
    fn rotation_probes_are_bounded_and_cover_both_ends() {
        let mut tail = Tail::default();
        let bytes = (0..(2 * CHUNK + 31))
            .map(|n| (n % 241) as u8)
            .collect::<Vec<_>>();
        for chunk in bytes.chunks(781) {
            tail.record(chunk);
        }
        assert_eq!(tail.offset, bytes.len() as u64);
        assert_eq!(tail.head, &bytes[..SAMPLE]);
        assert_eq!(tail.tail, &bytes[bytes.len() - SAMPLE..]);
    }

    #[test]
    fn stale_listings_and_scan_warnings_cannot_replace_the_current_directory() {
        let (tx, events) = mpsc::sync_channel(4);
        let (commands, _rx) = mpsc::channel();
        let mut monitor = Monitor {
            state: State::Online,
            link: Some(Link {
                events,
                commands,
                trust: mpsc::channel().0,
                socket: Socket::default(),
            }),
            ..Default::default()
        };
        for name in ["/previous", "/current"] {
            monitor.browse(name.into());
            monitor.configure(Config {
                roots: vec![format!("{name}/")],
                files: vec![],
            });
            let listing = Listing {
                path: name.into(),
                ..Default::default()
            };
            tx.send(Event::Listing(monitor.request, Arc::new(listing)))
                .unwrap();
            tx.send(Event::ScanDone(monitor.config.roots.clone(), name.into()))
                .unwrap();
        }
        monitor.next();
        monitor.next();
        assert!(monitor.listing.is_none() && monitor.warning.is_empty() && monitor.scanning);
        monitor.next();
        monitor.next();
        assert_eq!(monitor.listing.unwrap().path, "/current");
        assert_eq!(monitor.warning, "/current");
        assert!(!monitor.scanning);
    }

    #[test]
    fn trust_requires_matching_outstanding_challenge_and_disconnect_cancels_wait() {
        let (tx, events) = mpsc::sync_channel(2);
        let (trust, rx) = mpsc::channel();
        let mut monitor = Monitor {
            state: State::Offline,
            link: Some(Link {
                events,
                trust,
                socket: Socket::default(),
                commands: mpsc::channel().0,
            }),
            ..Default::default()
        };
        tx.send(Event::State(State::Verify("correct".into())))
            .unwrap();
        monitor.next();
        monitor.trust("other".into());
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
        monitor.trust("correct".into());
        assert_eq!(rx.try_recv().unwrap(), "correct");
        drop(monitor);
        assert!(matches!(
            rx.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
    }
}
