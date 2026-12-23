use crate::review::{self, Columns, Field, Review, Row};
use crate::{Desk, Preferences, bind, palette};
use gpui_kit::{AnyWindowHandle, AppContext, Entity, Modifiers, TestAppContext, px, size};
use gpui_kit::{
    component::{Root, WindowExt},
    test::TestWindowExt,
};
use std::fs;
use std::{path::PathBuf, sync::Arc};
use xml_merge_core::load;

fn fixture(count: usize) -> Review {
    let dir = tempfile::tempdir().unwrap();
    let mut children = String::new();
    for i in 0..count {
        let status = if i % 2 == 0 { "PASS" } else { "FAIL" };
        children.push_str(&format!(r#"<suite id="s{i}" name="Case-{i:03}"><test name="测试 {i}"><status status="{status}"/></test><status status="{status}"/></suite>"#));
    }
    let first = dir.path().join("first.xml");
    let rerun = dir.path().join("重跑.xml");
    fs::write(
        &first,
        format!(
            r#"<robot><suite name="Root"><suite name="模块">{children}</suite></suite></robot>"#
        ),
    )
    .unwrap();
    fs::write(&rerun,r#"<robot><suite name="Root"><suite name="模块"><suite id="s0" name="Case-000"><test name="不同轮次"><status status="FAIL"/></test><status status="FAIL"/></suite></suite></suite></robot>"#).unwrap();
    let batch = Arc::new(load(&[first, rerun], 1).unwrap());
    assert_eq!(batch.candidates.len(), count + 1);
    Review::new(batch, false)
}
pub(crate) fn window(cx: &mut TestAppContext, count: usize) -> (AnyWindowHandle, Entity<Desk>) {
    let model = fixture(count);
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind(cx);
        palette::apply(Some(false), None, cx);
    });
    let mut content = None;
    let handle = cx.open_window(size(px(1210.), px(740.)), |w, cx| {
        let view = cx.new(|cx| Desk::new(w, cx, Preferences::load(true), None));
        content = Some(view.clone());
        Root::new(view, w, cx)
    });
    let desk = content.unwrap();
    cx.update_window(handle.into(), |_, w, cx| {
        desk.update(cx, |d, cx| d.replace(model, w, cx));
        w.render_frame(cx);
    })
    .unwrap();
    (handle.into(), desk)
}
#[test]
fn tree_groups_select_all_but_export_only_matching_descendants() {
    let mut data = fixture(4);
    data.tree = true;
    data.filters.status = Some("FAIL");
    data.rebuild();
    assert_eq!(data.rows[0], Row::Group(0));
    assert_eq!(data.checks(Row::Group(0)), (false, true));
    assert_eq!(data.context(0, &[0, 1]), vec![1, 3, 4]);
    data.toggle(0);
    assert_eq!(data.rows.len(), 1);
    assert_eq!(data.context(0, &[0]), vec![1, 3, 4]);
    data.check_row(Row::Group(0), true);
    assert_eq!(data.selected(), [0, 1, 2, 3, 4]);
    assert_eq!(data.checks(Row::Group(0)), (true, false));
    data.restore();
    assert_eq!(data.selected(), [0, 1, 2, 3]);
}
#[test]
fn view_sort_and_filter_never_reorder_or_drop_hidden_exports() {
    let mut data = fixture(8);
    data.filters.conflicts = true;
    data.sort = Some((Field::File, true));
    data.rebuild();
    assert_eq!(data.filtered, vec![0, 8]);
    assert_eq!(data.context(1, &[0, 1]), vec![0, 8]);
    assert_eq!(data.context(1, &[0]), [data.rows[1].candidate().unwrap()]);
    data.check_filtered(None);
    assert_eq!(data.selected(), [1, 2, 3, 4, 5, 6, 7, 8]);
    data.filters.checked = true;
    data.rebuild();
    assert_eq!(data.filtered, [8]);
    data.check_filtered(Some(false));
    assert!(data.filtered.is_empty());
    assert_eq!(data.count, 7);
}
#[test]
fn reloading_a_path_uses_the_latest_input_order() {
    let tmp = tempfile::tempdir().unwrap();
    let [a, b, c] = ["一.xml", "二.XML", "三.xml"].map(|s| tmp.path().join(s));
    for p in [&a, &b, &c] {
        fs::write(p, "<robot/>").unwrap();
    }
    assert_eq!(
        review::append(&[a.clone(), b.clone()], &[a.clone(), c.clone(), a.clone()]),
        [b, a, c]
    );
}
#[test]
fn file_names_are_portable() {
    assert_eq!(review::safe_name(" ... "), "suite");
    assert_eq!(review::safe_name("CON"), "_CON");
    assert_eq!(review::safe_name(" 文件名/子:* "), "文件名_子__");
    assert_eq!(review::safe_name(&"🧪".repeat(200)).chars().count(), 120);
    assert_eq!(
        review::with_extension(std::path::Path::new(".日志"), "xlsx"),
        PathBuf::from(".日志.xlsx")
    );
}
#[test]
fn column_visibility_and_order_survive_roundtrip() {
    let mut prefs = Preferences::load(true);
    prefs.columns_mut().0[2].visible = false;
    prefs.columns_mut().reorder(2, 4);
    prefs.tree = true;
    assert_eq!(prefs.columns().visible().count(), 7);
    let other: Preferences = serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
    assert_eq!(
        other.columns[0].visible().nth(4).unwrap().field,
        Field::Default
    );
    let mut invalid = Columns::default();
    invalid.0.clear();
    invalid.validate();
    assert_eq!(invalid.visible().count(), 7);
}

#[gpui_kit::test]
fn checked_only_filter_remains_consistent_when_row_disappears(cx: &mut TestAppContext) {
    let (handle, desk) = window(cx, 6);
    cx.update_window(handle, |_, w, cx| {
        w.click("only-checked", cx);
        assert_eq!(desk.read(cx).data(cx).filtered.len(), 6);
        w.click(("check", Row::Candidate(0).key()), cx);
        assert_eq!(desk.read(cx).data(cx).selected(), [1, 2, 3, 4, 5]);
        assert_eq!(desk.read(cx).data(cx).filtered.len(), 5);
        w.click("路径树", cx);
        assert!(desk.read(cx).prefs.tree);
        w.click("平铺", cx);
        w.click("restore", cx);
        assert_eq!(desk.read(cx).data(cx).selected(), [0, 1, 2, 3, 4, 5]);
    })
    .unwrap();
}
#[gpui_kit::test]
fn range_highlights_and_context_scope_follow_the_clicked_row(cx: &mut TestAppContext) {
    let (handle, desk) = window(cx, 20);
    cx.update_window(handle, |_, w, cx| {
        let table = desk.read(cx).table.clone();
        let row = |i: usize| ("suite-row", table.read(cx).delegate().review.rows[i].key());
        let (first, third, eighth) = (row(0), row(2), row(7));
        w.click(first, cx);
        w.click_with_modifiers(third, Modifiers::shift(), cx);
        assert_eq!(table.read(cx).selected_rows(cx), [0, 1, 2]);
        w.right_click(eighth, cx);
    })
    .unwrap();
    // The right-click notification is delivered to the owner after the
    // table releases the current update. Check the ensuing event turn.
    cx.run_until_parked();
    cx.update_window(handle, |_, w, cx| {
        w.render_frame(cx);
        let table = &desk.read(cx).table;
        assert_eq!(table.read(cx).selected_rows(cx), [7]);
        assert_eq!(desk.read(cx).data(cx).count, 20);
    })
    .unwrap();
}
#[gpui_kit::test]
fn drag_highlights_visible_rows_without_changing_checkboxes(cx: &mut TestAppContext) {
    let (handle, desk) = window(cx, 60);
    cx.update_window(handle, |_, w, cx| {
        let table = desk.read(cx).table.clone();
        let rows = &table.read(cx).delegate().review.rows;
        let (a, b) = (rows[0].key(), rows[6].key());
        w.drag_to(("suite-row", a), ("suite-row", b), cx);
        assert_eq!(
            table.read(cx).selected_rows(cx),
            (0..=6).collect::<Vec<_>>()
        );
        assert_eq!(
            desk.read(cx).data(cx).selected(),
            (0..60).collect::<Vec<_>>()
        );
    })
    .unwrap();
}
#[gpui_kit::test]
fn report_dialog_saves_changes_only_on_apply(cx: &mut TestAppContext) {
    let (handle, desk) = window(cx, 3);
    cx.update_window(handle, |_, w, cx| {
        w.click("report-settings", cx);
        assert!(w.has_active_dialog(cx));
        w.click("split-log", cx);
        assert!(!desk.read(cx).prefs.reports.split_log);
        w.click("apply-settings", cx);
        assert!(desk.read(cx).prefs.reports.split_log);
    })
    .unwrap();
}
#[gpui_kit::test]
fn switching_modes_and_replacing_data_clear_stale_highlights(cx: &mut TestAppContext) {
    let (handle, desk) = window(cx, 20);
    cx.update_window(handle, |_, w, cx| {
        let table = desk.read(cx).table.clone();
        table.update(cx, |t, cx| t.set_selected_rows([1, 5], cx));
        assert_eq!(table.read(cx).selected_row_count(cx), 2);
        desk.update(cx, |d, cx| d.replace(fixture(1), w, cx));
        w.render_frame(cx);
        assert_eq!(table.read(cx).selected_row_count(cx), 0);
        w.click("路径树", cx);
        w.click("collapse", cx);
        assert_eq!(desk.read(cx).data(cx).rows.len(), 1);
        w.click("expand", cx);
        assert_eq!(desk.read(cx).data(cx).rows.len(), 5);
        w.click("clear", cx);
        assert!(desk.read(cx).data(cx).rows.is_empty());
        assert_eq!(w.find("merge").disabled(), Some(true));
    })
    .unwrap();
}
#[gpui_kit::test]
fn held_drag_extends_through_virtualized_rows_and_stops_on_release(cx: &mut TestAppContext) {
    use gpui_kit::{MouseButton, point, test::TestEventExt};
    let (handle, desk) = window(cx, 90);
    let (initial_end, target) = cx
        .update_window(handle, |_, w, cx| {
            let table = desk.read(cx).table.clone();
            let view = table.read(cx).delegate().viewport.get();
            let start = w
                .find(("suite-row", Row::Candidate(0).key()))
                .bounds()
                .center();
            let target = point(start.x + px(64.), view.bottom() - px(10.));
            let end = table.read(cx).visible_range().rows().end;
            w.pointer_move(start, None, cx);
            w.pointer_down(start, MouseButton::Left, cx);
            w.pointer_move(target, Some(MouseButton::Left), cx);
            (end, target)
        })
        .unwrap();
    for _ in 0..10 {
        cx.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(70));
        cx.run_until_parked();
        cx.update_window(handle, |_, w, cx| w.render_frame(cx))
            .unwrap();
    }
    let selected = cx
        .update_window(handle, |_, w, cx| {
            let table = desk.read(cx).table.clone();
            assert!(table.read(cx).visible_range().rows().start > 0);
            w.pointer_up(target, MouseButton::Left, cx);
            let selected = table.read(cx).selected_rows(cx);
            assert!(selected.len() > initial_end);
            assert_eq!(selected, (0..selected.len()).collect::<Vec<_>>());
            assert!(table.read(cx).delegate().drag.is_none());
            selected
        })
        .unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    cx.update_window(handle, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(desk.read(cx).table.read(cx).selected_rows(cx), selected);
        assert_eq!(desk.read(cx).data(cx).count, 90);
    })
    .unwrap();
}

#[gpui_kit::test]
fn search_shortcut_filters_by_file_and_survives_tree_switch(cx: &mut TestAppContext) {
    let (handle, desk) = window(cx, 10);
    cx.update_window(handle, |_, w, cx| {
        w.press(
            if cfg!(target_os = "macos") {
                "cmd-f"
            } else {
                "ctrl-f"
            },
            cx,
        );
        w.input("重跑", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(desk.read(cx).data(cx).filtered, vec![10]);
        w.click("路径树", cx);
        assert_eq!(desk.read(cx).data(cx).context(0, &[0]), vec![10]);
        assert_eq!(desk.read(cx).data(cx).count, 10);
    })
    .unwrap();
}

#[gpui_kit::test]
fn filtered_group_checkbox_controls_all_source_members(cx: &mut TestAppContext) {
    let (handle, desk) = window(cx, 3);
    cx.update_window(handle, |_, w, cx| {
        w.click("路径树", cx);
        w.click("only-conflicts", cx);
        let data = desk.read(cx).data(cx);
        assert_eq!(data.context(0, &[0]), vec![0, 3]);
        w.click(("check", Row::Group(0).key()), cx);
        assert_eq!(desk.read(cx).data(cx).selected(), [0, 1, 2, 3]);
        w.click(("check", Row::Group(0).key()), cx);
        assert!(desk.read(cx).data(cx).selected().is_empty());
        w.click("check-filtered", cx);
        assert_eq!(desk.read(cx).data(cx).selected(), [0, 3]);
    })
    .unwrap();
}
#[gpui_kit::test]
fn about_and_detail_can_be_dismissed_without_changing_selection(cx: &mut TestAppContext) {
    let (handle, desk) = window(cx, 6);
    cx.update_window(handle, |_, w, cx| {
        w.click("about", cx);
        assert!(w.has_active_dialog(cx));
        w.click("dismiss", cx);
        assert!(!w.has_active_dialog(cx));
        desk.update(cx, |d, cx| d.detail(1, w, cx));
        w.render_frame(cx);
        assert!(w.has_active_dialog(cx));
        w.close_dialog(cx);
        assert_eq!(desk.read(cx).data(cx).selected(), [0, 1, 2, 3, 4, 5]);
    })
    .unwrap();
}

#[gpui_kit::test]
fn locked_window_defers_close_and_prevents_edits(cx: &mut TestAppContext) {
    let (handle, desk) = window(cx, 5);
    cx.update_window(handle, |_, w, cx| {
        desk.update(cx, |d, cx| {
            d.busy = Some("正在合并");
            d.table.update(cx, |table, cx| {
                table.delegate_mut().locked = true;
                cx.notify();
            });
        });
        w.render_frame(cx);
        for control in [
            "merge",
            "clear",
            "add-xml",
            "report-settings",
            "check-filtered",
        ] {
            assert_eq!(w.find(control).disabled(), Some(true), "{control}");
        }
        desk.update(cx, |d, cx| {
            d.clear(w, cx);
            d.update(cx, |r| r.check_filtered(Some(false)));
            d.close(w, cx);
        });
        assert!(desk.read(cx).closing);
        assert_eq!(desk.read(cx).data(cx).selected(), [0, 1, 2, 3, 4]);
    })
    .unwrap();
}
#[test]
fn report_display_level_follows_threshold_and_remembers_explicit_choices() {
    let mut prefs = Preferences::load(true);
    for threshold in ["TRACE", "DEBUG", "INFO", "WARN", "NONE"] {
        prefs.reports.level = threshold.into();
        for display in ["", "TRACE", "DEBUG", "INFO", "WARN"] {
            prefs.visible_follows_level = display.is_empty();
            prefs.reports.visible = display.into();
            let active = prefs.report_options();
            active.validate().unwrap();
            assert_eq!(
                active.visible,
                if display.is_empty() || threshold == "NONE" {
                    threshold
                } else {
                    display
                }
            );
            assert_eq!(prefs.reports.visible, display);
        }
    }
}
#[gpui_kit::test]
fn external_xml_drop_uses_the_existing_window_and_loads_the_file(cx: &mut TestAppContext) {
    use gpui_kit::{ExternalPaths, FileDropEvent, InputEvent, point};
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("拖入 测试.xml");
    fs::write(&input, r#"<robot><suite name="Dropped"><test name="OK"><status status="PASS"/></test><status status="PASS"/></suite></robot>"#).unwrap();
    let (handle, desk) = window(cx, 1);
    cx.update_window(handle, |_, w, cx| {
        w.click("clear", cx);
        w.render_frame(cx);
        let position = point(px(400.), px(235.));
        for event in [
            FileDropEvent::Entered {
                position,
                paths: ExternalPaths([input.clone()].into_iter().collect()),
            },
            FileDropEvent::Pending { position },
            FileDropEvent::Submit { position },
            FileDropEvent::Ended,
        ] {
            w.dispatch_event(event.to_platform_input(), cx);
            w.render_frame(cx);
        }
    })
    .unwrap();
    // File loading uses a real OS worker even when GPUI is under test.
    let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        if cx.update(|cx| desk.read(cx).busy.is_none()) {
            break;
        }
        assert!(
            std::time::Instant::now() < end,
            "dropped XML did not finish loading"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    cx.update_window(handle, |_, w, cx| {
        w.render_frame(cx);
        let review = desk.read(cx).data(cx);
        assert_eq!(review.batch.input_paths, [input]);
        assert_eq!(review.batch.candidates[0].suite_name, "Dropped");
        assert_eq!(review.selected(), [0]);
    })
    .unwrap();
}
