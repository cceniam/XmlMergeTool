use crate::drag::Drag;
use crate::{
    Desk, palette,
    review::{Columns, Field, Review, Row, time_label},
};
use gpui_kit::{
    component::{
        ActiveTheme, Disableable, Icon, IconName, SelectionKey, Sizable,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        h_flex,
        menu::{PopupMenu, PopupMenuItem},
        table::{Column, ColumnSort, TableDelegate, TableState},
        tooltip::Tooltip,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::{cell::Cell, rc::Rc};

pub type Table = TableState<Grid>;

#[derive(Clone, Copy)]
pub enum Action {
    Check(bool),
    All,
    Invert,
    Detail,
    Source,
    Single,
    Export,
    Output,
}
pub struct Grid {
    pub review: Review,
    pub columns: Columns,
    pub locked: bool,
    owner: WeakEntity<Desk>,
    pub drag: Option<Drag>,
    pub viewport: Rc<Cell<Bounds<Pixels>>>,
}
impl Grid {
    pub fn new(review: Review, columns: Columns, owner: WeakEntity<Desk>) -> Self {
        Self {
            review,
            columns,
            owner,
            drag: None,
            viewport: Default::default(),
            locked: false,
        }
    }
    fn field(&self, col: usize) -> Field {
        self.columns.visible().nth(col).unwrap().field
    }
    fn label(&self, row: Row, field: Field) -> String {
        let data = &self.review;
        if field == Field::Check {
            return match data.checks(row) {
                (true, _) => "已勾选",
                (_, true) => "部分勾选",
                _ => "未勾选",
            }
            .into();
        }
        let i = match row {
            Row::Candidate(i) => i,
            Row::Group(id) => {
                let g = &data.groups[id];
                return if field == Field::Path {
                    format!("{} ({})", g.name, g.members.len())
                } else {
                    String::new()
                };
            }
        };
        let c = &data.batch.candidates[i];
        match field {
            Field::Path => {
                if data.tree {
                    c.suite_name.clone()
                } else {
                    c.suite_path.clone()
                }
            }
            Field::Status => c.status.clone(),
            Field::File => c.file_name.clone(),
            Field::Default => if data.recommended[i] { "推荐" } else { "—" }.into(),
            Field::Conflict => data.conflicts[i].to_string(),
            Field::Time => time_label(c.suite_starttime.as_deref()),
            Field::Check => unreachable!(),
        }
    }
    pub fn update(table: &mut Table, cx: &mut Context<Table>, f: impl FnOnce(&mut Review)) {
        let grid = table.delegate_mut();
        if grid.locked {
            return;
        }
        grid.drag = None;
        f(&mut grid.review);
        table.refresh(cx);
        cx.notify();
    }
    fn checkbox(&self, row: Row, cx: &mut Context<Table>) -> AnyElement {
        let (checked, mixed) = self.review.checks(row);
        h_flex()
            .size_full()
            .justify_center()
            .child(
                Checkbox::new(("check", row.key()))
                    .disabled(self.locked)
                    .checked(checked)
                    .indeterminate(mixed)
                    .accessibility_label(self.label(row, Field::Path))
                    .on_change(cx.listener(move |table, on, _, cx| {
                        cx.stop_propagation();
                        Self::update(table, cx, |review| review.check_row(row, *on));
                    })),
            )
            .into_any_element()
    }

    fn group(&self, id: usize, cx: &mut Context<Table>) -> AnyElement {
        let group = &self.review.groups[id];
        let icon = if group.collapsed {
            IconName::ChevronRight
        } else {
            IconName::ChevronDown
        };
        let name = group.name.clone();
        let hint = if group.collapsed { "展开" } else { "折叠" };
        h_flex()
            .w_full()
            .gap_1()
            .pl(px(15. * group.depth as f32))
            .child(
                Button::new(("branch", id))
                    .disabled(self.locked)
                    .icon(icon)
                    .ghost()
                    .xsmall()
                    .accessibility_label(format!("{hint} {name}"))
                    .on_click(cx.listener(move |table, _, _, cx| {
                        cx.stop_propagation();
                        Self::update(table, cx, |review| review.toggle(id));
                    })),
            )
            .child(
                Icon::new(IconName::Folder)
                    .small()
                    .text_color(palette::accent(cx)),
            )
            .child(
                div()
                    .min_w_0()
                    .text_ellipsis()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(group.members.len().to_string()),
            )
            .into_any_element()
    }

    fn cell(&self, i: usize, field: Field, cx: &App) -> AnyElement {
        let review = &self.review;
        let candidate = &review.batch.candidates[i];
        let label = self.label(Row::Candidate(i), field);
        let muted = cx.theme().muted_foreground;
        match field {
            Field::Path | Field::File => {
                let tooltip = if field == Field::Path {
                    candidate.suite_path.clone()
                } else {
                    candidate.file_path.display().to_string()
                };
                let indent = if field == Field::Path {
                    review.depth(Row::Candidate(i)) as f32 * 15.
                } else {
                    0.
                };
                h_flex()
                    .w_full()
                    .gap_2()
                    .pl(px(indent))
                    .when(field == Field::Path && review.tree, |v| {
                        v.child(Icon::new(IconName::FileText).small().text_color(muted))
                    })
                    .when(field == Field::File, |v| v.text_color(muted))
                    .child(
                        div()
                            .id(("cell", i * 8 + field as usize))
                            .min_w_0()
                            .w_full()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(label)
                            .tooltip(move |w, cx| Tooltip::new(tooltip.clone()).build(w, cx)),
                    )
                    .into_any_element()
            }
            Field::Status => {
                let color = palette::status(&label, cx);
                h_flex()
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .gap_1p5()
                            .px_2()
                            .py(px(3.))
                            .rounded(px(5.))
                            .bg(color.opacity(0.10))
                            .text_color(color)
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(div().size(px(6.)).rounded_full().bg(color))
                            .child(label),
                    )
                    .into_any_element()
            }
            Field::Default if review.recommended[i] => h_flex()
                .gap_1()
                .text_color(palette::accent(cx))
                .child(Icon::new(IconName::Check).small())
                .child(label)
                .into_any_element(),
            Field::Conflict if review.conflicts[i] > 1 => h_flex()
                .gap_1()
                .text_color(palette::status("SKIP", cx))
                .child(Icon::new(IconName::TriangleAlert).small())
                .child(label)
                .into_any_element(),
            _ => div()
                .text_color(muted)
                .text_ellipsis()
                .whitespace_nowrap()
                .child(label)
                .into_any_element(),
        }
    }
}

impl TableDelegate for Grid {
    fn columns_count(&self, _: &App) -> usize {
        self.columns.visible().count()
    }
    fn rows_count(&self, _: &App) -> usize {
        self.review.rows.len()
    }
    fn column(&self, index: usize, _: &App) -> Column {
        let spec = self.columns.visible().nth(index).unwrap();
        let field = spec.field;
        let mut col = Column::new(format!("{field:?}"), field.label())
            .width(px(spec.width))
            .min_width(px(72.));
        if field == Field::Check {
            return col
                .fixed_left()
                .movable(false)
                .resizable(false)
                .min_width(px(48.))
                .selectable(false)
                .p_0();
        }
        if field == Field::Path {
            col = col.min_width(px(160.)).max_width(px(1400.));
        }
        if !self.review.tree {
            let (sorted, reverse) = self.review.sort.unwrap_or((Field::Path, false));
            col = if sorted != field {
                col.sortable()
            } else if reverse {
                col.descending()
            } else {
                col.ascending()
            };
        }
        col
    }
    fn perform_sort(
        &mut self,
        col: usize,
        sort: ColumnSort,
        _: &mut Window,
        cx: &mut Context<Table>,
    ) {
        if self.review.tree || self.locked {
            return;
        }
        self.review.sort = match sort {
            ColumnSort::Default => None,
            _ => Some((self.field(col), sort == ColumnSort::Descending)),
        };
        self.review.rebuild();
        cx.notify();
    }
    fn move_column(&mut self, from: usize, to: usize, _: &mut Window, cx: &mut Context<Table>) {
        self.columns.reorder(from, to);
        cx.notify();
    }
    fn row_key(&self, row: usize, _: &App) -> Option<SelectionKey> {
        self.review.rows.get(row).map(|r| r.key().into())
    }
    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        self.review
            .rows
            .get(row)
            .map(|r| self.label(*r, self.field(col)).into())
    }
    fn cell_text(&self, row: usize, col: usize, _: &App) -> String {
        self.review
            .rows
            .get(row)
            .map(|r| self.label(*r, self.field(col)))
            .unwrap_or_default()
    }
    fn render_th(
        &mut self,
        col: usize,
        _: &mut Window,
        cx: &mut Context<Table>,
    ) -> impl IntoElement {
        let field = self.field(col);
        if field == Field::Check {
            let count = self
                .review
                .filtered
                .iter()
                .filter(|&&i| self.review.checked[i])
                .count();
            let total = self.review.filtered.len();
            return h_flex()
                .size_full()
                .justify_center()
                .child(
                    Checkbox::new("check-filtered")
                        .disabled(self.locked || total == 0)
                        .checked(total > 0 && total == count)
                        .indeterminate(count != 0 && count != total)
                        .accessibility_label("勾选筛选结果")
                        .tooltip("勾选或取消勾选当前筛选结果")
                        .on_change(cx.listener(|table, on, _, cx| {
                            cx.stop_propagation();
                            Self::update(table, cx, |r| r.check_filtered(Some(*on)));
                        })),
                )
                .into_any_element();
        }
        div()
            .text_size(px(12.))
            .text_ellipsis()
            .text_color(cx.theme().table_head_foreground)
            .font_weight(FontWeight::MEDIUM)
            .child(field.label())
            .into_any_element()
    }
    fn render_tr(
        &mut self,
        index: usize,
        _: &mut Window,
        cx: &mut Context<Table>,
    ) -> Stateful<Div> {
        let row = self.review.rows[index];
        div()
            .id(("suite-row", row.key()))
            .text_size(px(13.))
            .when(matches!(row, Row::Group(_)), |v| v.bg(palette::surface(cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |table, e: &MouseDownEvent, _, cx| {
                    Drag::begin(table, index, e, cx)
                }),
            )
            .on_mouse_move(cx.listener(move |table, e: &MouseMoveEvent, w, cx| {
                if table.delegate().drag.is_some() {
                    Drag::moved(table, Some(index), e, w, cx);
                }
            }))
    }
    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        cx: &mut Context<Table>,
    ) -> impl IntoElement {
        let field = self.field(col);
        match self.review.rows[row] {
            row if field == Field::Check => self.checkbox(row, cx),
            Row::Group(g) if field == Field::Path => self.group(g, cx),
            Row::Group(_) => div().into_any_element(),
            Row::Candidate(i) => self.cell(i, field, cx),
        }
    }
    fn render_empty(&mut self, _: &mut Window, cx: &mut Context<Table>) -> impl IntoElement {
        h_flex()
            .size_full()
            .justify_center()
            .text_color(cx.theme().muted_foreground)
            .child("没有符合当前筛选条件的套件")
    }
    fn context_menu(
        &mut self,
        row: usize,
        menu: PopupMenu,
        _: &mut Window,
        _: &mut Context<Table>,
    ) -> PopupMenu {
        let Some(clicked) = self.review.rows.get(row).copied() else {
            return menu;
        };
        let item = |label: &'static str, action: Action, needs_candidate: bool| {
            let owner = self.owner.clone();
            let batch = self.review.batch.clone();
            PopupMenuItem::new(label)
                .disabled(self.locked || (needs_candidate && clicked.candidate().is_none()))
                .on_click(move |_, window, cx| {
                    let _ = owner.update(cx, |desk, cx| {
                        desk.context_action(&batch, clicked, action, window, cx)
                    });
                })
        };
        menu.item(item("勾选高亮项", Action::Check(true), false))
            .item(item("取消勾选高亮项", Action::Check(false), false))
            .separator()
            .item(item("全选当前筛选", Action::All, false))
            .item(item("反选当前筛选", Action::Invert, false))
            .separator()
            .item(item("查看套件详情", Action::Detail, true))
            .item(item("打开来源文件夹", Action::Source, true))
            .item(item("导出该套件 XML…", Action::Single, true))
            .item(item("合并高亮项为 XML…", Action::Export, false))
            .separator()
            .item(item("打开输出文件夹", Action::Output, false))
    }
}
