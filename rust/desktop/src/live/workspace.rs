use super::{Desk, ssh::State, worker::Command};
use crate::{desk::Pick, palette};
use gpui_kit::{
    component::IconName as Glyph,
    component::{
        ActiveTheme, Disableable, Icon, Sizable, WindowExt,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        menu::{DropdownMenu, PopupMenuItem},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::path::{Path, PathBuf};
use xml_merge_core::live::{Action, Expansion, Level, Scope, Summary};

fn file_label(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if name.eq_ignore_ascii_case("output.xml")
        && let Some(parent) = path.parent().and_then(Path::file_name)
    {
        return format!("{}/{}", parent.to_string_lossy(), name);
    }
    name.into_owned()
}

fn state_color(info: &Summary, cx: &App) -> Hsla {
    if info.error.is_some() {
        palette::status("FAIL", cx)
    } else if info.complete {
        palette::status(info.outcome.label(), cx)
    } else if info.catching_up() {
        palette::accent(cx)
    } else {
        palette::status("SKIP", cx)
    }
}

fn scope_label(scope: Scope) -> &'static str {
    match scope {
        Scope::All => "全部字段",
        Scope::Test => "用例",
        Scope::Keyword => "关键字",
        Scope::Message => "日志正文",
    }
}
pub(super) fn size_label(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1048576 {
        format!("{:.1} KiB", bytes as f64 / 1024.)
    } else {
        format!("{:.1} MiB", bytes as f64 / 1048576.)
    }
}
fn age(info: &Summary) -> String {
    let Some(seconds) = info
        .modified
        .and_then(|t| t.elapsed().ok())
        .map(|v| v.as_secs())
    else {
        return String::new();
    };
    match seconds {
        0..=59 => format!("{seconds} 秒前更新"),
        60..=3599 => format!("{} 分钟前更新", seconds / 60),
        _ => format!("{} 小时前更新", seconds / 3600),
    }
}

impl Desk {
    pub(crate) fn live_controls(&self, cx: &Context<Self>) -> Div {
        h_flex()
            .gap_2()
            .child(
                Button::new("live-path")
                    .ghost()
                    .icon(Glyph::FileText)
                    .label("指定路径")
                    .on_click(cx.listener(|d, _, w, cx| d.live_path(w, cx))),
            )
            .child(
                Button::new("live-ssh")
                    .icon(Glyph::SquareTerminal)
                    .label("SSH 监听")
                    .on_click(cx.listener(|d, _, w, cx| d.ssh_dialog(None, w, cx))),
            )
            .child(
                Button::new("live-dir")
                    .icon(Glyph::FolderOpen)
                    .label("监听目录")
                    .on_click(cx.listener(|d, _, w, cx| d.pick(Pick::WatchDirectory, w, cx))),
            )
            .child(
                Button::new("live-file")
                    .primary()
                    .icon(Glyph::Plus)
                    .label("添加 XML")
                    .on_click(cx.listener(|d, _, w, cx| d.pick(Pick::WatchFiles, w, cx))),
            )
    }

    fn live_path(&self, w: &mut Window, cx: &mut Context<Self>) {
        let input =
            cx.new(|cx| InputState::new(w, cx).placeholder("完整路径，例如 /tmp/run/output.xml"));
        let owner = cx.weak_entity();
        input.focus_handle(cx).focus(w, cx);
        w.open_dialog(cx, move |dialog, _, cx| {
            let owner = owner.clone();
            let field = input.clone();
            dialog
                .title("监听指定文件")
                .width(px(550.))
                .child(Input::new(&input).cleanable(true))
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("文件尚未创建时将等待写入。请选择本机可以访问的 XML 路径。"),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("cancel-path")
                                .label("取消")
                                .on_click(|_, w, cx| w.close_dialog(cx)),
                        )
                        .child(
                            Button::new("watch-path")
                                .primary()
                                .label("开始监听")
                                .on_click(move |_, w, cx| {
                                    let path = PathBuf::from(field.read(cx).value().trim());
                                    if !path.is_absolute()
                                        || !path
                                            .extension()
                                            .is_some_and(|e| e.eq_ignore_ascii_case("xml"))
                                    {
                                        w.push_notification("请输入以 .xml 结尾的绝对路径", cx);
                                        return;
                                    }
                                    w.close_dialog(cx);
                                    let _ = owner
                                        .update(cx, |d, cx| d.add_live(vec![path], false, w, cx));
                                }),
                        ),
                )
        });
    }

    pub(crate) fn live_workspace(&self, cx: &Context<Self>) -> Div {
        let view = &self.live.view;
        let mut panel = v_flex().flex_1().min_w_0().h_full();
        for text in [&view.warning, &self.live.error] {
            if !text.is_empty() {
                panel = panel.child(
                    div()
                        .px_4()
                        .py_2()
                        .text_sm()
                        .text_color(palette::status("FAIL", cx))
                        .child(text.clone()),
                );
            }
        }
        if let (Some(info), Some(key)) = (self.live.summary(), &view.key) {
            let path = key.path.clone();
            let refresh = key.clone();
            let target = view.targets.get(&path);
            let file = target.is_none_or(|t| t.file());
            let remote = view.connections.get(&path);
            let display = target.map_or_else(|| path.display().to_string(), |t| t.label());
            let count = info.counts;
            let heading = if info.title.is_empty() {
                target.map_or_else(|| file_label(&path), super::browser::name)
            } else {
                info.title.clone()
            };
            let stat = |name: &'static str, num: usize, status: &str| {
                h_flex()
                    .gap_1()
                    .text_size(px(13.))
                    .text_color(palette::status(status, cx))
                    .child(name)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(num.to_string()),
                    )
            };
            panel = panel.child(
                h_flex()
                    .flex_shrink_0()
                    .h(px(64.))
                    .px_4()
                    .gap_3()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .truncate()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_size(px(17.))
                                            .child(heading),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(px(12.))
                                            .text_color(state_color(info, cx))
                                            .child(if info.nodes == 0 && remote.is_some() {
                                                "SSH"
                                            } else {
                                                info.state()
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(display),
                            ),
                    )
                    .when(file, |v| {
                        v.child(stat("通过", count.passed, "PASS"))
                            .child(stat("失败", count.failed, "FAIL"))
                            .child(stat("跳过", count.skipped, "SKIP"))
                    })
                    .when(count.other > 0, |v| v.child(stat("其他", count.other, "")))
                    .when_some(target.filter(|t| !t.path.is_empty()), |v, t| {
                        let path = t.path.clone();
                        v.child(
                            Button::new("ssh-copy-path")
                                .small()
                                .ghost()
                                .icon(Glyph::Copy)
                                .tooltip("复制远程路径")
                                .on_click(move |_, w, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                                    w.push_notification("已复制远程路径", cx);
                                }),
                        )
                    })
                    .when(target.is_none(), |v| {
                        v.child(
                            Button::new("live-reveal")
                                .small()
                                .ghost()
                                .icon(Glyph::FolderOpen)
                                .tooltip("显示源文件")
                                .on_click(move |_, _, cx| cx.reveal_path(&path)),
                        )
                        .child(
                            Button::new("live-reload")
                                .small()
                                .ghost()
                                .icon(Glyph::RefreshCw)
                                .tooltip("从头重建索引")
                                .on_click(cx.listener(move |d, _, _, _| {
                                    d.live.send(Command::Reload(refresh.clone()))
                                })),
                        )
                    }),
            );
            if let (Some(target), Some(state)) = (target, remote) {
                panel = panel.child(self.ssh_status(target, key, state, cx));
                let browsing = self.live.browsing();
                if browsing {
                    panel = panel.child(self.remote_browser(cx));
                } else if target.directory() {
                    panel = panel.child(self.remote_folder(target, cx));
                }
                if browsing || !file || (info.nodes == 0 && info.error.is_none()) {
                    return h_flex()
                        .flex_1()
                        .min_h_0()
                        .items_stretch()
                        .child(self.live_sidebar(cx))
                        .child(panel);
                }
            }
            if let Some(error) = &info.error {
                panel = panel.child(
                    div()
                        .px_4()
                        .pb_2()
                        .text_sm()
                        .text_color(palette::status("FAIL", cx))
                        .child(error.clone()),
                );
            }
            panel = panel
                .child(self.live_status(info, cx))
                .child(self.live_toolbar(cx))
                .child(self.live_tree(cx))
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .h(px(32.))
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .px_4()
                        .gap_3()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!(
                            "{} 个节点 · {} 行可见",
                            info.nodes, view.page.total
                        ))
                        .child(if info.catching_up() {
                            format!(
                                "{:.1} / {:.1} MiB",
                                info.consumed as f64 / 1048576.,
                                info.length as f64 / 1048576.
                            )
                        } else {
                            size_label(info.length)
                        })
                        .child(div().flex_1())
                        .when(info.generation > 0, |v| v.child("已重建索引"))
                        .child(if info.complete {
                            "已读到 XML 结尾".into()
                        } else {
                            age(info)
                        }),
                );
        } else {
            let waiting = !self.prefs.live.directories.is_empty();
            panel = panel.child(
                v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .pb_8()
                    .child(
                        div().p_4().rounded_xl().bg(palette::tinted(cx)).child(
                            Icon::new(Glyph::SquareTerminal)
                                .size(px(34.))
                                .text_color(palette::accent(cx)),
                        ),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(21.))
                            .child(if waiting {
                                "等待发现 output.xml"
                            } else {
                                "实时查看 Robot 日志"
                            }),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(if waiting {
                                "自动检查目录和子目录，也可以直接添加 XML 文件。"
                            } else {
                                "拖入本地 XML 或目录，或点击「SSH 监听」连接远程主机。"
                            }),
                    )
                    .child(
                        Button::new("live-add-empty")
                            .primary()
                            .mt_3()
                            .label("选择 XML 文件")
                            .icon(Glyph::FolderOpen)
                            .on_click(cx.listener(|d, _, w, cx| d.pick(Pick::WatchFiles, w, cx))),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("只读访问 · 不上传日志 · 更新取决于 Robot 写入进度"),
                    ),
            );
        }
        h_flex()
            .flex_1()
            .min_h_0()
            .items_stretch()
            .child(self.live_sidebar(cx))
            .child(panel)
    }

    fn live_sidebar(&self, cx: &Context<Self>) -> Stateful<Div> {
        let mut sidebar = v_flex()
            .id("live-sidebar")
            .overflow_y_scroll()
            .w(px(212.))
            .h_full()
            .flex_shrink_0()
            .bg(palette::surface(cx))
            .border_r_1()
            .border_color(cx.theme().border)
            .px_2()
            .py_3()
            .gap_1();
        let caption = |text: String| {
            div()
                .mx_2()
                .mt_1()
                .mb_1()
                .font_weight(FontWeight::SEMIBOLD)
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(text)
        };
        sidebar = sidebar.child(caption(format!(
            "实时监听  ·  {}",
            self.live
                .view
                .files
                .iter()
                .filter(|(p, _)| self.live.view.targets.get(p).is_none_or(|t| t.file()))
                .count()
        )));
        for (i, (path, info)) in self.live.view.files.iter().enumerate() {
            let selected = self.live.view.key.as_ref().is_some_and(|k| k.path == *path);
            let open = path.clone();
            let remove = path.clone();
            let target = self.live.view.targets.get(path);
            let file = target.is_none_or(|t| t.file());
            let removed_target = target.cloned();
            let connection = self.live.view.connections.get(path);
            let label = target.map_or_else(
                || file_label(path),
                |t| {
                    if t.file() && !info.title.is_empty() {
                        format!("SSH · {} · {}", t.host, super::browser::name(t))
                    } else {
                        format!("SSH · {}@{}", t.username, t.host)
                    }
                },
            );
            let title = if info.title.is_empty() {
                target.map_or_else(|| label.clone(), super::browser::name)
            } else {
                info.title.clone()
            };
            let counts = info.counts;
            let tone = match connection {
                Some(State::Failed(_) | State::Unreadable(_) | State::Changed(_)) => {
                    palette::status("FAIL", cx)
                }
                Some(State::Online) if !file => palette::accent(cx),
                Some(State::Online) | None => state_color(info, cx),
                _ => palette::accent(cx),
            };
            let state = match connection {
                Some(State::Online) if !file => {
                    if target.is_some_and(|t| t.directory()) {
                        "监听目录"
                    } else {
                        "浏览中"
                    }
                }
                Some(State::Online) | None => info.state(),
                Some(s) => s.label(),
            };
            sidebar = sidebar.child(
                v_flex()
                    .id(("live-run", i))
                    .test_support()
                    .role(Role::Tab)
                    .aria_label(title.clone())
                    .aria_selected(selected)
                    .flex_shrink_0()
                    .gap_0p5()
                    .border_1()
                    .rounded_md()
                    .px_2()
                    .py_1p5()
                    .cursor_pointer()
                    .border_color(if selected {
                        palette::accent(cx).opacity(0.45)
                    } else {
                        transparent_black()
                    })
                    .when(selected, |v| v.bg(palette::tinted(cx)))
                    .hover(|v| v.bg(cx.theme().table_hover))
                    .on_click(cx.listener(move |d, _, w, cx| {
                        d.prefs.live.selected = Some(open.clone());
                        d.sync_live(w, cx);
                    }))
                    .child(
                        h_flex()
                            .gap_1p5()
                            .when(file, |v| {
                                v.child(div().size(px(7.)).rounded_full().bg(tone))
                            })
                            .when(!file, |v| {
                                v.child(Icon::new(Glyph::Folder).small().text_color(tone))
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                Button::new(("remove-run", i))
                                    .xsmall()
                                    .ghost()
                                    .icon(Glyph::Close)
                                    .tooltip("移除监听，保留原文件")
                                    .on_click(cx.listener(move |d, _, w, cx| {
                                        cx.stop_propagation();
                                        if let Some(target) = &removed_target {
                                            d.prefs.live.remove_remote(target);
                                        } else {
                                            d.prefs.live.remove(&remove);
                                        }
                                        d.sync_live(w, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .truncate()
                            .text_color(cx.theme().muted_foreground)
                            .child(label),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .text_xs()
                            .child(div().text_color(tone).child(state))
                            .child(div().flex_1())
                            .when(file, |v| {
                                v.child(
                                    div()
                                        .text_color(palette::status("PASS", cx))
                                        .child(format!("✓ {}", counts.passed)),
                                )
                                .child(
                                    div()
                                        .text_color(palette::status("FAIL", cx))
                                        .child(format!("× {}", counts.failed)),
                                )
                            }),
                    ),
            );
        }
        if !self.prefs.live.directories.is_empty() {
            sidebar = sidebar.child(caption("监听目录".into()));
            for (i, dir) in self.prefs.live.directories.iter().enumerate() {
                let remove = dir.clone();
                sidebar = sidebar.child(
                    h_flex()
                        .px_2()
                        .gap_1()
                        .flex_shrink_0()
                        .child(Icon::new(Glyph::Folder).small())
                        .child(
                            div().flex_1().truncate().text_xs().child(
                                dir.file_name()
                                    .unwrap_or(dir.as_os_str())
                                    .to_string_lossy()
                                    .into_owned(),
                            ),
                        )
                        .child(
                            Button::new(("remove-dir", i))
                                .xsmall()
                                .ghost()
                                .icon(Glyph::Close)
                                .tooltip(format!("停止监听 {}", dir.display()))
                                .on_click(cx.listener(move |d, _, w, cx| {
                                    d.prefs.live.directories.retain(|p| p != &remove);
                                    d.prefs.live.excluded.retain(|p| {
                                        d.prefs
                                            .live
                                            .directories
                                            .iter()
                                            .any(|root| p.starts_with(root))
                                    });
                                    d.sync_live(w, cx);
                                })),
                        ),
                );
            }
        }
        sidebar
    }

    fn live_status(&self, info: &Summary, cx: &Context<Self>) -> Div {
        let page = &self.live.view.page;
        let following = page.following && !info.complete;
        let current = info.current;
        let failure = info.first_failure;
        let message = if info.catching_up() {
            format!(
                "正在建立索引  {:.0}%",
                100. * info.consumed as f64 / info.length as f64
            )
        } else if info.complete {
            format!("已结束  ·  {} 个用例", info.counts.total())
        } else if !info.active.is_empty() {
            format!("最近执行  ·  {}", info.active)
        } else if info.error.is_some() {
            "仅显示已解析的内容".into()
        } else {
            "等待 XML 写入".to_string()
        };
        h_flex()
            .h(px(42.))
            .flex_shrink_0()
            .px_3()
            .gap_2()
            .bg(palette::surface(cx))
            .border_y_1()
            .border_color(cx.theme().border)
            .child(
                Icon::new(Glyph::SquareTerminal)
                    .small()
                    .text_color(palette::accent(cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.))
                    .child(message),
            )
            .child(
                Button::new("live-failure")
                    .small()
                    .ghost()
                    .label("首处失败")
                    .disabled(failure.is_none())
                    .when(failure.is_some(), |v| {
                        v.text_color(palette::status("FAIL", cx))
                    })
                    .on_click(cx.listener(move |d, _, w, cx| {
                        if let Some(id) = failure {
                            d.live_context(Action::Locate(id), w, cx)
                        }
                    })),
            )
            .when(!info.complete, |v| {
                v.child(
                    Button::new("live-current")
                        .small()
                        .ghost()
                        .label("定位当前")
                        .disabled(current.is_none())
                        .on_click(cx.listener(move |d, _, w, cx| {
                            if let Some(id) = current {
                                d.live_context(Action::Locate(id), w, cx)
                            }
                        })),
                )
            })
            .child(
                Button::new("live-follow")
                    .small()
                    .icon(if following {
                        Glyph::Pause
                    } else {
                        Glyph::ArrowDown
                    })
                    .label(if following {
                        "暂停跟随".into()
                    } else if page.unread > 0 {
                        format!("新增 {} · 回到最新", page.unread)
                    } else if info.complete {
                        "定位末尾".into()
                    } else {
                        "恢复跟随".into()
                    })
                    .when(!following && !info.complete, |v| v.primary())
                    .on_click(cx.listener(move |d, _, w, cx| {
                        d.live_context(Action::Follow(!following), w, cx)
                    })),
            )
    }

    fn live_toolbar(&self, cx: &Context<Self>) -> Div {
        let live = &self.live;
        let page = &live.view.page;
        let active = live.filter.enabled();
        let owner = cx.weak_entity();
        let scope = live.filter.scope;
        let scope_menu = Button::new("live-scope")
            .small()
            .ghost()
            .label(scope_label(scope))
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for pick in [Scope::All, Scope::Test, Scope::Keyword, Scope::Message] {
                    let owner = owner.clone();
                    menu = menu.item(
                        PopupMenuItem::new(scope_label(pick))
                            .checked(scope == pick)
                            .on_click(move |_, _, cx| {
                                let _ = owner.update(cx, |d, cx| {
                                    d.live.filter.scope = pick;
                                    d.live.apply_filter();
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            });
        let owner = cx.weak_entity();
        let timestamps = self.prefs.live.timestamps;
        let options = Button::new("tree-options")
            .small()
            .ghost()
            .icon(Glyph::Settings2)
            .tooltip("展开、折叠与时间戳")
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                for (title, mode) in [
                    ("默认展开失败路径", Expansion::Default),
                    ("全部展开", Expansion::All),
                    ("全部折叠", Expansion::None),
                ] {
                    let owner = owner.clone();
                    menu = menu.item(PopupMenuItem::new(title).on_click(move |_, _, cx| {
                        let _ = owner.update(cx, |d, _| d.live.act(Action::Expand(mode)));
                    }));
                }
                let owner = owner.clone();
                menu.separator().item(
                    PopupMenuItem::new("显示时间戳")
                        .checked(timestamps)
                        .on_click(move |_, _, cx| {
                            let _ = owner.update(cx, |d, cx| {
                                d.prefs.live.timestamps = !timestamps;
                                d.save();
                                cx.notify();
                            });
                        }),
                )
            });
        let mut bar = h_flex()
            .flex_shrink_0()
            .gap_1()
            .h(px(48.))
            .px_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(scope_menu)
            .child(
                div().flex_1().min_w(px(105.)).child(
                    Input::new(&live.search)
                        .small()
                        .prefix(Glyph::Search)
                        .cleanable(true),
                ),
            )
            .when(active, |v| {
                v.child(
                    div()
                        .ml_1()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(if page.searching || live.filter_due.is_some() {
                            "查找中".into()
                        } else {
                            format!("{}/{}", page.position, page.matches)
                        }),
                )
                .child(
                    Button::new("hit-prev")
                        .xsmall()
                        .ghost()
                        .icon(Glyph::ArrowUp)
                        .disabled(page.matches == 0)
                        .tooltip("上一项 · Shift+Enter")
                        .on_click(cx.listener(|d, _, _, _| d.live.act(Action::Step(true)))),
                )
                .child(
                    Button::new("hit-next")
                        .xsmall()
                        .ghost()
                        .icon(Glyph::ArrowDown)
                        .disabled(page.matches == 0)
                        .tooltip("下一项 · Enter")
                        .on_click(cx.listener(|d, _, _, _| d.live.act(Action::Step(false)))),
                )
            });
        for (label, level) in [
            ("全部", Level::All),
            ("仅看失败", Level::Failed),
            ("ERROR", Level::Error),
            ("WARN", Level::Warn),
        ] {
            bar = bar.child(
                Button::new(label)
                    .small()
                    .label(label)
                    .when(live.filter.level != level, |v| v.ghost())
                    .on_click(cx.listener(move |d, _, _, cx| {
                        d.live.filter.level = level;
                        d.live.apply_filter();
                        cx.notify();
                    })),
            );
        }
        bar.when(active, |v| {
            v.child(
                Button::new("live-context")
                    .small()
                    .ghost()
                    .icon(Glyph::Network)
                    .tooltip("查看完整上下文 · Esc")
                    .on_click(cx.listener(|d, _, w, cx| d.live_context(Action::Context, w, cx))),
            )
        })
        .child(options)
    }
}
