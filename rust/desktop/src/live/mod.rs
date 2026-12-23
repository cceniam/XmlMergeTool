mod browser;
mod login;
mod rows;
mod ssh;
mod worker;
mod workspace;
use crate::Desk;
use gpui_kit::{
    component::{
        WindowExt,
        input::{InputEvent, InputState},
    },
    *,
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
pub use worker::Plan;
use worker::{Command, Inspect, Snapshot, Update, Worker};
use xml_merge_core::live::{Action, Filter, Id, Summary};

pub struct Live {
    browser: browser::Browser,
    search: Entity<InputState>,
    _subscription: Subscription,
    worker: Option<Worker>,
    timer: Option<Task<()>>,
    filter_due: Option<Instant>,
    filter: Filter,
    view: Snapshot,
    scroll: UniformListScrollHandle,
    requested: Option<usize>,
    error: String,
}

impl Live {
    pub fn new(window: &mut Window, cx: &mut Context<Desk>) -> Self {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索名称、参数和日志正文"));
        let subscription = cx.subscribe_in(&search, window, |desk, input, event, _, cx| {
            let live = &mut desk.live;
            match event {
                InputEvent::Change => {
                    let q = input.read(cx).value().to_string();
                    if live.filter.query != q {
                        live.filter.query = q;
                        live.filter_due = Some(Instant::now() + Duration::from_millis(220));
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { shift, .. } => {
                    if live.filter_due.is_some() {
                        live.apply_filter();
                    } else {
                        live.act(Action::Step(*shift));
                    }
                }
                _ => (),
            }
        });
        Self {
            browser: browser::Browser::new(window, cx),
            search,
            _subscription: subscription,
            worker: None,
            timer: None,
            filter_due: None,
            filter: Filter::default(),
            view: Snapshot::default(),
            scroll: UniformListScrollHandle::new(),
            requested: None,
            error: String::new(),
        }
    }
    fn send(&self, cmd: Command) {
        if let Some(worker) = &self.worker {
            let _ = worker.tx.send(cmd);
        }
    }
    fn act(&self, action: Action) {
        if let Some(key) = &self.view.key {
            self.send(Command::Action(key.clone(), action));
        }
    }
    fn inspect(&self, id: Id, kind: Inspect) {
        if let Some(key) = &self.view.key {
            self.send(Command::Inspect(key.clone(), id, kind));
        }
    }
    fn apply_filter(&mut self) {
        self.filter_due = None;
        self.act(Action::Filter(self.filter.clone()));
    }
    fn reset_filter(&mut self, window: &mut Window, cx: &mut Context<Desk>) {
        self.filter = Filter::default();
        self.filter_due = None;
        self.search.update(cx, |s, cx| s.set_value("", window, cx));
    }
    fn summary(&self) -> Option<&Summary> {
        let key = self.view.key.as_ref()?;
        self.view
            .files
            .iter()
            .find(|(p, _)| p == &key.path)
            .map(|(_, s)| s)
    }
    fn browsing(&self) -> bool {
        let Some(key) = &self.view.key else {
            return false;
        };
        self.view
            .connections
            .get(&key.path)
            .is_some_and(ssh::State::connected)
            && (self.browser.open
                || self
                    .view
                    .targets
                    .get(&key.path)
                    .is_some_and(|t| t.path.is_empty()))
    }
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        if self.browsing() {
            self.browser.address.focus_handle(cx).focus(window, cx);
        } else {
            self.search.focus_handle(cx).focus(window, cx);
        }
    }
}

impl Desk {
    pub(crate) fn live_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = e.keystroke.key.as_str();
        if self.live.browsing() {
            if key == "escape" && self.live.browser.open {
                self.live.browser.open = false;
                self.focus.focus(w, cx);
                cx.notify();
                cx.stop_propagation();
                w.prevent_default();
            }
            return;
        }
        if key == "escape" && self.live.filter.enabled() {
            self.live_context(Action::Context, w, cx);
            self.focus.focus(w, cx);
        } else if key == "/" && !self.live.search.focus_handle(cx).is_focused(w) {
            self.live.focus(w, cx);
        } else {
            return;
        }
        cx.stop_propagation();
        w.prevent_default();
    }
    pub fn set_live(&mut self, visible: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.prefs.live.visible = visible;
        self.focus.focus(window, cx);
        self.sync_live(window, cx);
    }
    pub fn add_live(
        &mut self,
        paths: Vec<PathBuf>,
        directory: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prefs.live.add(paths, directory);
        self.set_live(true, window, cx);
    }
    pub fn drop_live(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let mut rejected = false;
        for path in paths {
            if path.is_dir() {
                self.prefs.live.add(vec![path], true);
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("xml"))
            {
                self.prefs.live.add(vec![path], false);
            } else {
                rejected = true;
            }
        }
        if rejected {
            window.push_notification("请选择 XML 文件或目录", cx);
        }
        self.set_live(true, window, cx);
    }
    pub fn sync_live(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let local_limit = worker::MAX_FILES
            .saturating_sub(self.prefs.live.remotes.iter().filter(|t| t.file()).count());
        if self.prefs.live.files.len() > local_limit {
            self.prefs.live.files.truncate(local_limit);
            self.prefs.live.selected = self.prefs.live.files.last().cloned();
            window.push_notification(
                format!(
                    "最多同时监听 {} 个文件，超出的文件未添加",
                    worker::MAX_FILES
                ),
                cx,
            );
        }
        let plan = &mut self.prefs.live;
        plan.bookmarks.retain(|(p, _)| {
            plan.remotes.iter().any(|t| t.owns_key(p))
                || plan.files.contains(p)
                || plan.directories.iter().any(|dir| p.starts_with(dir))
        });
        self.save();
        cx.notify();
        if self.prefs.live.empty() {
            self.live.worker = None;
            self.live.timer = None;
            self.live.view = Snapshot::default();
            self.live.browser.open = false;
            self.live.error.clear();
            self.live.reset_filter(window, cx);
            return;
        }
        if self.live.worker.is_none() {
            match Worker::start() {
                Ok(w) => self.live.worker = Some(w),
                Err(e) => {
                    self.error(e.to_string(), window, cx);
                    return;
                }
            }
            self.live.timer = Some(cx.spawn_in(window, async move |desk, cx| {
                let mut last = Instant::now();
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(40))
                        .await;
                    let refresh = last.elapsed() >= Duration::from_secs(1);
                    if refresh {
                        last = Instant::now();
                    }
                    if desk
                        .update_in(cx, |desk, w, cx| desk.receive_live(refresh, w, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
        self.live.send(Command::Watch(self.prefs.live.clone()));
    }
    fn receive_live(&mut self, refresh: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.live.filter_due.is_some_and(|d| d <= Instant::now()) {
            self.live.apply_filter();
        }
        if refresh && self.prefs.live.visible && self.live.summary().is_some_and(|s| !s.complete) {
            cx.notify();
        }
        while let Some(worker) = &self.live.worker {
            let update = match worker.rx.try_recv() {
                Ok(update) => update,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(_) => {
                    self.live.error = "监听线程已停止，请重新添加文件".into();
                    self.live.worker = None;
                    cx.notify();
                    break;
                }
            };
            match update {
                Update::View(view) => {
                    let switched = self.live.view.key != view.key;
                    if let Some(listing) = &view.listing
                        && (switched
                            || self
                                .live
                                .view
                                .listing
                                .as_ref()
                                .is_none_or(|prev| !std::sync::Arc::ptr_eq(prev, listing)))
                    {
                        self.live.browser.scroll = UniformListScrollHandle::new();
                        self.live
                            .browser
                            .address
                            .update(cx, |s, cx| s.set_value(listing.path.clone(), w, cx));
                    }
                    if self.live.view.key.as_ref().map(|key| &key.path)
                        != view.key.as_ref().map(|key| &key.path)
                    {
                        self.live.browser.open = false;
                    }
                    if switched {
                        self.live.scroll = UniformListScrollHandle::new();
                        self.live.filter_due = None;
                        self.live.filter = view.page.filter.clone();
                        let text = self.live.filter.query.clone();
                        self.live
                            .search
                            .update(cx, |s, cx| s.set_value(text, w, cx));
                    }
                    if let Some(index) = view.page.target {
                        self.live.scroll.scroll_to_item_strict(
                            index,
                            if view.page.following {
                                ScrollStrategy::Bottom
                            } else {
                                ScrollStrategy::Center
                            },
                        );
                    } else if switched && view.page.total > 0 {
                        self.live.scroll.scroll_to_item_strict(
                            if view.page.following {
                                view.page.total - 1
                            } else {
                                view.top
                            },
                            ScrollStrategy::Top,
                        );
                    }
                    if let Some(key) = &view.key {
                        let marks = &mut self.prefs.live.bookmarks;
                        if let Some(mark) = &view.page.bookmark {
                            marks.retain(|(path, _)| path != &key.path);
                            marks.push((key.path.clone(), mark.clone()));
                        } else if view.page.following || key.generation > 0 {
                            marks.retain(|(path, _)| path != &key.path);
                        }
                    }
                    self.live.requested = None;
                    self.live.error.clear();
                    self.live.view = *view;
                }
                Update::Detail(key, kind, detail) if self.live.view.key.as_ref() == Some(&key) => {
                    self.show_live_detail(*detail, kind, w, cx);
                }
                Update::Error(error) => self.live.error = error,
                _ => (),
            }
            cx.notify();
        }
    }
    fn live_context(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        self.live.reset_filter(w, cx);
        self.live.act(action);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use crate::{Desk, tests::window};
    use gpui_kit::{
        AnyWindowHandle, AppContext, Entity, TestAppContext, component::WindowExt,
        test::TestWindowExt,
    };
    use std::{
        fs,
        time::{Duration, Instant},
    };
    use xml_merge_core::live::Level;

    fn until(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        desk: &Entity<Desk>,
        ok: impl Fn(&super::Live) -> bool,
    ) {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            cx.run_until_parked();
            cx.executor().advance_clock(Duration::from_millis(55));
            cx.run_until_parked();
            cx.update_window(handle, |_, w, cx| w.render_frame(cx))
                .unwrap();
            if cx.update(|cx| ok(&desk.read(cx).live)) {
                return;
            }
            assert!(
                Instant::now() < end,
                "live workspace did not reach expected state"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[gpui_kit::test]
    fn live_workspace_filters_navigates_and_preserves_merge_selection(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("output.xml");
        fs::write(&path,r#"<robot><suite name="Run"><test name="Broken"><kw name="Check"><msg level="WARN">retry</msg><msg level="FAIL">timeout</msg><status status="FAIL"/></kw><status status="FAIL"/></test><status status="FAIL"/></suite></robot>"#).unwrap();
        let (handle, desk) = window(cx, 3);
        cx.update_window(handle, |_, w, cx| {
            w.click("live-switch", cx);
            assert!(desk.read(cx).prefs.live.visible);
            desk.update(cx, |d, cx| d.drop_live(vec![path], w, cx));
        })
        .unwrap();
        until(cx, handle, &desk, |l| l.view.page.total == 5);
        cx.update_window(handle, |_, w, cx| w.click(("live-row", 2usize), cx))
            .unwrap();
        until(cx, handle, &desk, |l| l.view.page.total == 3);
        cx.update_window(handle, |_, w, cx| w.click("WARN", cx))
            .unwrap();
        until(cx, handle, &desk, |l| {
            l.view.page.filter.level == Level::Warn && l.view.page.total == 4
        });
        cx.update_window(handle, |_, w, cx| w.click("live-failure", cx))
            .unwrap();
        until(cx, handle, &desk, |l| {
            l.view.page.selected == Some(2) && l.view.page.total == 5
        });
        cx.update_window(handle, |_, w, cx| {
            w.press(
                if cfg!(target_os = "macos") {
                    "cmd-f"
                } else {
                    "ctrl-f"
                },
                cx,
            );
            w.input("timeout", cx);
        })
        .unwrap();
        until(cx, handle, &desk, |l| {
            l.view.page.matches == 1 && l.view.page.selected == Some(4)
        });
        cx.update_window(handle, |_, w, cx| w.press("escape", cx))
            .unwrap();
        until(cx, handle, &desk, |l| {
            !l.view.page.filter.enabled() && l.view.page.total == 5
        });
        cx.update_window(handle, |_, w, cx| w.click(("live-more", 2usize), cx))
            .unwrap();
        until(cx, handle, &desk, |l| l.view.page.total == 5);
        let end = Instant::now() + Duration::from_secs(3);
        while !cx
            .update_window(handle, |_, w, cx| w.has_active_dialog(cx))
            .unwrap()
        {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(10));
            until(cx, handle, &desk, |_| true);
        }
        cx.update_window(handle, |_, w, cx| {
            w.click("close-live-detail", cx);
            w.render_frame(cx);
            assert!(!w.has_active_dialog(cx));
        })
        .unwrap();
        until(cx, handle, &desk, |_| true);
        cx.update_window(handle, |_, w, cx| {
            w.click(("remove-run", 0usize), cx);
            w.render_frame(cx);
            assert!(desk.read(cx).prefs.live.files.is_empty());
            assert!(desk.read(cx).prefs.live.visible);
        })
        .unwrap();
        until(cx, handle, &desk, |l| l.view.files.is_empty());
        cx.update_window(handle, |_, w, cx| {
            w.click("live-switch", cx);
            assert!(!desk.read(cx).prefs.live.visible);
            assert_eq!(desk.read(cx).data(cx).selected(), [0, 1, 2]);
        })
        .unwrap();
    }
}
