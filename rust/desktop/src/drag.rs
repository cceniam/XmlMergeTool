//! Drag selection spans virtual rows. Keep the anchor in data coordinates
//! when scrolling recycles the visible row elements.
use crate::grid::Table;
use gpui_kit::*;
use std::time::Duration;

pub struct Drag {
    anchor: usize,
    last: usize,
    base: Vec<usize>,
    origin: Point<Pixels>,
    position: Point<Pixels>,
    timer: Option<Task<()>>,
}
impl Drag {
    pub fn begin(table: &mut Table, index: usize, e: &MouseDownEvent, cx: &mut Context<Table>) {
        if table.delegate().locked {
            return;
        }
        let base = if e.modifiers.secondary(cx) {
            table.selected_rows(cx)
        } else {
            Vec::new()
        };
        table.delegate_mut().drag = Some(Self {
            anchor: index,
            last: index,
            base,
            origin: e.position,
            position: e.position,
            timer: None,
        });
    }
    fn extend(table: &mut Table, index: usize, cx: &mut Context<Table>) {
        let Some(drag) = table.delegate_mut().drag.as_mut() else {
            return;
        };
        if drag.last == index {
            return;
        }
        drag.last = index;
        let range = drag.anchor.min(index)..=drag.anchor.max(index);
        let rows = drag.base.iter().copied().chain(range).collect::<Vec<_>>();
        table.set_selected_rows(rows, cx);
        cx.notify();
    }
    pub fn moved(
        table: &mut Table,
        index: Option<usize>,
        event: &MouseMoveEvent,
        w: &mut Window,
        cx: &mut Context<Table>,
    ) {
        if !event.dragging() {
            Self::end(table, cx);
            return;
        }
        let Some(drag) = table.delegate_mut().drag.as_mut() else {
            return;
        };
        drag.position = event.position;
        if drag.timer.is_none() {
            if (drag.origin.x - event.position.x).abs() + (drag.origin.y - event.position.y).abs()
                < px(5.)
            {
                return;
            }
            drag.timer = Some(cx.spawn_in(w, async move |view, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(55))
                        .await;
                    if view
                        .update_in(cx, |table, _, cx| Self::step(table, cx))
                        .is_err()
                    {
                        return;
                    }
                }
            }));
        }
        if let Some(index) = index {
            Self::extend(table, index, cx);
        }
        cx.notify();
    }
    fn step(table: &mut Table, cx: &mut Context<Table>) {
        let grid = table.delegate();
        let Some(drag) = &grid.drag else {
            return;
        };
        let viewport = grid.viewport.get();
        let visible = table.visible_range().rows().clone();
        if visible.is_empty() || grid.review.rows.is_empty() {
            return;
        }
        let last = grid.review.rows.len() - 1;
        let edge = px(18.);
        let (target, top) = if drag.position.y <= viewport.top() + edge {
            let start = visible.start.saturating_sub(1);
            (start, start)
        } else if drag.position.y >= viewport.bottom() - edge {
            (visible.end.min(last), visible.start + 1)
        } else {
            return;
        };
        if target == drag.last && (target == 0 || target == last) {
            return;
        }
        let at_end = target == last && drag.position.y >= viewport.bottom() - edge;
        Self::extend(table, target, cx);
        if at_end {
            table
                .vertical_scroll_handle
                .scroll_to_item_strict(last, ScrollStrategy::Bottom);
        } else {
            table
                .vertical_scroll_handle
                .scroll_to_item_strict(top.min(last), ScrollStrategy::Top);
        }
        cx.notify();
    }
    pub fn end(table: &mut Table, cx: &mut Context<Table>) {
        if table.delegate_mut().drag.take().is_some() {
            cx.notify();
        }
    }
    pub fn overlay(&self, bounds: Bounds<Pixels>, color: Hsla) -> Option<Div> {
        self.timer.as_ref()?;
        let a = self.origin;
        let b = self.position;
        let left = a.x.min(b.x).max(bounds.left());
        let top = a.y.min(b.y).max(bounds.top());
        let right = a.x.max(b.x).min(bounds.right());
        let bottom = a.y.max(b.y).min(bounds.bottom());
        if right <= left || bottom <= top {
            return None;
        }
        Some(
            div()
                .absolute()
                .top(top)
                .left(left)
                .w(right - left)
                .h(bottom - top)
                .border_1()
                .border_color(color.opacity(0.68))
                .bg(color.opacity(0.07)),
        )
    }
}
