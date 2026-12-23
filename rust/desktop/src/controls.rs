use crate::drag::Drag;
use crate::{
    About, CloseWindow, Desk, ExportExcel, FindSuite, MergeChecked, OpenXml, Quit, ShowSettings,
    desk::Pick,
    palette,
    review::{Field, Row},
};
use gpui_kit::{
    component::{
        ActiveTheme, Disableable, Icon, IconName, Sizable, Size, WindowExt,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        h_flex,
        input::Input,
        menu::{DropdownMenu, PopupMenuItem},
        table::DataTable,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};

const MERGE_ICON:&[u8]=br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><path d="M5 6v1c0 4 7 3 7 8v5m7-14v1c0 4-7 3-7 8m-4 2 4 4 4-4"/><circle cx="5" cy="4" r="2.2"/><circle cx="19" cy="4" r="2.2"/></svg>"#;
const BOOK:&[u8]=br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 9h18M3 14.5h18M9 9v11M15 9v11"/></svg>"#;

fn glyph(icon: &'static [u8]) -> Icon {
    Icon::default().data(icon)
}
fn divider(cx: &App) -> Div {
    div().mx_1().h(px(18.)).w(px(1.)).bg(cx.theme().border)
}
fn spacer() -> Div {
    div().flex_1().min_w_0()
}

impl Desk {
    fn open_button(&self, primary: bool, cx: &Context<Self>) -> Button {
        Button::new(if primary { "choose-xml" } else { "add-xml" })
            .label(if primary {
                "打开 XML 文件"
            } else {
                "添加 XML"
            })
            .icon(if primary {
                IconName::FolderOpen
            } else {
                IconName::Plus
            })
            .when(primary, |v| v.primary().px_5().h(px(38.)))
            .disabled(self.busy.is_some())
            .on_click(cx.listener(|desk, _, w, cx| desk.pick(Pick::Files, w, cx)))
    }
    fn header(&self, cx: &Context<Self>) -> Div {
        let data = self.data(cx);
        let live = self.prefs.live.visible;
        let busy = self.busy.is_some();
        let dark = cx.theme().is_dark();
        h_flex()
            .flex_shrink_0()
            .h(px(66.))
            .px_5()
            .gap_2()
            .bg(cx.theme().background)
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("about")
                    .primary()
                    .accessibility_label("关于 Robot XML Merge")
                    .tooltip("关于 Robot XML Merge")
                    .on_click(cx.listener(|desk, _, w, cx| desk.about(w, cx)))
                    .with_size(px(34.))
                    .mr_1()
                    .rounded(px(9.))
                    .icon(glyph(MERGE_ICON).size(px(22.))),
            )
            .child(
                div()
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Robot XML Merge"),
            )
            .child(divider(cx))
            .child(
                Button::new("live-switch")
                    .small()
                    .ghost()
                    .icon(if live {
                        IconName::ChevronLeft
                    } else {
                        IconName::SquareTerminal
                    })
                    .label(if live { "返回合并" } else { "实时监听" })
                    .disabled(busy)
                    .on_click(cx.listener(move |desk, _, w, cx| desk.set_live(!live, w, cx))),
            )
            .when(!live && !data.batch.input_paths.is_empty(), |v| {
                v.child(divider(cx)).child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("{} 个文件", data.batch.parsed_file_count)),
                )
            })
            .when(!live && !data.batch.issues.is_empty(), |v| {
                v.child(
                    Button::new("issues")
                        .small()
                        .ghost()
                        .icon(IconName::TriangleAlert)
                        .label(format!("{} 条提示", data.batch.issues.len()))
                        .on_click(cx.listener(|desk, _, w, cx| desk.issues(w, cx))),
                )
            })
            .child(spacer())
            .when(!live && !data.batch.input_paths.is_empty(), |v| {
                v.child(
                    Button::new("clear")
                        .ghost()
                        .disabled(busy)
                        .label("清空列表")
                        .on_click(cx.listener(|desk, _, w, cx| desk.clear(w, cx))),
                )
                .child(self.open_button(false, cx))
                .child(divider(cx))
            })
            .when(live, |v| v.child(self.live_controls(cx)))
            .when(!live, |v| {
                v.child(
                    Button::new("report-settings")
                        .ghost()
                        .icon(IconName::Settings)
                        .label("报告设置")
                        .disabled(busy)
                        .on_click(cx.listener(|desk, _, w, cx| desk.settings(w, cx))),
                )
            })
            .child(
                Button::new("theme")
                    .ghost()
                    .icon(if dark { IconName::Sun } else { IconName::Moon })
                    .tooltip(if dark { "浅色模式" } else { "深色模式" })
                    .on_click(cx.listener(move |desk, _, w, cx| {
                        desk.prefs.dark = Some(!dark);
                        palette::apply(Some(!dark), Some(w), cx);
                        desk.save();
                        cx.notify();
                    })),
            )
    }
    fn empty(&self, cx: &Context<Self>) -> Div {
        let accent = palette::accent(cx);
        let loading = self.busy.is_some();
        let chip = |icon: IconName, title: &'static str| {
            h_flex()
                .gap_1p5()
                .text_color(cx.theme().muted_foreground)
                .child(Icon::new(icon).small())
                .child(title)
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .pb_8()
            .child(
                v_flex()
                    .w(px(580.))
                    .items_center()
                    .child(
                        h_flex()
                            .size(px(76.))
                            .justify_center()
                            .rounded(px(22.))
                            .bg(palette::tinted(cx))
                            .child(
                                Icon::new(IconName::FileText)
                                    .size(px(39.))
                                    .text_color(accent),
                            ),
                    )
                    .child(
                        div()
                            .mt_5()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(23.))
                            .child(if loading {
                                "正在读取测试结果"
                            } else {
                                "合并 Robot Framework 测试结果"
                            }),
                    )
                    .child(
                        div()
                            .mt_2()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("将一个或多个 output.xml 拖入窗口，按套件选择要保留的结果。"),
                    )
                    .child(div().mt_6().child(self.open_button(true, cx)))
                    .child(
                        h_flex()
                            .mt_8()
                            .gap_5()
                            .text_size(px(12.))
                            .child(chip(IconName::File, "合并 XML"))
                            .child(chip(IconName::FileText, "日志与报告"))
                            .child(chip(IconName::TriangleAlert, "冲突明细"))
                            .child(chip(IconName::LayoutDashboard, "Excel")),
                    ),
            )
    }
    fn display_menu(&self, cx: &Context<Self>) -> AnyElement {
        let owner = cx.weak_entity();
        Button::new("columns")
            .ghost()
            .icon(IconName::Settings2)
            .tooltip("显示列和行距")
            .disabled(self.busy.is_some())
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, cx| {
                let Some(view) = owner.upgrade() else {
                    return menu;
                };
                let desk = view.read(cx);
                let handle = owner.clone();
                menu = menu
                    .item(
                        PopupMenuItem::new("紧凑模式")
                            .checked(desk.prefs.compact)
                            .on_click(move |_, _, cx| {
                                let _ = handle.update(cx, |desk, cx| {
                                    desk.prefs.compact = !desk.prefs.compact;
                                    desk.save();
                                    cx.notify();
                                });
                            }),
                    )
                    .separator()
                    .label("显示列");
                for spec in &desk.prefs.columns().0 {
                    let handle = owner.clone();
                    let field = spec.field;
                    if matches!(field, Field::Check | Field::Path) {
                        continue;
                    }
                    menu = menu.item(
                        PopupMenuItem::new(field.label())
                            .checked(spec.visible)
                            .on_click(move |_, _, cx| {
                                let _ = handle.update(cx, |desk, cx| {
                                    if let Some(col) = desk
                                        .prefs
                                        .columns_mut()
                                        .0
                                        .iter_mut()
                                        .find(|s| s.field == field)
                                    {
                                        col.visible = !col.visible;
                                    }
                                    desk.refresh_columns(cx);
                                });
                            }),
                    );
                }
                let handle = owner.clone();
                menu.separator()
                    .item(PopupMenuItem::new("重置列布局").on_click(move |_, _, cx| {
                        let _ = handle.update(cx, |desk, cx| {
                            *desk.prefs.columns_mut() = Default::default();
                            desk.refresh_columns(cx);
                        });
                    }))
            })
            .into_any_element()
    }
    fn refresh_columns(&self, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            table.delegate_mut().columns = self.prefs.columns().clone();
            table.refresh(cx);
            cx.notify();
        });
        self.save();
        cx.notify();
    }
    fn toolbar(&self, cx: &Context<Self>) -> Div {
        let busy = self.busy.is_some();
        let r = self.data(cx);
        let f = &r.filters;
        let mut modes = h_flex()
            .gap_0p5()
            .rounded_md()
            .p_0p5()
            .bg(palette::surface(cx))
            .border_1()
            .border_color(cx.theme().border);
        for (tree, label) in [(false, "平铺"), (true, "路径树")] {
            modes = modes.child(
                Button::new(label)
                    .label(label)
                    .icon(if tree {
                        IconName::Network
                    } else {
                        IconName::FileText
                    })
                    .small()
                    .when(tree != r.tree, |b| b.ghost())
                    .disabled(busy)
                    .aria_selected(r.tree == tree)
                    .on_click(cx.listener(move |desk, _, _, cx| desk.set_tree(tree, cx))),
            );
        }
        let status = f.status;
        let counts = r.status_counts;
        let count = r.batch.candidates.len();
        let owner = cx.weak_entity();
        let status_select = Button::new("status")
            .label(status.unwrap_or("全部状态"))
            .dropdown_caret(true)
            .disabled(busy)
            .dropdown_menu(move |mut menu, _, _| {
                for (name, n) in [
                    (None, count),
                    (Some("PASS"), counts[0]),
                    (Some("FAIL"), counts[1]),
                    (Some("SKIP"), counts[2]),
                ] {
                    let view = owner.clone();
                    menu = menu.item(
                        PopupMenuItem::new(format!("{}   {n}", name.unwrap_or("全部状态")))
                            .checked(name == status)
                            .on_click(move |_, _, cx| {
                                let _ = view.update(cx, |desk, cx| {
                                    desk.update(cx, |r| {
                                        r.filters.status = name;
                                        r.expand(true);
                                    })
                                });
                            }),
                    );
                }
                menu
            });
        h_flex()
            .px_5()
            .gap_3()
            .h(px(58.))
            .flex_shrink_0()
            .child(
                div().flex_1().min_w(px(162.)).max_w(px(360.)).child(
                    Input::new(&self.search)
                        .prefix(IconName::Search)
                        .cleanable(true)
                        .disabled(busy),
                ),
            )
            .child(status_select)
            .child(
                Checkbox::new("only-conflicts")
                    .label("只看冲突")
                    .checked(f.conflicts)
                    .disabled(busy)
                    .on_change(cx.listener(|desk, v, _, cx| {
                        desk.update(cx, |r| {
                            r.filters.conflicts = *v;
                            r.expand(true);
                        })
                    })),
            )
            .child(
                Checkbox::new("only-checked")
                    .label("只看已勾选")
                    .checked(f.checked)
                    .disabled(busy)
                    .on_change(cx.listener(|desk, v, _, cx| {
                        desk.update(cx, |r| {
                            r.filters.checked = *v;
                            r.expand(true);
                        })
                    })),
            )
            .child(spacer())
            .child(modes)
            .child(self.display_menu(cx))
    }
    fn summary(&self, cx: &Context<Self>) -> Div {
        let data = self.data(cx);
        let busy = self.busy.is_some();
        let table = self.table.read(cx);
        let current = table
            .selected_row()
            .and_then(|i| data.rows.get(i))
            .copied()
            .and_then(Row::candidate);
        let count = table.selected_row_count(cx);
        let count_msg = if count > 0 {
            format!(" · 高亮 {count} 行")
        } else {
            String::new()
        };
        h_flex()
            .h(px(43.))
            .px_4()
            .gap_1()
            .border_t_1()
            .border_color(cx.theme().border)
            .flex_shrink_0()
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(cx.theme().muted_foreground)
                    .child(format!(
                        "可见 {} / {} 个套件   ·   {} 组冲突{count_msg}",
                        data.filtered.len(),
                        data.batch.candidates.len(),
                        data.batch.conflicts.len()
                    )),
            )
            .child(spacer())
            .when(data.tree, |v| {
                v.child(
                    Button::new("expand")
                        .label("展开")
                        .small()
                        .ghost()
                        .disabled(busy)
                        .on_click(
                            cx.listener(|desk, _, _, cx| desk.update(cx, |r| r.expand(true))),
                        ),
                )
                .child(
                    Button::new("collapse")
                        .label("折叠")
                        .small()
                        .ghost()
                        .disabled(busy)
                        .on_click(
                            cx.listener(|desk, _, _, cx| desk.update(cx, |r| r.expand(false))),
                        ),
                )
                .child(divider(cx))
            })
            .when_some(current, |v, i| {
                v.child(
                    Button::new("detail")
                        .label("详情")
                        .small()
                        .ghost()
                        .disabled(busy)
                        .on_click(cx.listener(move |desk, _, w, cx| desk.detail(i, w, cx))),
                )
            })
            .child(
                Button::new("invert")
                    .label("反选筛选结果")
                    .small()
                    .ghost()
                    .disabled(busy || data.filtered.is_empty())
                    .on_click(
                        cx.listener(|desk, _, _, cx| desk.update(cx, |r| r.check_filtered(None))),
                    ),
            )
            .child(
                Button::new("restore")
                    .label("恢复默认勾选")
                    .icon(IconName::RotateCw)
                    .small()
                    .ghost()
                    .disabled(busy)
                    .on_click(cx.listener(|desk, _, _, cx| desk.update(cx, |r| r.restore()))),
            )
    }
    fn footer(&self, cx: &Context<Self>) -> Div {
        let busy = self.busy.is_some();
        let selected = self.data(cx).count;
        let output = self.prefs.output.display().to_string();
        let enabled = selected > 0 && !busy;
        h_flex()
            .h(px(72.))
            .px_5()
            .gap_3()
            .flex_shrink_0()
            .border_t_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .child(
                Button::new("set-output")
                    .icon(IconName::FolderOpen)
                    .label("输出目录")
                    .disabled(busy)
                    .on_click(cx.listener(|desk, _, w, cx| desk.pick(Pick::Output, w, cx))),
            )
            .child(
                div()
                    .id("output-path")
                    .cursor_pointer()
                    .flex_1()
                    .min_w_0()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_size(px(13.))
                    .text_color(cx.theme().muted_foreground)
                    .hover(|s| s.text_color(palette::accent(cx)))
                    .child(output.clone())
                    .tooltip(move |w, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(output.clone()).build(w, cx)
                    })
                    .on_click(
                        cx.listener(|desk, _, _, cx| cx.open_with_system(&desk.prefs.output)),
                    ),
            )
            .when_some(self.busy, |v, message| {
                v.child(
                    Button::new("busy")
                        .loading(true)
                        .ghost()
                        .small()
                        .label(if self.closing {
                            "任务结束后关闭"
                        } else {
                            message
                        }),
                )
            })
            .when(!busy && !self.data(cx).batch.candidates.is_empty(), |v| {
                v.child(div().text_sm().child(format!("已勾选 {selected} 个套件")))
            })
            .child(
                Button::new("excel")
                    .icon(glyph(BOOK))
                    .label("导出 Excel")
                    .disabled(!enabled)
                    .tooltip("导出全部勾选套件的测试结果，包含被筛选隐藏的套件")
                    .on_click(cx.listener(|desk, _, w, cx| desk.excel(w, cx))),
            )
            .child(
                Button::new("merge")
                    .primary()
                    .icon(glyph(MERGE_ICON))
                    .px_4()
                    .label("合并并生成报告")
                    .disabled(!enabled)
                    .on_click(cx.listener(|desk, _, w, cx| desk.merge(w, cx))),
            )
    }
}

impl Render for Desk {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let empty = self.data(cx).batch.candidates.is_empty();
        let live = self.prefs.live.visible;
        let grid = self.table.read(cx).delegate();
        let viewport = grid.viewport.clone();
        let overlay = grid
            .drag
            .as_ref()
            .and_then(|d| d.overlay(viewport.get(), palette::accent(cx)));

        v_flex()
            .id("workspace")
            .relative()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .track_focus(&self.focus)
            .key_context("Workspace")
            .capture_key_down(cx.listener(|desk, e: &KeyDownEvent, w, cx| {
                if desk.prefs.live.visible && !w.has_active_dialog(cx) {
                    desk.live_key(e, w, cx);
                }
            }))
            .on_action(cx.listener(|desk, _: &OpenXml, w, cx| {
                if !w.has_active_dialog(cx) {
                    desk.pick(
                        if desk.prefs.live.visible {
                            Pick::WatchFiles
                        } else {
                            Pick::Files
                        },
                        w,
                        cx,
                    );
                }
            }))
            .on_action(cx.listener(|desk, _: &MergeChecked, w, cx| {
                if !desk.prefs.live.visible && !w.has_active_dialog(cx) {
                    desk.merge(w, cx);
                }
            }))
            .on_action(cx.listener(move |desk, _: &FindSuite, w, cx| {
                if desk.prefs.live.visible && !w.has_active_dialog(cx) {
                    desk.live.focus(w, cx);
                } else if !empty && !w.has_active_dialog(cx) {
                    desk.search.focus_handle(cx).focus(w, cx);
                }
            }))
            .on_action(cx.listener(|desk, _: &ExportExcel, w, cx| {
                if !desk.prefs.live.visible && !w.has_active_dialog(cx) {
                    desk.excel(w, cx);
                }
            }))
            .on_action(cx.listener(|desk, _: &ShowSettings, w, cx| desk.settings(w, cx)))
            .on_action(cx.listener(|desk, _: &About, w, cx| desk.about(w, cx)))
            .on_action(cx.listener(|desk, _: &CloseWindow, w, cx| desk.close(w, cx)))
            .on_action(cx.listener(|desk, _: &Quit, w, cx| desk.close(w, cx)))
            .drag_over::<ExternalPaths>(|style, _, _, cx| {
                style.border_2().border_color(palette::accent(cx))
            })
            .on_drop(cx.listener(|desk, paths: &ExternalPaths, w, cx| {
                if !w.has_active_dialog(cx) {
                    if desk.prefs.live.visible {
                        desk.drop_live(paths.paths().to_vec(), w, cx);
                    } else {
                        desk.load(paths.paths().to_vec(), w, cx);
                    }
                }
            }))
            .capture_any_mouse_up(cx.listener(|desk, event: &MouseUpEvent, _, cx| {
                if event.button == MouseButton::Left
                    && desk.table.read(cx).delegate().drag.is_some()
                {
                    desk.table.update(cx, Drag::end);
                }
            }))
            .on_mouse_move(cx.listener(|desk, e: &MouseMoveEvent, w, cx| {
                let grid = desk.table.read(cx).delegate();
                if grid.drag.is_some() && !grid.viewport.get().contains(&e.position) {
                    desk.table
                        .update(cx, |t, cx| Drag::moved(t, None, e, w, cx));
                }
            }))
            .child(self.header(cx))
            .when(live, |v| v.child(self.live_workspace(cx)))
            .when(!live && empty, |v| v.child(self.empty(cx)))
            .when(!live && !empty, |v| {
                v.child(self.toolbar(cx)).child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .mx_5()
                        .mb_4()
                        .border_1()
                        .border_color(cx.theme().border)
                        .rounded_lg()
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .on_children_prepainted(move |children, _, _| {
                                    if let Some(bounds) = children.first() {
                                        let header = px(36.);
                                        let mut body = *bounds;
                                        body.origin.y += header;
                                        body.size.height -= header;
                                        viewport.set(body);
                                    }
                                })
                                .child(
                                    DataTable::new(&self.table)
                                        .bordered(false)
                                        .accessibility_label("测试套件")
                                        .accessibility_id("suite-table")
                                        .header_row_height(px(36.))
                                        .with_size(if self.prefs.compact {
                                            Size::Small
                                        } else {
                                            Size::Medium
                                        }),
                                ),
                        )
                        .child(self.summary(cx)),
                )
            })
            .when(!live, |v| v.child(self.footer(cx)).children(overlay))
    }
}
