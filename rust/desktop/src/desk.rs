use crate::{
    grid::{Action, Grid, Table},
    jobs::Job,
    preferences::Preferences,
    review::{self, Review, Row},
    smoke::Smoke,
};
use gpui_kit::{
    component::{
        input::{InputEvent, InputState},
        table::TableEvent,
    },
    *,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use xml_merge_core::Batch;

pub struct Desk {
    pub live: crate::live::Live,
    pub table: Entity<Table>,
    pub search: Entity<InputState>,
    pub prefs: Preferences,
    pub busy: Option<&'static str>,
    pub closing: bool,
    pub smoke: Option<Smoke>,
    pub writer: Option<Arc<dyn xml_merge_core::OutputWriter>>,
    pub focus: FocusHandle,
    _events: Vec<Subscription>,
}

#[derive(Clone)]
pub enum Pick {
    Files,
    WatchFiles,
    WatchDirectory,
    Output,
    Excel(Vec<usize>),
    Single(usize),
    Export(Vec<usize>),
}
impl Desk {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        prefs: Preferences,
        smoke: Option<Smoke>,
    ) -> Self {
        let focus = cx.focus_handle();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索套件路径或文件名"));
        let owner = cx.weak_entity();
        let grid = Grid::new(
            Review::new(Arc::new(Batch::default()), prefs.tree),
            prefs.columns().clone(),
            owner.clone(),
        );
        let table = cx.new(|cx| {
            Table::new(grid, window, cx)
                .multiple(true)
                .loop_selection(false)
                .col_movable(true)
                .col_resizable(true)
                .col_selectable(false)
        });
        let events = vec![
            cx.observe(&table, |_, _, cx| cx.notify()),
            cx.subscribe(&search, |desk, input, event, cx| {
                if matches!(event, InputEvent::Change) {
                    let query = input.read(cx).value().trim().to_lowercase();
                    desk.update(cx, |r| {
                        r.filters.query = query;
                        r.expand(true);
                    });
                }
            }),
            cx.subscribe_in(&table, window, |desk, table, event, w, cx| {
                if desk.busy.is_some() {
                    return;
                }
                match event {
                    TableEvent::DoubleClickedRow(row) => {
                        if let Some(row) = desk.data(cx).rows.get(*row).copied() {
                            match row {
                                Row::Group(g) => desk.update(cx, |r| r.toggle(g)),
                                Row::Candidate(i) => desk.start(
                                    Job::Preview(
                                        i,
                                        desk.prefs.output.clone(),
                                        desk.prefs.report_options(),
                                    ),
                                    w,
                                    cx,
                                ),
                            }
                        }
                    }
                    TableEvent::RightClickedRow(Some(row)) => {
                        if !table.read(cx).is_row_selected(*row, cx) {
                            table.update(cx, |table, cx| table.set_selected_rows([*row], cx));
                        }
                    }
                    TableEvent::ColumnWidthsChanged(widths) => {
                        let cols = table.update(cx, |table, _| {
                            let cols = &mut table.delegate_mut().columns;
                            for (col, width) in cols.0.iter_mut().filter(|c| c.visible).zip(widths)
                            {
                                col.width = f32::from(*width);
                            }
                            cols.clone()
                        });
                        *desk.prefs.columns_mut() = cols;
                        desk.save();
                    }
                    TableEvent::MoveColumn(..) => {
                        *desk.prefs.columns_mut() = table.read(cx).delegate().columns.clone();
                        desk.save();
                    }
                    _ => cx.notify(),
                }
            }),
        ];
        window.on_window_should_close(cx, move |_, cx| {
            owner
                .update(cx, |desk, cx| {
                    if desk.busy.is_some() {
                        desk.closing = true;
                        cx.notify();
                        false
                    } else {
                        desk.save();
                        true
                    }
                })
                .unwrap_or(true)
        });
        focus.focus(window, cx);
        Self {
            live: crate::live::Live::new(window, cx),
            search,
            table,
            prefs,
            focus,
            #[cfg(windows)]
            writer: crate::windows_output::Writer::for_window(window, smoke.is_none()),
            #[cfg(not(windows))]
            writer: None,
            smoke,
            _events: events,
            busy: None,
            closing: false,
        }
    }
    pub fn data<'a>(&self, cx: &'a App) -> &'a Review {
        &self.table.read(cx).delegate().review
    }
    pub fn update(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut Review)) {
        self.table.update(cx, |t, cx| Grid::update(t, cx, f));
        cx.notify();
    }
    pub fn save(&self) {
        if !cfg!(test)
            && self.smoke.is_none()
            && let Err(e) = self.prefs.save()
        {
            eprintln!("无法保存偏好设置: {e:#}");
        }
    }
    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            self.closing = true;
            cx.notify();
        } else {
            self.save();
            window.remove_window();
        }
    }
    pub fn replace(&mut self, review: Review, window: &mut Window, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            table.clear_selection(cx);
            table.delegate_mut().review = review;
            table.set_right_clicked_row(None, cx);
            table.refresh(cx);
            if !table.delegate().review.rows.is_empty() {
                table.scroll_to_row(0, cx);
            }
            cx.notify();
        });
        self.search.update(cx, |s, cx| s.set_value("", window, cx));
        cx.notify();
    }
    pub fn set_tree(&mut self, tree: bool, cx: &mut Context<Self>) {
        if self.busy.is_some() || tree == self.prefs.tree {
            return;
        }
        self.prefs.tree = tree;
        let cols = self.prefs.columns().clone();
        self.table.update(cx, |table, cx| {
            table.clear_selection(cx);
            table.delegate_mut().columns = cols;
            Grid::update(table, cx, |review| {
                review.tree = tree;
                review.expand(true);
            });
            if !table.delegate().review.rows.is_empty() {
                table.scroll_to_row(0, cx);
            }
        });
        self.save();
        cx.notify();
    }
    pub fn load(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let incoming = review::append(&self.data(cx).batch.successful_file_paths, &paths);
        if incoming.is_empty() {
            self.error("请选择一个或多个 .xml 文件。".into(), window, cx);
            return;
        }
        self.start(Job::Load(incoming, self.prefs.tree), window, cx);
    }
    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_none() {
            self.replace(
                Review::new(Arc::new(Batch::default()), self.prefs.tree),
                window,
                cx,
            );
        }
    }
    pub fn merge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let indices = self.data(cx).selected();
        if indices.is_empty() || self.busy.is_some() {
            return;
        }
        self.start(
            Job::Merge(
                indices,
                self.prefs.output.clone(),
                self.prefs.report_options(),
            ),
            window,
            cx,
        );
    }
    pub fn excel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let indices = self.data(cx).selected();
        if !indices.is_empty() {
            self.pick(Pick::Excel(indices), window, cx);
        }
    }
    pub fn context_action(
        &mut self,
        batch: &Arc<Batch>,
        clicked: Row,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy.is_some() || !Arc::ptr_eq(batch, &self.data(cx).batch) {
            return;
        }
        let Some(row) = self.data(cx).rows.iter().position(|r| *r == clicked) else {
            return;
        };
        let rows = self.table.read(cx).selected_rows(cx);
        let ids = self.data(cx).context(row, &rows);
        match action {
            Action::Check(yes) => self.update(cx, |r| r.set_checked(&ids, yes)),
            Action::All => self.update(cx, |r| r.check_filtered(Some(true))),
            Action::Invert => self.update(cx, |r| r.check_filtered(None)),
            Action::Export if !ids.is_empty() => self.pick(Pick::Export(ids), window, cx),
            Action::Output => cx.open_with_system(&self.prefs.output),
            _ => {
                if let Row::Candidate(i) = clicked {
                    match action {
                        Action::Detail => self.detail(i, window, cx),
                        Action::Single => self.pick(Pick::Single(i), window, cx),
                        Action::Source => cx.reveal_path(&batch.candidates[i].file_path),
                        _ => (),
                    }
                }
            }
        }
    }
    pub fn pick(&mut self, kind: Pick, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let batch = self.data(cx).batch.clone();
        let output = &self.prefs.output;
        let directory = if output.is_dir() {
            output.as_path()
        } else {
            Path::new(".")
        };
        let save_as = match &kind {
            Pick::Excel(_) => Some("selected-tests.xlsx".into()),
            Pick::Single(i) => Some(format!(
                "{}.xml",
                review::safe_name(&batch.candidates[*i].suite_name)
            )),
            _ => None,
        };
        let save = save_as.as_deref().map(|s| {
            #[cfg(windows)]
            {
                crate::windows_output::save_dialog(window, directory, s)
            }
            #[cfg(not(windows))]
            {
                cx.prompt_for_new_path(directory, Some(s))
            }
        });
        let load = matches!(kind, Pick::Files | Pick::WatchFiles);
        let choose = save.is_none().then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: load,
                directories: !load,
                multiple: load,
                prompt: Some(if load { "打开 XML" } else { "选择目录" }.into()),
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = if let Some(save) = save {
                save.await.map(|r| r.map(|p| p.map(|p| vec![p])))
            } else {
                choose.unwrap().await
            };
            let _ = this.update_in(cx, |desk, window, cx| {
                if !Arc::ptr_eq(&batch, &desk.data(cx).batch) || desk.busy.is_some() {
                    return;
                }
                let paths = match result {
                    Ok(Ok(Some(paths))) if !paths.is_empty() => paths,
                    Ok(Err(e)) => {
                        desk.error(e.to_string(), window, cx);
                        return;
                    }
                    _ => return,
                };
                let path = &paths[0];
                match kind {
                    Pick::WatchFiles => desk.add_live(paths, false, window, cx),
                    Pick::WatchDirectory => desk.add_live(paths, true, window, cx),
                    Pick::Files => desk.load(paths, window, cx),
                    Pick::Output => {
                        desk.prefs.output = path.to_owned();
                        desk.save();
                        cx.notify();
                    }
                    Pick::Export(ids) => desk.start(Job::Export(ids, path.to_owned()), window, cx),
                    Pick::Single(i) => desk.save_file(
                        Job::Single(i, review::with_extension(path, "xml")),
                        path,
                        window,
                        cx,
                    ),
                    Pick::Excel(ids) => desk.save_file(
                        Job::Excel(ids, review::with_extension(path, "xlsx")),
                        path,
                        window,
                        cx,
                    ),
                }
            });
        })
        .detach();
    }
}
