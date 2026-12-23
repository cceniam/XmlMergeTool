use super::{
    Desk,
    worker::{Command, Inspect},
};
use crate::palette;
use gpui_kit::{
    component::IconName as Glyph,
    component::{
        ActiveTheme, Disableable, Icon, Sizable, WindowExt,
        button::{Button, ButtonVariants as _},
        h_flex,
        label::Label,
        menu::{ContextMenuExt, PopupMenuItem},
        scroll::Scrollbar,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::{cell::Cell, ops::Range, rc::Rc};
use xml_merge_core::live::{Action, Detail, Kind, Row, Status};

fn duration(ms: i64) -> String {
    if ms < 1000 {
        format!("{ms} ms")
    } else if ms < 60000 {
        format!("{:.3} s", ms as f64 / 1000.)
    } else {
        format!(
            "{:02}:{:02}:{:02}",
            ms / 3600000,
            ms / 60000 % 60,
            ms / 1000 % 60
        )
    }
}

fn color(row: &Row, cx: &App) -> Hsla {
    match row.status {
        Status::Fail | Status::Error => palette::status("FAIL", cx),
        Status::Skip | Status::Warn => palette::status("SKIP", cx),
        Status::Pass => palette::status("PASS", cx),
        Status::Open => palette::accent(cx),
        _ => cx.theme().muted_foreground,
    }
}

// Keep an enormous single message out of one text layout. Boundaries use
// byte offsets rounded down to code points so adjacent pages join exactly.
const TEXT_PAGE: usize = 8192;
fn text_page(text: &str, page: usize) -> &str {
    let start = text.floor_char_boundary((page * TEXT_PAGE).min(text.len()));
    let end = text.floor_char_boundary(((page + 1) * TEXT_PAGE).min(text.len()));
    &text[start..end]
}

fn highlighted(text: &str, query: &str, cx: &App) -> StyledText {
    let label = StyledText::new(text.to_owned());
    if query.is_empty() {
        return label;
    }
    let style = HighlightStyle {
        background_color: Some(
            rgb(if cx.theme().is_dark() {
                0x705715
            } else {
                0xffec9b
            })
            .into(),
        ),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..Default::default()
    };
    let normalized = text.to_lowercase();
    if normalized.len() != text.len() {
        return label;
    }
    label.with_highlights(normalized.match_indices(query).filter_map(|(at, s)| {
        let range = at..at + s.len();
        text.get(range.clone()).map(|_| (range, style))
    }))
}

fn copy(text: String, window: &mut Window, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    window.push_notification("已复制到剪贴板", cx);
}

impl Desk {
    pub(super) fn show_live_detail(
        &self,
        detail: Detail,
        kind: Inspect,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match kind {
            Inspect::Copy => return copy(detail.node.name, w, cx),
            Inspect::Failure => return copy(detail.failure, w, cx),
            Inspect::Arguments => return copy(detail.node.args, w, cx),
            Inspect::Source => {
                if detail.node.source.is_empty() {
                    w.push_notification("XML 未提供源码位置", cx);
                } else {
                    copy(detail.node.source, w, cx);
                }
                return;
            }
            Inspect::Show => (),
        }
        let path = detail.path.join("   ›   ");
        let node = Rc::new(detail.node);
        let title = if node.label == detail.status.label() {
            format!("{} 日志", node.label)
        } else {
            format!("{}   {}", node.label, detail.status.label())
        };
        let query = self.live.view.page.filter.query.clone();
        let elapsed = node.elapsed_ms.map(duration).unwrap_or_default();
        fn values<'a>(
            n: &'a xml_merge_core::live::Node,
            elapsed: &'a str,
        ) -> [(&'static str, &'a str); 7] {
            [
                ("内容", &n.name),
                ("参数", &n.args),
                ("详情", &n.details),
                ("状态信息", &n.reason),
                ("源码", &n.source),
                ("时间", &n.time),
                ("耗时", elapsed),
            ]
        }
        let pages = values(&node, &elapsed).map(|(_, text)| {
            let first = if query.is_empty() || text.len() <= TEXT_PAGE {
                0
            } else {
                text.to_lowercase()
                    .find(&query)
                    .unwrap_or(0)
                    .min(text.len() - 1)
                    / TEXT_PAGE
            };
            Rc::new(Cell::new(first))
        });
        w.open_dialog(cx, move |dlg, _, cx| {
            let name = node.clone();
            let text = node.clone();
            let mut fields = v_flex()
                .id("live-fields")
                .gap_3()
                .max_h(px(308.))
                .overflow_y_scroll()
                .pr_2();
            for (i, (key, value)) in values(&node, &elapsed).into_iter().enumerate() {
                if value.is_empty() {
                    continue;
                }
                let count = value.len().div_ceil(TEXT_PAGE);
                let page = pages[i].get();
                let mut header = h_flex()
                    .gap_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(key);
                if count > 1 {
                    let back = pages[i].clone();
                    let next = back.clone();
                    header = header
                        .child(div().flex_1())
                        .child(
                            Button::new(("prev-field", i))
                                .xsmall()
                                .ghost()
                                .icon(Glyph::ChevronLeft)
                                .disabled(page == 0)
                                .on_click(move |_, w, _| {
                                    back.set(page.saturating_sub(1));
                                    w.refresh();
                                }),
                        )
                        .child(format!("{} / {count}", page + 1))
                        .child(
                            Button::new(("next-field", i))
                                .xsmall()
                                .ghost()
                                .icon(Glyph::ChevronRight)
                                .disabled(page + 1 >= count)
                                .on_click(move |_, w, _| {
                                    next.set((page + 1).min(count - 1));
                                    w.refresh();
                                }),
                        );
                }
                fields = fields.child(
                    v_flex().gap_1().flex_shrink_0().child(header).child(
                        Label::new(text_page(value, page).to_owned())
                            .id(("detail-field", i))
                            .when(!query.is_empty(), |v| v.highlights(query.clone()))
                            .selectable(true)
                            .text_sm(),
                    ),
                );
            }
            dlg.title(title.clone())
                .width(px(720.))
                .when(!path.is_empty(), |v| {
                    v.child(
                        div()
                            .truncate()
                            .text_sm()
                            .text_color(palette::accent(cx))
                            .child(path.clone()),
                    )
                })
                .child(fields)
                .footer(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .child(
                            Button::new("live-copy-name")
                                .ghost()
                                .icon(Glyph::Copy)
                                .label("复制内容")
                                .on_click(move |_, w, cx| copy(name.name.clone(), w, cx)),
                        )
                        .child(
                            Button::new("live-copy-all")
                                .ghost()
                                .label("复制全部字段")
                                .on_click(move |_, w, cx| copy(text.text(), w, cx)),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::new("close-live-detail")
                                .primary()
                                .label("关闭")
                                .on_click(|_, w, cx| w.close_dialog(cx)),
                        ),
                )
        });
    }

    fn live_row(&self, row: &Row, cx: &Context<Self>) -> AnyElement {
        let page = &self.live.view.page;
        let id = row.id;
        let node = &row.node;
        let selected = page.selected == Some(id);
        let message = row.kind == Kind::Message;
        let expandable = row.expandable;
        let tone = color(row, cx);
        let query = &page.filter.query;
        let muted = cx.theme().muted_foreground;
        let indent = 8. + (row.depth.min(14) as f32) * 16.;
        let title = &node.name;
        let failed = row.status.failed();
        let has_args = !node.args.is_empty();
        let preview = if !message
            && !node.reason.is_empty()
            && (!has_args || (!query.is_empty() && node.reason.to_lowercase().contains(query)))
        {
            &node.reason
        } else {
            &node.args
        };
        let owner = cx.weak_entity();
        let key = self.live.view.key.clone();
        let label_color = if !row.status.failed() && matches!(row.kind, Kind::Suite | Kind::Test) {
            palette::accent(cx)
        } else {
            tone
        };
        h_flex()
            .id(("live-row", id as usize))
            .test_support()
            .role(Role::TreeItem)
            .aria_label(format!("{} {} {}", node.label, title, row.status.label()))
            .aria_selected(selected)
            .when(expandable, |v| v.aria_expanded(row.expanded))
            .w_full()
            .h(px(33.))
            .pr_3()
            .pl(px(indent))
            .gap_1p5()
            .cursor_pointer()
            .text_size(px(13.))
            .border_l_2()
            .border_color(if selected {
                palette::accent(cx)
            } else {
                transparent_black()
            })
            .when(selected, |v| v.bg(palette::tinted(cx)))
            .when(!selected && row.matched, |v| v.bg(palette::surface(cx)))
            .hover(|v| v.bg(cx.theme().table_hover))
            .on_click(cx.listener(move |desk, _, _, _| {
                if expandable {
                    desk.live.act(Action::Toggle(id));
                } else {
                    desk.live.inspect(id, Inspect::Show);
                }
            }))
            .when(self.prefs.live.timestamps, |v| {
                v.child(
                    div()
                        .w(px(87.))
                        .flex_shrink_0()
                        .text_size(px(11.))
                        .text_color(muted)
                        .child(
                            node.time
                                .split_whitespace()
                                .next_back()
                                .unwrap_or("—")
                                .to_string(),
                        ),
                )
            })
            .child(
                h_flex()
                    .w(px(15.))
                    .justify_center()
                    .flex_shrink_0()
                    .when(expandable, |v| {
                        v.child(
                            Icon::new(if row.expanded {
                                Glyph::ChevronDown
                            } else {
                                Glyph::ChevronRight
                            })
                            .small()
                            .text_color(muted),
                        )
                    }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .rounded_sm()
                    .px_1p5()
                    .text_color(label_color)
                    .bg(label_color.opacity(0.10))
                    .child(node.label.clone()),
            )
            .child(
                h_flex()
                    .min_w_0()
                    .flex_1()
                    .overflow_hidden()
                    .gap_2()
                    .child(
                        div()
                            .truncate()
                            .min_w_0()
                            .when(!message, |v| v.font_weight(FontWeight::SEMIBOLD))
                            .when(message && row.status != Status::Log, |v| v.text_color(tone))
                            .child(highlighted(title, query, cx)),
                    )
                    .when(!preview.is_empty(), |v| {
                        v.child(
                            div()
                                .truncate()
                                .text_color(muted)
                                .child(highlighted(preview, query, cx)),
                        )
                    }),
            )
            .when(row.status == Status::Fail && !message, |v| {
                v.child(
                    Button::new(("copy-fail", id as usize))
                        .xsmall()
                        .ghost()
                        .icon(Glyph::Copy)
                        .tooltip("复制失败信息")
                        .on_click(cx.listener(move |d, _, _, cx| {
                            cx.stop_propagation();
                            d.live.inspect(id, Inspect::Failure);
                        })),
                )
            })
            .when(!message && row.status != Status::Log, |v| {
                v.child(
                    div()
                        .rounded_md()
                        .px_1p5()
                        .flex_shrink_0()
                        .text_size(px(11.))
                        .text_color(tone)
                        .bg(tone.opacity(0.10))
                        .child(row.status.label()),
                )
            })
            .when(!message, |v| {
                v.child(
                    div()
                        .w(px(68.))
                        .text_right()
                        .flex_shrink_0()
                        .text_size(px(12.))
                        .text_color(muted)
                        .child(node.elapsed_ms.map(duration).unwrap_or_default()),
                )
            })
            .child(
                Button::new(("live-more", id as usize))
                    .xsmall()
                    .ghost()
                    .icon(Glyph::Ellipsis)
                    .tooltip("查看详情 · 右键打开菜单")
                    .on_click(cx.listener(move |d, _, _, cx| {
                        cx.stop_propagation();
                        d.live.inspect(id, Inspect::Show);
                    })),
            )
            .context_menu(move |mut menu, _, _| {
                let item =
                    |title: &'static str, inspect: Option<Inspect>, action: Option<Action>| {
                        let owner = owner.clone();
                        let key = key.clone();
                        PopupMenuItem::new(title).on_click(move |_, w, cx| {
                            let _ = owner.update(cx, |d, cx| {
                                if key != d.live.view.key {
                                    return;
                                }
                                if let Some(kind) = inspect {
                                    d.live.inspect(id, kind);
                                }
                                if let Some(a) = action.clone() {
                                    if matches!(a, Action::Locate(_) | Action::Parent(_)) {
                                        d.live_context(a, w, cx);
                                    } else {
                                        d.live.act(a);
                                    }
                                }
                            });
                        })
                    };
                menu = menu
                    .item(item("查看节点详情", Some(Inspect::Show), None))
                    .item(item(
                        if message {
                            "复制日志正文"
                        } else {
                            "复制名称"
                        },
                        Some(Inspect::Copy),
                        None,
                    ));
                if has_args {
                    menu = menu.item(item("复制参数", Some(Inspect::Arguments), None));
                }
                menu = menu.item(item("复制源码位置", Some(Inspect::Source), None));
                if failed {
                    menu = menu.item(item("复制失败信息", Some(Inspect::Failure), None));
                }
                menu =
                    menu.separator()
                        .item(item("查看完整上下文", None, Some(Action::Locate(id))));
                if expandable {
                    menu = menu.item(item("展开当前子树", None, Some(Action::Subtree(id))));
                }
                menu.item(item("折叠同级", None, Some(Action::CollapseSiblings(id))))
                    .item(item("定位到父级", None, Some(Action::Parent(id))))
            })
            .into_any_element()
    }

    pub(super) fn live_tree(&self, cx: &Context<Self>) -> Stateful<Div> {
        let live = &self.live;
        let page = &live.view.page;
        let panel = div()
            .id("live-log")
            .role(Role::Tree)
            .aria_label("执行日志树")
            .flex_1()
            .relative()
            .min_h_0()
            .overflow_hidden();
        if page.total == 0 {
            let text = if page.searching {
                "正在搜索日志…"
            } else if page.filter.enabled() {
                "没有匹配的节点"
            } else if !live.error.is_empty() || live.summary().is_some_and(|s| s.error.is_some()) {
                "暂无可显示的节点"
            } else {
                "等待 Robot 写入执行节点…"
            };
            return panel.child(
                h_flex()
                    .size_full()
                    .justify_center()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(text),
            );
        }
        let list = uniform_list(
            "live-tree",
            page.total,
            cx.processor(|d, range: Range<usize>, _, cx| {
                let live = &mut d.live;
                let page = &live.view.page;
                if range.len() > 1
                    && (range.start < page.start || range.end > page.start + page.rows.len())
                    && live.requested.is_none()
                    && let Some(key) = &live.view.key
                {
                    live.requested = Some(range.start);
                    live.send(Command::Scroll(key.clone(), range.start));
                }
                // UniformList measures one row separately. Only real
                // viewport changes should move the session's paused anchor.
                if range.len() > 1
                    && !page.following
                    && live.view.top != range.start
                    && let Some(key) = &live.view.key
                    && let Some(first) = range
                        .start
                        .checked_sub(page.start)
                        .and_then(|i| page.rows.get(i))
                {
                    live.view.top = range.start;
                    live.send(Command::Position(key.clone(), range.start));
                    if let Some((_, mark)) = d
                        .prefs
                        .live
                        .bookmarks
                        .iter_mut()
                        .find(|(p, _)| p == &key.path)
                    {
                        // Keep a located hit while it is on screen. Once the
                        // user moves past it, restore the first visible row.
                        mark.anchor = page
                            .selected
                            .filter(|id| {
                                page.rows
                                    .binary_search_by_key(id, |row| row.id)
                                    .is_ok_and(|i| range.contains(&(page.start + i)))
                            })
                            .unwrap_or(first.id);
                    }
                }
                let page = &d.live.view.page;
                range
                    .map(|i| {
                        if let Some(r) = i.checked_sub(page.start).and_then(|j| page.rows.get(j)) {
                            d.live_row(r, cx)
                        } else {
                            div().h(px(33.)).w_full().into_any_element()
                        }
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&live.scroll)
        .size_full();
        panel
            .on_scroll(cx.listener(|d, _, _, _| {
                if d.live.view.page.following || d.live.view.page.bookmark.is_none() {
                    d.live.act(Action::Follow(false));
                }
            }))
            .child(list)
            .child(Scrollbar::vertical(&live.scroll))
    }
}

#[cfg(test)]
mod tests {
    use super::{TEXT_PAGE, text_page};
    #[test]
    fn adjacent_pages_preserve_multibyte_text() {
        let text = "数据🌳中文".repeat(TEXT_PAGE);
        let pieces = (0..text.len().div_ceil(TEXT_PAGE))
            .map(|page| text_page(&text, page))
            .collect::<String>();
        assert_eq!(pieces, text);
    }
}
