//! The browser uses the same authenticated SFTP connection as the watches.
//! Directory listings are ephemeral; only explicit selections enter the plan.
use super::{
    ssh::{
        Target,
        directory::{self, Item},
    },
    worker::{Command, MAX_FILES},
};
use crate::{Desk, palette};
use gpui_kit::{
    component::{
        ActiveTheme, Disableable, Icon, IconName, Sizable, WindowExt,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        scroll::Scrollbar,
        v_flex,
    },
    *,
};
use std::{ops::Range, path::PathBuf};

pub(super) struct Browser {
    pub open: bool,
    pub address: Entity<InputState>,
    pub scroll: UniformListScrollHandle,
    _events: Subscription,
}
impl Browser {
    pub fn new(w: &mut Window, cx: &mut Context<Desk>) -> Self {
        let address =
            cx.new(|cx| InputState::new(w, cx).placeholder("远程绝对路径，按 Enter 前往"));
        let events = cx.subscribe_in(&address, w, |desk, _, event, w, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                desk.go_remote(w, cx);
            }
        });
        Self {
            open: false,
            address,
            scroll: UniformListScrollHandle::new(),
            _events: events,
        }
    }
}

pub(super) fn name(t: &Target) -> String {
    if t.path.is_empty() {
        return "远程文件浏览".into();
    }
    if t.path == "/" {
        return "/".into();
    }
    let base = t.path.trim_end_matches('/');
    let leaf = base.rsplit('/').next().unwrap_or(base);
    if leaf.eq_ignore_ascii_case("output.xml")
        && let Some((parent, _)) = base.rsplit_once('/')
        && !parent.is_empty()
    {
        return format!("{}/{leaf}", parent.rsplit('/').next().unwrap_or(parent));
    }
    leaf.into()
}

impl Desk {
    pub(super) fn browse_remote(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(key) = &self.live.view.key else {
            return;
        };
        self.live.browser.open = true;
        self.live.send(Command::Browse(key.path.clone(), path));
        self.live.view.listing = None;
        cx.notify();
    }

    fn go_remote(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let raw = self.live.browser.address.read(cx).value();
        let Some(path) = directory::normalize(raw.trim()) else {
            w.push_notification("请输入以 / 开头的远程目录路径", cx);
            return;
        };
        self.browse_remote(path, cx);
    }

    fn choose_remote(
        &mut self,
        path: String,
        folder: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = &self.live.view;
        let Some(key) = &view.key else { return };
        let Some(account) = view.targets.get(&key.path) else {
            return;
        };
        let Some(listing) = &view.listing else { return };
        if listing.error.is_some() {
            return;
        }
        let current = folder && path == listing.path;
        if !current
            && !listing.entries.iter().any(|item| {
                item.directory == folder && directory::join(&listing.path, &item.name) == path
            })
        {
            return;
        }
        let target = account.at(if folder {
            format!("{}/", path.trim_end_matches('/'))
        } else {
            path
        });
        let plan = &mut self.prefs.live;
        if target.file()
            && plan.remote(&target.key()).is_none()
            && plan.explicit_count() >= MAX_FILES
        {
            w.push_notification(
                format!("最多同时监听 {MAX_FILES} 个文件，请先移除其他监听"),
                cx,
            );
            return;
        }
        plan.select_remote(target);
        self.live.browser.open = false;
        self.focus.focus(w, cx);
        self.sync_live(w, cx);
    }

    fn browser_row(&self, i: usize, base: &str, item: &Item, cx: &Context<Self>) -> AnyElement {
        let folder = item.directory;
        let path = directory::join(base, &item.name);
        let select = path.clone();
        let icon = if folder {
            IconName::Folder
        } else {
            IconName::FileText
        };
        let size = if folder {
            "目录".into()
        } else {
            item.size
                .map(super::workspace::size_label)
                .unwrap_or_default()
        };
        h_flex()
            .id(("ssh-entry", i))
            .test_support()
            .role(Role::ListItem)
            .aria_label(item.name.clone())
            .h(px(39.))
            .w_full()
            .px_4()
            .gap_2()
            .cursor_pointer()
            .text_sm()
            .hover(|v| v.bg(cx.theme().table_hover))
            .on_click(cx.listener(move |d, _, w, cx| {
                if folder {
                    d.browse_remote(path.clone(), cx);
                } else {
                    d.choose_remote(path.clone(), false, w, cx);
                }
            }))
            .child(Icon::new(icon).small().text_color(if folder {
                palette::accent(cx)
            } else {
                cx.theme().muted_foreground
            }))
            .child(div().flex_1().truncate().child(item.name.clone()))
            .child(
                div()
                    .w(px(88.))
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(size),
            )
            .child(
                Button::new(("ssh-watch-entry", i))
                    .small()
                    .ghost()
                    .label(if folder {
                        "监听目录"
                    } else {
                        "监听文件"
                    })
                    .on_click(cx.listener(move |d, _, w, cx| {
                        cx.stop_propagation();
                        d.choose_remote(select.clone(), folder, w, cx);
                    })),
            )
            .into_any_element()
    }

    pub(super) fn remote_browser(&self, cx: &Context<Self>) -> Div {
        let live = &self.live;
        let result = live.view.listing.as_ref();
        let path = result.map(|l| l.path.clone()).unwrap_or_default();
        let parent = directory::parent(&path);
        let refresh = path.clone();
        let ready = result.is_some_and(|l| l.error.is_none() && !l.path.is_empty());
        let count = result.map_or(0, |l| l.entries.len());
        let bar = h_flex()
            .flex_shrink_0()
            .gap_1p5()
            .h(px(52.))
            .px_3()
            .bg(palette::surface(cx))
            .border_y_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("ssh-home")
                    .small()
                    .ghost()
                    .label("主目录")
                    .on_click(cx.listener(|d, _, _, cx| d.browse_remote(String::new(), cx))),
            )
            .child(
                Button::new("ssh-up")
                    .small()
                    .ghost()
                    .icon(IconName::ArrowUp)
                    .tooltip("上一级目录")
                    .disabled(path == "/" || path.is_empty())
                    .on_click(cx.listener(move |d, _, _, cx| d.browse_remote(parent.clone(), cx))),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(Input::new(&live.browser.address).id("ssh-address").small()),
            )
            .child(
                Button::new("ssh-go")
                    .small()
                    .label("前往")
                    .on_click(cx.listener(|d, _, w, cx| d.go_remote(w, cx))),
            )
            .child(
                Button::new("ssh-refresh")
                    .small()
                    .ghost()
                    .icon(IconName::RefreshCw)
                    .tooltip("刷新目录")
                    .disabled(result.is_none())
                    .on_click(cx.listener(move |d, _, _, cx| d.browse_remote(refresh.clone(), cx))),
            )
            .child(
                Button::new("ssh-watch-here")
                    .small()
                    .primary()
                    .label("监听此目录")
                    .disabled(!ready)
                    .on_click(
                        cx.listener(move |d, _, w, cx| d.choose_remote(path.clone(), true, w, cx)),
                    ),
            );
        let mut body = div().flex_1().min_h_0().relative().overflow_hidden();
        if let Some(listing) = result.filter(|l| !l.entries.is_empty() && l.error.is_none()) {
            let listing = listing.clone();
            let list = uniform_list(
                "remote-entries",
                count,
                cx.processor(move |d, range: Range<usize>, _, cx| {
                    range
                        .map(|i| d.browser_row(i, &listing.path, &listing.entries[i], cx))
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&live.browser.scroll)
            .size_full();
            body = body
                .child(list)
                .child(Scrollbar::vertical(&live.browser.scroll));
        } else {
            let text = match result {
                None => "正在读取远程目录…".into(),
                Some(l) => l.error.clone().unwrap_or_else(|| {
                    "这里没有子目录或 XML 文件，可监听此目录并等待新文件。".into()
                }),
            };
            body = body.child(
                h_flex()
                    .size_full()
                    .justify_center()
                    .text_sm()
                    .text_color(if result.is_some() && !ready {
                        palette::status("FAIL", cx)
                    } else {
                        cx.theme().muted_foreground
                    })
                    .child(text),
            );
        }
        let help = format!(
            "{count} 项 · 点击目录进入，点击 XML 文件监听。监听目录会递归发现 output.xml，跳过符号链接。"
        );
        v_flex().flex_1().min_h_0().child(bar).child(body).child(
            div()
                .border_t_1()
                .border_color(cx.theme().border)
                .px_4()
                .py_2()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(help),
        )
    }

    pub(super) fn remote_folder(&self, root: &Target, cx: &Context<Self>) -> Div {
        let view = &self.live.view;
        let mut files = view
            .files
            .iter()
            .filter_map(|(key, info)| {
                let t = view.targets.get(key)?;
                root.discovers(t).then_some((key, t, info))
            })
            .collect::<Vec<_>>();
        files.sort_by(|(_, a, _), (_, b, _)| a.path.cmp(&b.path));
        let connected = view
            .connections
            .get(&root.key())
            .is_some_and(super::ssh::State::connected);
        let status = if !connected {
            "目录扫描已暂停"
        } else if view.scanning {
            "正在扫描此目录及子目录…"
        } else {
            "递归查找 output.xml · 扫描间隔 3 秒"
        };
        let mut list = v_flex()
            .id("remote-folder-files")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2();
        if files.is_empty() && connected && !view.scanning {
            list = list.child(
                h_flex()
                    .size_full()
                    .justify_center()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("尚未发现 output.xml。此目录或子目录中新建的文件会自动加入。"),
            );
        }
        for (i, (key, target, info)) in files.iter().enumerate() {
            let open: PathBuf = (*key).clone();
            let relative = target
                .path
                .strip_prefix(&root.path)
                .unwrap_or(&target.path)
                .to_string();
            let state = match view.connections.get(*key) {
                Some(super::ssh::State::Online) | None => info.state(),
                Some(s) => s.label(),
            };
            list = list.child(
                h_flex()
                    .id(("ssh-result", i))
                    .test_support()
                    .role(Role::ListItem)
                    .aria_label(relative.clone())
                    .h(px(44.))
                    .flex_shrink_0()
                    .gap_2()
                    .px_2()
                    .cursor_pointer()
                    .text_sm()
                    .hover(|v| v.bg(cx.theme().table_hover))
                    .on_click(cx.listener(move |d, _, w, cx| {
                        d.prefs.live.selected = Some(open.clone());
                        d.sync_live(w, cx);
                    }))
                    .child(
                        Icon::new(IconName::FileText)
                            .small()
                            .text_color(palette::accent(cx)),
                    )
                    .child(div().flex_1().truncate().child(relative))
                    .child(div().text_color(palette::status(state, cx)).child(state))
                    .child(Icon::new(IconName::ChevronRight).small()),
            );
        }
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                h_flex()
                    .px_4()
                    .h(px(44.))
                    .flex_shrink_0()
                    .bg(palette::surface(cx))
                    .text_sm()
                    .child(format!("已发现 {} 个文件 · {status}", files.len())),
            )
            .child(list)
    }
}
