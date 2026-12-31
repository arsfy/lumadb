use crate::{Action, Action::*, Target, Workspace};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, point, px};

pub(super) fn perform(view: &Entity<Workspace>, cx: &mut VisualTestContext, action: Action) {
    cx.update(|w, cx| view.update(cx, |s, cx| s.action(action, w, cx)));
    cx.run_until_parked();
}

#[cfg(debug_assertions)]
fn bounds(cx: &mut VisualTestContext, name: &'static str) -> gpui::Bounds<gpui::Pixels> {
    cx.debug_bounds(name)
        .unwrap_or_else(|| panic!("Missing {name}"))
}

// Draw the pending state before GPUI's test executor runs the database worker.
#[cfg(debug_assertions)]
fn draw_pending(view: &Entity<Workspace>, cx: &mut VisualTestContext, action: Action) {
    cx.update(|w, cx| view.update(cx, |s, cx| s.action(action, w, cx)));
    cx.update(|w, cx| w.draw(cx).clear(cx));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn loading_database_and_first_query(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|w, cx| {
        let mut settings = crate::fixtures::settings();
        settings.profiles[0].online = false;
        Workspace::from_store((Default::default(), settings), w, cx)
    });
    cx.run_until_parked();
    draw_pending(&view, cx, Connect(0));
    bounds(cx, "profile-connecting-0");
    cx.run_until_parked();
    assert!(cx.debug_bounds("profile-connecting-0").is_none());

    perform(&view, cx, Open("Test".into(), "SELECT 1".into()));
    bounds(cx, "result-empty");
    draw_pending(&view, cx, Use(Target::new(0, "analytics")));
    bounds(cx, "result-loading");
    assert!(cx.debug_bounds("result-empty").is_none());
    assert!(cx.debug_bounds("go-to-row").is_none());
    perform(&view, cx, Stop);
    bounds(cx, "result-empty");
    assert!(cx.debug_bounds("result-loading").is_none());
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().target.db, "shop_db"));

    draw_pending(&view, cx, Run);
    bounds(cx, "result-loading");
    assert!(cx.debug_bounds("result-empty").is_none());
    cx.run_until_parked();
    bounds(cx, "row-0");
    assert!(cx.debug_bounds("result-loading").is_none());

    perform(
        &view,
        cx,
        Open("Bad SQL".into(), "SELECT * FROM missing".into()),
    );
    draw_pending(&view, cx, Run);
    bounds(cx, "result-loading");
    cx.run_until_parked();
    assert!(cx.debug_bounds("result-loading").is_none());
    assert!(cx.debug_bounds("result-empty").is_none());
    cx.update(|_, cx| assert!(!view.read(cx).tab().error.is_empty()));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn sidebar_refresh_marks_the_clicked_row_and_keeps_stop_aligned(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let stop = bounds(cx, "stop-query");
    assert_eq!(stop.left() - bounds(cx, "run-menu").right(), px(9.));
    assert_eq!(bounds(cx, "stop-divider").left() - stop.right(), px(9.));
    for node in ["folder-Tables", "node-Tables-orders"] {
        right_click(cx, node);
        let refresh = cx.update(|_, cx| {
            let menu = view.read(cx).menu.as_ref().unwrap();
            menu.entries
                .iter()
                .find(|(label, _)| label == "Refresh")
                .unwrap()
                .1
                .clone()
        });
        draw_pending(&view, cx, refresh);
        let spinner = bounds(cx, "sidebar-refresh");
        assert!(bounds(cx, node).contains(&spinner.center()));
        assert_eq!(bounds(cx, "stop-query"), stop);
        if node == "node-Tables-orders" {
            draw_pending(&view, cx, Stop);
        }
        cx.run_until_parked();
        assert!(cx.debug_bounds("sidebar-refresh").is_none());
        assert_eq!(bounds(cx, "stop-query"), stop);
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn refresh_shortcut_follows_focus_and_context_menus(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let catalog = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| view.read(cx).session().unwrap().schema.clone())
    };
    let results = cx.update(|_, cx| view.read(cx).tab().data.clone());
    for node in [
        "node-Tables-orders",
        "folder-Tables",
        "database-0-shop_db",
        "profile-0",
    ] {
        click_control(cx, node);
        let before = catalog(cx);
        cx.simulate_keystrokes("cmd-r");
        cx.run_until_parked();
        assert!(!std::sync::Arc::ptr_eq(&before, &catalog(cx)), "{node}");
        cx.update(|_, cx| {
            let tab = view.read(cx).tab();
            assert!(std::sync::Arc::ptr_eq(&results, &tab.data), "{node}");
            assert!(!tab.stale);
        });
    }
    right_click(cx, "tab-1");
    cx.simulate_keystrokes("cmd-r");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.menu.is_none());
        assert_eq!(s.active, 1);
    });
    click_control(cx, "cell-0-0");
    perform(&view, cx, SortBy(Some((0, true))));
    let before = catalog(cx);
    let data = cx.update(|_, cx| view.read(cx).tab().data.clone());
    cx.simulate_keystrokes("ctrl-r");
    cx.run_until_parked();
    assert!(std::sync::Arc::ptr_eq(&before, &catalog(cx)));
    cx.update(|_, cx| {
        let tab = view.read(cx).tab();
        assert!(!std::sync::Arc::ptr_eq(&data, &tab.data));
        assert_eq!(tab.data.page.sort, data.page.sort);
    });
    click_control(cx, "view-Structure");
    click_control(cx, "schema-tab-1");
    cx.simulate_keystrokes("cmd-r");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let t = view.read(cx).tab();
        assert!(t.structure && t.designer.is_some() && t.stale);
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn sidebar_refresh_preserves_open_tables_and_resumes_pending_navigation(cx: &mut TestAppContext) {
    use std::sync::Arc;
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    click_control(cx, "cell-0-0");
    let (catalog, data) = cx.update(|_, cx| {
        let s = view.read(cx);
        (s.session().unwrap().schema.clone(), s.tab().data.clone())
    });
    right_click(cx, "folder-Tables");
    click_control(cx, "menu-Refresh");
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(!Arc::ptr_eq(&catalog, &s.session().unwrap().schema));
        assert!(Arc::ptr_eq(&data, &s.tab().data));
        assert_eq!(s.tab().selected, Some((0, 0)));
        assert!(!s.tabs[0].stale && !s.tab().stale);
    });

    // A new tab opened while the catalog worker owns the connection still needs its first page.
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            let node = crate::explorer::Node::Folder(s.tab().target.clone(), "Tables");
            s.action(s.node_refresh(&node), w, cx);
            s.action(Switch(2), w, cx);
            assert!(s.tab().data.rows.is_empty());
        });
    });
    cx.run_until_parked();
    cx.update(|_, cx| assert!(!view.read(cx).tab().data.rows.is_empty()));
    perform(&view, cx, Switch(1));
    cx.update(|_, cx| assert!(Arc::ptr_eq(&data, &view.read(cx).tab().data)));
    click_control(cx, "cell-0-0");
    cx.simulate_keystrokes("cmd-r");
    cx.run_until_parked();
    cx.update(|_, cx| assert!(!Arc::ptr_eq(&data, &view.read(cx).tab().data)));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn refresh_shortcut_only_replays_the_result_source(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Open("Test".into(), "SELECT 123".into()));
    cx.simulate_keystrokes("cmd-r");
    cx.run_until_parked();
    cx.update(|_, cx| assert!(view.read(cx).tab().data.cols.is_empty()));
    perform(&view, cx, Run);
    cx.simulate_keystrokes("cmd-a");
    cx.simulate_input("SELECT 456");
    let before = cx.update(|_, cx| view.read(cx).tab().data.clone());
    cx.simulate_keystrokes("cmd-r");
    cx.run_until_parked();
    cx.update(|_, cx| assert!(std::sync::Arc::ptr_eq(&before, &view.read(cx).tab().data)));
    click_control(cx, "cell-0-0");
    cx.simulate_keystrokes("cmd-r");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let t = view.read(cx).tab();
        assert!(!std::sync::Arc::ptr_eq(&before, &t.data));
        assert_eq!(t.data.visible(0, 0), "123");
        assert_eq!(t.editor.read(cx).value, "SELECT 456");
    });
    perform(&view, cx, Preferences);
    let before = cx.update(|_, cx| view.read(cx).tab().data.clone());
    cx.simulate_keystrokes("cmd-r");
    cx.run_until_parked();
    cx.update(|_, cx| assert!(std::sync::Arc::ptr_eq(&before, &view.read(cx).tab().data)));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn loading_table_is_scoped_to_the_active_view(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, NewQuery);
    draw_pending(&view, cx, Switch(1));
    bounds(cx, "result-loading");
    assert!(cx.debug_bounds("result-empty").is_none());
    draw_pending(&view, cx, Switch(3));
    bounds(cx, "result-empty");
    assert!(cx.debug_bounds("busy-indicator").is_none());
    draw_pending(&view, cx, Switch(2));
    bounds(cx, "result-loading");
    cx.run_until_parked();
    bounds(cx, "row-0");
    assert!(cx.debug_bounds("result-loading").is_none());
    draw_pending(&view, cx, Refresh);
    bounds(cx, "row-0");
    bounds(cx, "busy-indicator");
    assert!(cx.debug_bounds("result-loading").is_none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("busy-indicator").is_none());
}

#[cfg(debug_assertions)]
#[gpui::test]
fn grid_refresh_identifies_the_request_and_keeps_rows_visible(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    for (action, expected) in [
        (FilterValue(3, "paid".into()), "Applying filters…"),
        (Sort(2), "Sorting rows…"),
        (Page(1), "Loading page…"),
        (ClearFilter, "Clearing filters…"),
        (Refresh, "Refreshing data…"),
    ] {
        draw_pending(&view, cx, action);
        let layer = bounds(cx, "grid-refresh");
        assert_eq!(layer.top(), bounds(cx, "row-0").top());
        assert_eq!(layer.bottom(), bounds(cx, "grid-scrollbar").bottom());
        let blue = cx.update(|_, cx| {
            let s = view.read(cx);
            let crate::Operation::Refresh { label, .. } = s.active_busy().unwrap().operation else {
                panic!("expected a grid refresh");
            };
            assert_eq!(label, expected);
            s.theme.blue
        });
        let sweep = bounds(cx, "refresh-sweep");
        assert_eq!(sweep.top(), layer.top());
        assert_eq!(sweep.size.height, px(2.));
        assert!(painted_at(
            cx,
            point(layer.center().x, layer.top() + px(1.)),
            blue.opacity(0.22)
        ));
        assert!(cx.debug_bounds("grid-refresh-status").is_none());
        cx.run_until_parked();
        assert!(cx.debug_bounds("grid-refresh").is_none());
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn grid_refresh_delays_the_badge_and_leaves_the_grid_scrollable(cx: &mut TestAppContext) {
    use std::time::Duration;
    let clock = cx.executor();
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Limit(100));
    // Hold the request open while advancing GPUI's clock independently of SQL.
    let start = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                s.start_operation(crate::Operation::Refresh {
                    tab_id: s.tab().id,
                    label: "Sorting rows…",
                    show_overlay: false,
                });
                s.delay_refresh_overlay(cx);
                cx.notify();
            })
        });
        cx.run_until_parked();
    };
    start(cx);
    clock.advance_clock(Duration::from_millis(100));
    start(cx);
    clock.advance_clock(Duration::from_millis(60));
    cx.run_until_parked();
    assert!(cx.debug_bounds("grid-refresh-status").is_none());
    clock.advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
    let badge = bounds(cx, "grid-refresh-status");
    bounds(cx, "refresh-sweep");
    let observe =
        cx.update(|_, cx| cx.observe(&view, |_, _| panic!("refresh sweep invalidated workspace")));
    for _ in 0..8 {
        clock.advance_clock(Duration::from_millis(160));
        cx.run_until_parked();
        cx.update(|w, cx| assert_eq!(w.simulate_next_frame(cx), 0));
    }
    drop(observe);
    let center = bounds(cx, "grid-refresh").center();
    assert!((badge.center().x - center.x).abs() <= px(0.5));
    assert!((badge.center().y - center.y).abs() <= px(0.5));
    let rail = bounds(cx, "grid-scrollbar");
    cx.simulate_click(
        point(rail.center().x, rail.bottom() - px(1.)),
        Modifiers::default(),
    );
    cx.run_until_parked();
    assert_eq!(bounds(cx, "row-99").bottom(), rail.bottom());
    assert_eq!(badge, bounds(cx, "grid-refresh-status"));
    perform(&view, cx, Switch(1));
    assert!(cx.debug_bounds("grid-refresh").is_none());
    cx.update(|_, cx| cx.set_reduce_motion(true));
    perform(&view, cx, Switch(0));
    bounds(cx, "grid-refresh-status");
    assert!(cx.debug_bounds("refresh-sweep").is_none());
    let layer = bounds(cx, "grid-refresh");
    let blue = cx.update(|_, cx| view.read(cx).theme.blue);
    assert!(painted_at(
        cx,
        point(layer.center().x, layer.top() + px(1.)),
        blue
    ));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn welcome_first_connection_and_shortcuts(cx: &mut TestAppContext) {
    let clock = cx.executor();
    let (view, cx) = cx.add_window_view(|w, cx| Workspace::from_store(Default::default(), w, cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("welcome-connection").is_none());
    click_control(cx, "welcome-primary");
    cx.update(|_, cx| {
        assert!(matches!(
            view.read(cx).dialog.as_ref().unwrap().kind,
            crate::Form::Providers
        ))
    });
    perform(&view, cx, Cancel);
    // The welcome shortcuts are underneath the fading dialog.
    clock.advance_clock(std::time::Duration::from_millis(150));
    cx.run_until_parked();
    click_control(cx, "welcome-Preferences");
    cx.update(|_, cx| {
        assert!(matches!(
            view.read(cx).dialog.as_ref().unwrap().kind,
            crate::Form::Prefs(_)
        ))
    });
    perform(&view, cx, Cancel);
    clock.advance_clock(std::time::Duration::from_millis(150));
    cx.run_until_parked();
    click_control(cx, "welcome-New Query");
    bounds(cx, "sql-editor");
}

#[cfg(debug_assertions)]
#[gpui::test]
fn welcome_connect_then_open_query(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|w, cx| {
        let mut settings = crate::fixtures::settings();
        settings.profiles[0].online = false;
        Workspace::from_store((Default::default(), settings), w, cx)
    });
    cx.simulate_resize(gpui::size(px(800.), px(510.)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("welcome-connection").is_none());
    assert!(cx.debug_bounds("welcome-primary").is_none());
    assert!(cx.debug_bounds("welcome-New Table").is_none());
    assert!(bounds(cx, "welcome-New Query").bottom() < bounds(cx, "welcome-New Connection").top());
    perform(&view, cx, Connect(0));
    cx.update(|_, cx| assert!(view.read(cx).session().is_some()));
    perform(&view, cx, ToggleTheme);
    assert!(cx.debug_bounds("welcome-connection").is_none());
    assert!(bounds(cx, "welcome-New Query").bottom() < bounds(cx, "welcome-New Table").top());
    click_control(cx, "welcome-New Query");
    bounds(cx, "sql-editor");
    cx.update(|_, cx| assert!(view.read(cx).session().is_some()));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn table_switch_keeps_its_frame_and_hit_targets(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    let layout = |cx: &mut VisualTestContext| {
        ["view-switch", "view-Data", "view-Structure"].map(|key| bounds(cx, key))
    };
    let original = layout(cx);
    assert_eq!(original[0].size, gpui::size(px(160.), px(26.)));
    assert_eq!(original[1].right(), original[2].left());
    let theme = cx.update(|_, cx| view.read(cx).theme);
    for (step, i) in [2, 1, 2, 1].into_iter().enumerate() {
        let position = original[i].center();
        cx.simulate_mouse_move(position, None, Modifiers::default());
        cx.run_until_parked();
        assert!(
            painted_at(cx, position, theme.selected),
            "switch step {step}"
        );
        cx.simulate_click(position, Modifiers::default());
        cx.run_until_parked();
        cx.update(|_, cx| assert_eq!(view.read(cx).tab().structure, i == 2));
        assert_eq!(layout(cx), original);
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn grid_density_keeps_rows_aligned_across_views(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    cx.simulate_resize(gpui::size(px(1280.), px(800.)));
    cx.run_until_parked();
    for (height, count, last_row) in [(28., 22, "row-21"), (24., 25, "row-24")] {
        let header = bounds(cx, "header-0");
        let first = bounds(cx, "row-0");
        assert_eq!(header.bottom() + px(1.), first.top());
        assert_eq!(first.size.height, px(height));
        assert_eq!(first.bottom(), bounds(cx, "row-1").top());
        let viewport =
            cx.update(|_, cx| view.read(cx).tab().scroll.0.borrow().base_handle.bounds());
        let rows = (viewport.size.height / first.size.height).floor() as usize;
        assert_eq!(rows, count);
        let last = bounds(cx, last_row);
        assert!(last.bottom() <= viewport.bottom());
        perform(&view, cx, Inline(0, 1));
        assert_eq!(bounds(cx, "row-0"), first);
        perform(&view, cx, Cancel);
        perform(&view, cx, Design(true));
        assert_eq!(bounds(cx, "design-row-0").size.height, px(height + 2.));
        perform(&view, cx, Design(false));
        perform(&view, cx, Dense);
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn query_results_scroll_to_the_last_full_row_in_both_modes(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    cx.simulate_resize(gpui::size(px(1280.), px(800.)));
    perform(&view, cx, Limit(100));
    for height in [28., 24.] {
        assert_eq!(bounds(cx, "row-0").size.height, px(height));
        let rail = bounds(cx, "grid-scrollbar");
        let x = rail.center().x;
        cx.simulate_click(point(x, rail.bottom() - px(1.)), Modifiers::default());
        cx.run_until_parked();
        assert_eq!(bounds(cx, "row-99").bottom(), rail.bottom());
        cx.simulate_click(point(x, rail.top() + px(1.)), Modifiers::default());
        cx.run_until_parked();
        assert_eq!(bounds(cx, "row-0").top(), rail.top());
        perform(&view, cx, Dense);
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn double_click_edits_one_cell_without_moving_the_grid(cx: &mut TestAppContext) {
    use gpui::{MouseButton::Left, MouseDownEvent};
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    let header = bounds(cx, "header-1");
    let grip = point(header.right() - px(3.), header.center().y);
    let end = grip + point(px(29.), px(0.));
    let modifiers = Modifiers::default();
    let neighbor = bounds(cx, "header-2");
    cx.simulate_mouse_down(grip, Left, modifiers);
    cx.simulate_mouse_move(end, Some(Left), modifiers);
    cx.simulate_mouse_up(end, Left, modifiers);
    cx.run_until_parked();
    assert_eq!(
        bounds(cx, "header-1").size.width,
        header.size.width + px(29.)
    );
    assert_eq!(bounds(cx, "header-2").size.width, neighbor.size.width);
    let layout = |cx: &mut VisualTestContext| {
        [
            "header-1", "cell-5-1", "cell-6-1", "cell-7-1", "cell-6-2", "cell-6-3", "row-6",
        ]
        .map(|key| bounds(cx, key))
    };
    let original = layout(cx);
    for cell in &original[1..4] {
        assert_eq!(cell.origin.x, original[0].origin.x);
        assert_eq!(cell.size.width, original[0].size.width);
    }
    let position = original[2].center();
    cx.simulate_click(position, modifiers);
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.tab().selected, Some((6, 1)));
        assert!(s.edit.is_none());
    });
    cx.simulate_event(MouseDownEvent {
        position,
        button: Left,
        click_count: 2,
        modifiers,
        first_mouse: false,
    });
    cx.simulate_mouse_up(position, Left, modifiers);
    cx.run_until_parked();
    assert_eq!(layout(cx), original);
    cx.update(|w, cx| {
        let s = view.read(cx);
        let edit = s.edit.as_ref().unwrap();
        assert_eq!((edit.row, edit.active), (Some(6), 1));
        assert!(edit.fields[1].input.read(cx).focus.is_focused(w));
        let tint = gpui::rgb(if s.theme.dark { 0x233d60 } else { 0xe4f0ff });
        assert!(w.painted_quads().iter().any(|q| {
            q.bounds
                .contains(&original[5].center().scale(w.scale_factor()))
                && q.background.as_solid() == Some(tint.into())
        }));
    });
    cx.simulate_keystrokes("1 7 tab");
    cx.run_until_parked();
    assert_eq!(layout(cx), original);
    cx.update(|_, cx| {
        let s = view.read(cx);
        let edit = s.edit.as_ref().unwrap();
        assert_eq!(edit.active, 2);
        assert_eq!(edit.changes(cx), 1);
        assert_eq!(edit.fields[1].value(cx), Some("17"));
    });
    cx.simulate_keystrokes("shift-tab escape");
    cx.run_until_parked();
    assert_eq!(layout(cx), original);
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.edit.is_none());
        assert_eq!(s.tab().data.visible(6, 1), "30");
        assert_eq!(s.tab().selected, Some((6, 1)));
    });
}

#[gpui::test]
fn invalid_edit_stays_visible_and_blocks_row_change(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    perform(&view, cx, Inline(6, 2));
    cx.simulate_keystrokes("a b c enter");
    cx.run_until_parked();
    #[cfg(debug_assertions)]
    assert!(bounds(cx, "cell-error").size.height > px(0.));
    perform(&view, cx, PickCell(7, 1));
    cx.update(|w, cx| {
        let s = view.read(cx);
        let edit = s.edit.as_ref().unwrap();
        assert_eq!(edit.error.as_ref().unwrap().column, 2);
        assert!(edit.fields[2].input.read(cx).focus.is_focused(w));
        assert_eq!(s.tab().selected, Some((6, 2)));
    });
    cx.simulate_keystrokes("1 2");
    cx.run_until_parked();
    cx.update(|_, cx| assert!(view.read(cx).edit.as_ref().unwrap().error.is_none()));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.edit.is_none());
        assert_eq!(s.tab().data.visible(6, 2), "12.00");
        assert_eq!(s.tab().selected, Some((6, 2)));
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn grid_tools_stay_separate_when_active(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    let tools = |cx: &mut VisualTestContext| {
        ["filter-trigger", "sort-trigger", "columns-trigger"].map(|id| bounds(cx, id))
    };
    for width in [1280., 800.] {
        cx.simulate_resize(gpui::size(px(width), px(760.)));
        cx.run_until_parked();
        let before = tools(cx);
        perform(&view, cx, Hide(4));
        perform(&view, cx, Sort(1));
        perform(&view, cx, ToggleFilter);
        let active = tools(cx);
        assert_eq!(before, active);
        let theme = cx.update(|_, cx| view.read(cx).theme);
        for pair in active.windows(2) {
            let space = pair[1].left() - pair[0].right();
            assert!(space >= px(3.), "gap {space:?} at width {width}");
            let between = point(pair[0].right() + space / 2., pair[0].center().y);
            assert!(!painted_at(cx, between, theme.selected));
        }
        for button in active {
            assert!(painted_at(cx, button.center(), theme.selected));
        }
        let sort = active[1].center();
        cx.simulate_mouse_move(sort, None, Modifiers::default());
        cx.run_until_parked();
        assert!(
            painted_at(cx, sort, theme.selected.blend(theme.blue.opacity(0.14))),
            "active Sort did not repaint at width {width}"
        );
        perform(&view, cx, ClearFilter);
        perform(&view, cx, SortBy(None));
        perform(&view, cx, ResetColumns);
    }
    perform(&view, cx, Switch(0));
    perform(&view, cx, ToggleFilter);
    let search = bounds(cx, "search-trigger");
    let filter = bounds(cx, "filter-trigger");
    assert!(filter.left() - search.right() >= px(3.));
    let selected = cx.update(|_, cx| view.read(cx).theme.selected);
    assert!(painted_at(cx, search.center(), selected));
    assert!(painted_at(cx, filter.center(), selected));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn dropdowns_follow_controls_instead_of_click_position(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.simulate_resize(gpui::size(px(1380.), px(820.)));
    cx.run_until_parked();
    let check = |cx: &mut VisualTestContext, selector, above: bool| {
        let trigger = bounds(cx, selector);
        let mut previous = None;
        for pos in [
            point(trigger.left() + px(3.), trigger.top() + px(4.)),
            point(trigger.right() - px(3.), trigger.bottom() - px(4.)),
        ] {
            cx.simulate_click(pos, Modifiers::default());
            cx.run_until_parked();
            let panel = bounds(cx, "menu-panel");
            if let Some(first) = previous {
                assert_eq!(panel, first, "{selector}");
            }
            previous = Some(panel);
            let gap = if above {
                trigger.top() - panel.bottom()
            } else {
                panel.top() - trigger.bottom()
            };
            assert!(
                (gap - px(4.)).abs() <= px(1.),
                "{selector} {trigger:?} {panel:?}"
            );
            assert!(
                (panel.left() - trigger.left()).abs() <= px(1.)
                    || (panel.right() - trigger.right()).abs() <= px(1.),
                "{selector} {trigger:?} {panel:?}"
            );
            cx.simulate_keystrokes("escape");
            cx.run_until_parked();
            assert!(cx.debug_bounds("menu-panel").is_none());
        }
    };
    for selector in [
        "transaction-trigger",
        "run-menu",
        "query-profile",
        "query-database",
    ] {
        check(cx, selector, false);
    }
    check(cx, "page-size", true);
    click_control(cx, "transaction-trigger");
    click_control(cx, "menu-label-Start Transaction");
    cx.update(|_, cx| assert!(view.read(cx).session().unwrap().transaction));
    check(cx, "transaction-trigger", false);
    click_control(cx, "transaction-trigger");
    click_control(cx, "menu-label-Roll Back");
    cx.update(|_, cx| assert!(!view.read(cx).session().unwrap().transaction));
    perform(&view, cx, Switch(1));
    perform(&view, cx, Inline(0, 4));
    perform(&view, cx, CellValue(Some("save before dropdown".into())));
    check(cx, "transaction-trigger", false);
    cx.update(|_, cx| {
        assert_eq!(
            view.read(cx).tab().data.visible(0, 4),
            "save before dropdown"
        )
    });
    perform(&view, cx, Design(true));
    check(cx, "transaction-trigger", false);
    cx.simulate_resize(gpui::size(px(900.), px(480.)));
    cx.run_until_parked();
    check(cx, "transaction-trigger", false);
}

#[cfg(debug_assertions)]
#[gpui::test]
fn grid_tools_keep_menu_position_and_skip_hidden_fields(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    let click = |cx: &mut VisualTestContext, key| {
        let pos = bounds(cx, key).center();
        cx.simulate_click(pos, Modifiers::default());
        cx.run_until_parked();
    };
    click(cx, "columns-trigger");
    let trigger = bounds(cx, "columns-trigger");
    let menu = bounds(cx, "visibility-2");
    assert!(menu.top() > trigger.bottom() && menu.left() >= trigger.left());
    click(cx, "visibility-2");
    assert_eq!(bounds(cx, "visibility-2"), menu);
    click(cx, "visibility-0");
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().hidden.len(), 2));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    click(cx, "cell-6-1");
    cx.simulate_keystrokes("right down");
    cx.run_until_parked();
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().selected, Some((7, 3))));
    cx.simulate_keystrokes("enter shift-tab");
    cx.run_until_parked();
    cx.update(|_, cx| assert_eq!(view.read(cx).edit.as_ref().unwrap().active, 1));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    click(cx, "sort-trigger");
    let asc = bounds(cx, "sort-0");
    let desc = bounds(cx, "sort-1");
    assert_eq!(asc.center().y, desc.center().y);
    assert!(asc.right() < desc.left());
    click(cx, "sort-1");
    cx.update(|_, cx| {
        let tab = view.read(cx).tab();
        assert_eq!(tab.data.page.sort, [(0, true)]);
        assert_eq!(tab.data.visible(0, 0), "10086");
        assert!(tab.selected.is_none());
    });
    perform(&view, cx, Log);
    let latest = bounds(cx, "sql-log");
    perform(&view, cx, ExpandLog);
    assert!(bounds(cx, "sql-log").size.height > latest.size.height);
}

#[gpui::test]
fn clearing_an_inflight_filter_does_not_leave_hidden_results(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.action(FilterValue(3, "paid".into()), w, cx);
            assert!(s.active_busy().is_some());
            s.action(ClearFilter, w, cx);
        })
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let t = view.read(cx).tab();
        assert!(t.filter.is_none());
        assert!(t.data.page.filters.is_empty());
        assert_eq!(t.data.total, 2256);
    });
}

#[gpui::test]
fn saved_selection_tracks_the_record_and_distinguishes_sql_null(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    perform(&view, cx, Sort(0));
    perform(&view, cx, Inline(6, 0));
    perform(&view, cx, CellValue(Some("100".into())));
    perform(&view, cx, Submit);
    perform(&view, cx, Refresh);
    cx.update(|_, cx| {
        let t = view.read(cx).tab();
        assert_eq!(t.selected, Some((0, 0)));
        assert_eq!(t.data.visible(0, 0), "100");
    });
    for value in [None, Some("NULL".to_string())] {
        perform(&view, cx, Inline(0, 4));
        perform(&view, cx, CellValue(value.clone()));
        perform(&view, cx, Submit);
        cx.update(|_, cx| {
            let t = view.read(cx).tab();
            assert_eq!(t.data.rows[0][4], value);
            assert_eq!(t.selected, Some((0, 4)));
        });
    }
}

#[cfg(debug_assertions)]
fn painted_at(
    cx: &mut VisualTestContext,
    pos: gpui::Point<gpui::Pixels>,
    color: gpui::Rgba,
) -> bool {
    cx.update(|w, _| {
        let scale = w.scale_factor();
        let p = point(
            gpui::ScaledPixels(f32::from(pos.x) * scale),
            gpui::ScaledPixels(f32::from(pos.y) * scale),
        );
        w.painted_quads().iter().any(|quad| {
            quad.bounds.contains(&p) && quad.background.as_solid() == Some(color.into())
        })
    })
}

#[cfg(debug_assertions)]
#[gpui::test]
fn table_rows_keep_their_background_on_hover(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    for (action, row) in [
        (Switch(1), "row-1"),
        (Design(true), "design-row-1"),
        (History, "history-row-1"),
    ] {
        perform(&view, cx, action);
        let pos = bounds(cx, row).center();
        let alt = cx.update(|_, cx| view.read(cx).theme.alt);
        assert!(painted_at(cx, pos, alt), "{row}");
        cx.simulate_mouse_move(pos, None, Modifiers::default());
        cx.run_until_parked();
        assert!(painted_at(cx, pos, alt), "{row}");
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn tab_strips_keep_hover_and_selection_aligned(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    cx.simulate_resize(gpui::size(px(1360.), px(900.)));
    cx.run_until_parked();
    let check = |cx: &mut VisualTestContext, left, right| {
        let theme = cx.update(|_, cx| view.read(cx).theme);
        let tabs = [bounds(cx, left), bounds(cx, right)];
        assert_eq!(tabs[0].right(), tabs[1].left(), "{left} / {right}");
        for i in [1, 0, 1] {
            let x = tabs[0].right() + px(if i == 1 { 2. } else { -2. });
            let pos = point(x, tabs[i].center().y);
            cx.simulate_mouse_move(pos, None, Modifiers::default());
            cx.run_until_parked();
            assert!(painted_at(cx, pos, theme.hover), "{left} / {right}");
            cx.simulate_click(pos, Modifiers::default());
            cx.run_until_parked();
            assert_eq!(
                [bounds(cx, left), bounds(cx, right)],
                tabs,
                "{left} / {right}"
            );
            for (j, tab) in tabs.iter().enumerate() {
                let marker = point(tab.center().x, tab.bottom() - px(1.));
                assert_eq!(
                    painted_at(cx, marker, theme.blue),
                    i == j,
                    "{left} / {right}"
                );
            }
        }
    };
    check(cx, "tab-0", "tab-1");
    perform(&view, cx, Design(true));
    check(cx, "schema-tab-0", "schema-tab-1");
    click_control(cx, "schema-tab-5");
    let full = bounds(cx, "preview-Full SQL");
    let changes = bounds(cx, "preview-Changes");
    assert_eq!(full.right(), changes.left());
    click_control(cx, "preview-Changes");
    assert_eq!(bounds(cx, "preview-Changes"), changes);
    perform(
        &view,
        cx,
        Open("batch".into(), "SELECT 1; SELECT 2;".into()),
    );
    perform(&view, cx, RunAll);
    check(cx, "result-tab-0", "result-tab-1");
    perform(&view, cx, NewConnection);
    perform(&view, cx, Provider(1));
    check(cx, "connection-tab-0", "connection-tab-1");
    let general = bounds(cx, "connection-tab-0");
    cx.simulate_mouse_move(general.center(), None, Modifiers::default());
    cx.run_until_parked();
    click_control(cx, "connection-tab-0");
    perform(&view, cx, Panel(crate::dialogs::Cmd::Advanced));
    assert_eq!(bounds(cx, "connection-tab-0"), general);
    check(cx, "connection-tab-0", "connection-tab-1");
    perform(&view, cx, Panel(crate::dialogs::Cmd::Advanced));
    cx.simulate_resize(gpui::size(px(900.), px(580.)));
    cx.run_until_parked();
    let form = bounds(cx, "connection-form");
    let before = bounds(cx, "connection-tab-0");
    cx.simulate_event(gpui::ScrollEvent {
        position: form.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-500.))),
        ..Default::default()
    });
    cx.run_until_parked();
    let scrolled = bounds(cx, "connection-tab-0");
    assert!(scrolled.top() < before.top() && form.contains(&scrolled.center()));
    click_control(cx, "connection-tab-0");
    assert_eq!(bounds(cx, "connection-tab-0"), scrolled);
}

#[cfg(debug_assertions)]
#[gpui::test]
fn preferences_sidebar_keeps_rows_aligned_across_themes(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    cx.run_until_parked();
    perform(&view, cx, Preferences);
    let first = bounds(cx, "pref-0");
    let general = bounds(cx, "prefs-group-General");
    let workspace = bounds(cx, "prefs-group-Workspace");
    let close = bounds(cx, "prefs-close");
    assert!((px(0.)..=px(10.)).contains(&(general.top() - close.bottom())));
    assert_eq!(general.bottom(), first.top());
    assert_eq!(first.bottom(), bounds(cx, "pref-3").top());
    assert!(bounds(cx, "pref-3").bottom() < workspace.top());
    assert_eq!(workspace.bottom(), bounds(cx, "pref-1").top());
    assert_eq!(bounds(cx, "pref-1").bottom(), bounds(cx, "pref-2").top());
    for (scheme, dark) in [("scheme-Dark", true), ("scheme-Light", false)] {
        click_control(cx, "pref-0");
        click_control(cx, scheme);
        let theme = cx.update(|_, cx| view.read(cx).theme);
        assert_eq!(theme.dark, dark);
        let active = theme.ink.opacity(0.10);
        let hover = theme.ink.opacity(0.055);
        for (upper, lower) in [("pref-0", "pref-3"), ("pref-1", "pref-2")] {
            click_control(cx, upper);
            let selected = bounds(cx, upper);
            let next = bounds(cx, lower);
            let edge = point(next.center().x, next.top() + px(1.));
            cx.simulate_mouse_move(edge, None, Modifiers::default());
            cx.run_until_parked();
            assert!(painted_at(cx, selected.center(), active));
            assert!(painted_at(cx, next.center(), hover));
            assert!(!painted_at(cx, edge, hover));
            assert!(!painted_at(
                cx,
                point(edge.x, selected.bottom() - px(1.)),
                active
            ));
        }
    }
    for (selector, glyph, page) in [
        ("pref-3", "pref-icon-3", 3),
        ("pref-1", "pref-icon-1", 1),
        ("pref-2", "pref-icon-2", 2),
        ("pref-4", "pref-icon-4", 4),
        ("pref-5", "pref-icon-5", 5),
        ("pref-0", "pref-icon-0", 0),
    ] {
        let icon = bounds(cx, glyph);
        assert_eq!(icon.left(), first.left() + px(8.));
        assert_eq!(icon.center().y, bounds(cx, selector).center().y);
        click_control(cx, selector);
        assert_eq!(first, bounds(cx, "pref-0"));
        cx.update(|_, cx| assert_eq!(view.read(cx).dialog.as_ref().unwrap().page, page));
    }
    click_control(cx, "scheme-System");
    cx.update(|_, cx| assert_eq!(view.read(cx).settings.dark, None));
    click_control(cx, "prefs-close");
    cx.update(|_, cx| assert!(view.read(cx).dialog.is_none()));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn ai_settings_validate_and_save_manual_model(cx: &mut TestAppContext) {
    use crate::{ai::*, dialogs::Cmd::Set};
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Preferences);
    click_control(cx, "pref-4");
    assert!(cx.debug_bounds("ai-key").is_none());
    click_control(cx, "ai-enabled");
    assert!(bounds(cx, "ai-endpoint").bottom() < bounds(cx, "ai-key").top());
    assert!(bounds(cx, "ai-key").bottom() < bounds(cx, "ai-model").top());
    assert!(bounds(cx, "ai-model").right() < bounds(cx, "ai-models").left());
    cx.update(|_, cx| {
        let d = view.read(cx).dialog.as_ref().unwrap();
        assert!(d.fields[KEY].1.read(cx).masked);
        assert_eq!(d.tab_order(), [ENDPOINT, KEY, MODEL]);
    });
    for (i, value) in [
        (ENDPOINT, "https://example.org/v1"),
        (KEY, "test-token"),
        (MODEL, "manual"),
    ] {
        click_control(cx, "prefs-done");
        assert!(bounds(cx, "ai-error").bottom() < bounds(cx, "prefs-done").top());
        perform(&view, cx, Panel(Set(i, value.into())));
        assert!(cx.debug_bounds("ai-error").is_none());
    }
    click_control(cx, "prefs-done");
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.dialog.is_none());
        assert!(s.settings.ai.enabled);
        assert_eq!(s.settings.ai.model, "manual");
    });
    for button in ["prefs-close", "prefs-done"] {
        perform(&view, cx, Preferences);
        click_control(cx, "pref-4");
        click_control(cx, "ai-enabled");
        assert!(cx.debug_bounds("ai-key").is_none());
        click_control(cx, button);
        cx.update(|_, cx| assert_eq!(view.read(cx).settings.ai.enabled, button == "prefs-close"));
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn ai_model_dropdown_fetches_and_invalidates(cx: &mut TestAppContext) {
    use crate::{ai::*, dialogs::Cmd::Set};
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let endpoint = format!("http://{}/v1/", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        for (status, body) in [
            (
                "200 OK",
                r#"{"data":[{"id":"z-model"},{"id":"a-model"},{"id":"z-model"}]}"#,
            ),
            ("401 Unauthorized", "Invalid key test-token"),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let headers = BufReader::new(&socket)
                .lines()
                .map(|l| l.unwrap())
                .take_while(|l| !l.is_empty())
                .collect::<Vec<_>>();
            assert_eq!(headers[0], "GET /v1/models HTTP/1.1");
            assert!(
                headers
                    .iter()
                    .any(|h| h.eq_ignore_ascii_case("authorization: Bearer test-token"))
            );
            write!(
            socket,
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ).unwrap();
        }
    });
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Preferences);
    click_control(cx, "pref-4");
    click_control(cx, "ai-enabled");
    perform(&view, cx, Panel(Set(ENDPOINT, endpoint)));
    perform(&view, cx, Panel(Set(KEY, "test-token".into())));
    cx.simulate_keystrokes("cmd-r");
    cx.run_until_parked();
    let menu = bounds(cx, "menu-panel");
    let trigger = bounds(cx, "ai-models");
    assert!(menu.top() >= trigger.bottom() || menu.bottom() <= trigger.top());
    cx.update(|_, cx| {
        let s = view.read(cx);
        let crate::Form::Prefs(models) = &s.dialog.as_ref().unwrap().kind else {
            panic!()
        };
        assert_eq!(models.names, ["a-model", "z-model"]);
    });
    click_control(cx, "menu-label-a-model");
    click_control(cx, "ai-models");
    assert_eq!(bounds(cx, "menu-panel").size, menu.size);
    click_control(cx, "menu-label-z-model");
    click_control(cx, "ai-reload");
    bounds(cx, "ai-error");
    cx.update(|_, cx| {
        let s = view.read(cx);
        let d = s.dialog.as_ref().unwrap();
        assert!(s.menu.is_none());
        assert!(d.error.contains("Access denied") && !d.error.contains("test-token"));
        assert_eq!(d.val(MODEL, cx), "z-model");
    });
    server.join().unwrap();
    perform(&view, cx, Panel(Set(KEY, "new-token".into())));
    assert!(cx.debug_bounds("ai-reload").is_none());
    click_control(cx, "prefs-done");
    cx.update(|_, cx| assert_eq!(view.read(cx).settings.ai.model, "z-model"));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn query_tabs_share_hover_boundary_and_stay_aligned(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let theme = cx.update(|_, cx| view.read(cx).theme);
    let results = bounds(cx, "query-tab-Results");
    let messages = bounds(cx, "query-tab-Messages");
    assert_eq!(results.right(), messages.left());
    let icons = |cx: &mut VisualTestContext| {
        [
            bounds(cx, "query-tab-icon-Results"),
            bounds(cx, "query-tab-icon-Messages"),
        ]
    };
    let initial = icons(cx);
    assert_eq!(initial[0].top(), initial[1].top());
    for (tab, other, show_messages) in [(messages, results, true), (results, messages, false)] {
        let dx = if show_messages { 1. } else { -1. };
        let pos = point(results.right() + px(dx), tab.center().y);
        cx.simulate_mouse_move(pos, None, Modifiers::default());
        cx.run_until_parked();
        assert!(painted_at(cx, pos, theme.hover));
        assert!(!painted_at(cx, other.center(), theme.hover));
        cx.simulate_click(pos, Modifiers::default());
        cx.run_until_parked();
        cx.update(|_, cx| assert_eq!(view.read(cx).tab().messages, show_messages));
        assert_eq!(icons(cx), initial);
        assert!(painted_at(cx, pos, theme.hover));
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn hover_repaints_between_controls_and_stops_inside_them(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    let theme = cx.update(|_, cx| view.read(cx).theme);
    let notifications = std::rc::Rc::new(std::cell::Cell::new(0));
    let _observe = cx.update(|_, cx| {
        let counter = notifications.clone();
        cx.observe(&view, move |_, _| counter.set(counter.get() + 1))
    });
    let sort = bounds(cx, "sort-trigger").center();
    let columns = bounds(cx, "columns-trigger").center();
    cx.simulate_mouse_move(sort, None, Modifiers::default());
    cx.run_until_parked();
    assert!(painted_at(cx, sort, theme.hover));
    let count = notifications.get();
    assert!(count > 0);
    for dx in 0..20 {
        cx.simulate_mouse_move(
            sort + point(px(dx as f32 * 0.25), px(0.)),
            None,
            Modifiers::default(),
        );
        cx.run_until_parked();
    }
    assert_eq!(notifications.get(), count);
    cx.simulate_mouse_move(columns, None, Modifiers::default());
    cx.run_until_parked();
    assert!(!painted_at(cx, sort, theme.hover));
    assert!(painted_at(cx, columns, theme.hover));
    let tab = bounds(cx, "tab-0").center();
    cx.simulate_mouse_move(tab, None, Modifiers::default());
    cx.run_until_parked();
    assert!(!painted_at(cx, columns, theme.hover));
    assert!(painted_at(cx, tab, theme.hover));
    let close = bounds(cx, "close-tab-0").center();
    cx.simulate_mouse_move(close, None, Modifiers::default());
    cx.run_until_parked();
    assert!(painted_at(cx, close, theme.line));
    perform(&view, cx, Switch(0));
    for (id, color) in [
        ("new-query-button", theme.hover),
        ("run-query", gpui::rgb(0x136ee2)),
        ("query-profile", theme.hover),
        ("query-database", theme.hover),
    ] {
        let pos = bounds(cx, id).center();
        cx.simulate_mouse_move(pos, None, Modifiers::default());
        cx.run_until_parked();
        assert!(painted_at(cx, pos, color), "{id} didn't repaint");
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn run_hover_keeps_the_outer_corners_rounded(cx: &mut TestAppContext) {
    let (_view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let run = bounds(cx, "run-query");
    let menu = bounds(cx, "run-menu");
    assert_eq!(run.right(), menu.left());
    for (button, left, right) in [(run, 5., 0.), (menu, 0., 5.)] {
        cx.simulate_mouse_move(button.center(), None, Modifiers::default());
        cx.run_until_parked();
        cx.update(|w, _| {
            // GPUI paints a rectangular interior separately from the rounded edges.
            let corners = w
                .painted_quads()
                .iter()
                .find(|q| {
                    q.background.as_solid() == Some(gpui::rgb(0x136ee2).into())
                        && q.corner_radii != Default::default()
                })
                .expect("rounded Run hover edge")
                .corner_radii;
            let scale = w.scale_factor();
            assert_eq!(corners.top_left.0, left * scale);
            assert_eq!(corners.bottom_left.0, left * scale);
            assert_eq!(corners.top_right.0, right * scale);
            assert_eq!(corners.bottom_right.0, right * scale);
        });
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn sidebar_hover_without_scrolling(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let theme = cx.update(|_, cx| view.read(cx).theme);
    let orders = bounds(cx, "node-Tables-orders").center();
    let customers = bounds(cx, "node-Tables-customers").center();
    assert!(painted_at(cx, orders, theme.selected));
    cx.simulate_mouse_move(customers, None, Modifiers::default());
    cx.run_until_parked();
    assert!(painted_at(cx, customers, theme.hover));
    let items = bounds(cx, "node-Tables-order_items").center();
    cx.simulate_mouse_move(items, None, Modifiers::default());
    cx.run_until_parked();
    assert!(!painted_at(cx, customers, theme.hover));
    assert!(painted_at(cx, items, theme.hover));
}

#[cfg(debug_assertions)]
fn double_click(cx: &mut VisualTestContext, position: gpui::Point<gpui::Pixels>) {
    cx.simulate_event(gpui::MouseDownEvent {
        position,
        button: gpui::MouseButton::Left,
        click_count: 2,
        modifiers: Modifiers::default(),
        first_mouse: false,
    });
    cx.simulate_mouse_up(position, gpui::MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
}

#[cfg(debug_assertions)]
#[gpui::test]
fn sidebar_click_selects_branches_and_double_click_or_arrow_toggles_them(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.simulate_resize(gpui::size(px(1200.), px(900.)));
    cx.run_until_parked();
    let theme = cx.update(|_, cx| view.read(cx).theme);
    let mut previous = "node-Tables-orders";
    for (id, arrow, child) in [
        ("profile-0", "toggle-Local MySQL", "database-0-shop_db"),
        ("database-0-shop_db", "toggle-shop_db", "folder-Tables"),
        ("folder-Tables", "toggle-Tables", "node-Tables-orders"),
    ] {
        click_control(cx, id);
        let pos = bounds(cx, id).center();
        assert!(painted_at(cx, pos, theme.selected), "{id}");
        let old = bounds(cx, previous).center();
        assert!(!painted_at(cx, old, theme.selected));
        bounds(cx, child);
        double_click(cx, pos);
        assert!(cx.debug_bounds(child).is_none(), "{id}");
        double_click(cx, pos);
        bounds(cx, child);
        click_control(cx, arrow);
        assert!(cx.debug_bounds(child).is_none());
        let arrow_pos = bounds(cx, arrow).center();
        double_click(cx, arrow_pos);
        assert!(cx.debug_bounds(child).is_none());
        click_control(cx, arrow);
        bounds(cx, child);
        previous = id;
    }
    click_control(cx, "database-0-analytics");
    cx.update(|_, cx| {
        assert!(
            !view
                .read(cx)
                .sessions
                .contains_key(&Target::new(0, "analytics"))
        )
    });
    click_control(cx, "profile-2");
    cx.update(|_, cx| assert!(!view.read(cx).settings.profiles[2].online));
    let pos = bounds(cx, "profile-2").center();
    double_click(cx, pos);
    bounds(cx, "database-2-demo");
}

#[cfg(debug_assertions)]
#[gpui::test]
fn sidebar_objects_double_click_to_open(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.simulate_resize(gpui::size(px(1200.), px(1000.)));
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.settings
                .saved
                .entry(s.tab().target.key())
                .or_default()
                .insert("orders".into(), "SELECT 123".into());
            cx.notify();
        })
    });
    cx.run_until_parked();
    let theme = cx.update(|_, cx| view.read(cx).theme);
    for (toggle, object) in [
        ("toggle-Views", "node-Views-paid_orders"),
        ("toggle-Indexes", "node-Indexes-idx_customer"),
        ("toggle-Queries", "node-Queries-orders"),
    ] {
        click_control(cx, toggle);
        let before = cx.update(|_, cx| view.read(cx).tabs.len());
        click_control(cx, object);
        cx.update(|_, cx| assert_eq!(view.read(cx).tabs.len(), before));
        let pos = bounds(cx, object).center();
        assert!(painted_at(cx, pos, theme.selected), "{object}");
        let table = bounds(cx, "node-Tables-orders").center();
        assert!(!painted_at(cx, table, theme.selected));
        double_click(cx, pos);
        cx.update(|_, cx| assert_eq!(view.read(cx).tabs.len(), before + 1));
        assert!(painted_at(cx, pos, theme.selected), "{object}");
    }
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().editor.read(cx).value, "SELECT 123"));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn sidebar_table_click_selects_and_double_click_opens(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let theme = cx.update(|_, cx| view.read(cx).theme);
    let state = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let s = view.read(cx);
            (s.active, s.tabs.len(), s.session().unwrap().history.len())
        })
    };
    let initial = state(cx);
    let customers = bounds(cx, "node-Tables-customers").center();
    cx.simulate_mouse_move(customers, None, Modifiers::default());
    cx.simulate_click(customers, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(state(cx), initial);
    assert!(painted_at(cx, customers, theme.selected));
    double_click(cx, customers);
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().title, "customers"));
    assert_eq!(state(cx).1, initial.1);
    assert!(painted_at(cx, customers, theme.selected));
    let tables = bounds(cx, "toggle-Tables").center();
    cx.simulate_click(tables, Modifiers::default());
    cx.run_until_parked();
    assert!(!painted_at(cx, customers, theme.selected));
    cx.simulate_click(tables, Modifiers::default());
    cx.run_until_parked();
    assert!(painted_at(cx, customers, theme.selected));
    let current = state(cx);
    let items = bounds(cx, "node-Tables-order_items").center();
    cx.simulate_click(items, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(state(cx), current);
    double_click(cx, items);
    assert_eq!(state(cx).1, initial.1 + 1);
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().title, "order_items"));
    right_click(cx, "node-Tables-orders");
    click_control(cx, "menu-Open Table");
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().title, "orders"));
}
#[gpui::test]
fn create_and_alter_table(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, NewTable);
    use crate::design::Cmd;
    cx.simulate_keystrokes("t a s k s");
    perform(&view, cx, SchemaEdit(Cmd::Apply));
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().title, "tasks"));
    perform(&view, cx, Design(true));
    perform(&view, cx, SchemaEdit(Cmd::Add));
    cx.simulate_keystrokes("n o t e");
    perform(&view, cx, SchemaEdit(Cmd::Apply));
    cx.update(|_, cx| assert!(view.read(cx).tab().designer.as_ref().unwrap().dirty(cx)));
    perform(&view, cx, SchemaEdit(Cmd::Apply));
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.cols[2].name, "note"));
    perform(&view, cx, Design(false));
    perform(&view, cx, Edit(None, 0));
    cx.simulate_keystrokes("t e s t enter");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(
            s.dialog.is_none(),
            "{:?}",
            s.dialog.as_ref().map(|d| (
                &d.error,
                d.fields
                    .iter()
                    .map(|(_, f)| &f.read(cx).value)
                    .collect::<Vec<_>>()
            ))
        );
        assert_eq!(s.tab().data.total, 1, "{}", s.tab().error);
        assert_eq!(s.tab().data.visible(0, 1), "test")
    });
    perform(&view, cx, Delete(0));
    perform(&view, cx, Submit);
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.total, 0));
}
#[cfg(debug_assertions)]
#[gpui::test]
fn connection_error_layout(cx: &mut TestAppContext) {
    use crate::dialogs::Cmd;
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.simulate_resize(gpui::size(px(820.), px(490.)));
    cx.run_until_parked();
    perform(&view, cx, NewConnection);
    perform(&view, cx, Provider(1));
    perform(&view, cx, Panel(Cmd::Advanced));
    bounds(cx, "profile-form-info");
    let footer = bounds(cx, "connection-footer");
    perform(&view, cx, Panel(Cmd::Set(4, "0".into())));
    perform(&view, cx, Check);
    cx.update(|_, cx| {
        assert_eq!(
            view.read(cx).dialog.as_ref().unwrap().error,
            "Port must be between 1 and 65535"
        )
    });
    assert!(cx.debug_bounds("profile-form-info").is_none());
    let short = bounds(cx, "connection-error");
    assert!(
        short.size.height >= px(40.) && short.size.height < px(50.),
        "{short:?}"
    );
    assert_eq!(bounds(cx, "connection-footer"), footer);
    let error = "error communicating with database: Connection refused (os error 61) ".repeat(28);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.dialog.as_mut().unwrap().error = error.clone();
            cx.notify();
        });
    });
    cx.run_until_parked();
    for _ in 0..2 {
        let frame = bounds(cx, "dialog-frame");
        let form = bounds(cx, "connection-form");
        let alert = bounds(cx, "connection-error");
        assert!(frame.top() >= px(0.) && frame.bottom() <= px(490.));
        assert!(form.size.height > px(0.) && form.bottom() <= alert.top());
        assert!(
            alert.size.height > short.size.height && alert.size.height <= px(116.),
            "{alert:?}"
        );
        assert_eq!(alert.left() - frame.left(), px(22.));
        assert_eq!(frame.right() - alert.right(), px(22.));
        assert_eq!(footer.top() - alert.bottom(), px(14.));
        assert_eq!(bounds(cx, "connection-footer"), footer);
        assert!(alert.contains(&bounds(cx, "copy-connection-error").center()));
        perform(&view, cx, ToggleTheme);
    }
    let message = bounds(cx, "connection-error-text");
    let alert = bounds(cx, "connection-error");
    cx.simulate_event(gpui::ScrollEvent {
        position: alert.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-72.))),
        ..Default::default()
    });
    cx.run_until_parked();
    assert!(bounds(cx, "connection-error-text").top() < message.top());
    assert_eq!(bounds(cx, "connection-error"), alert);
    click_control(cx, "copy-connection-error");
    cx.update(|_, cx| assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), error));
    perform(&view, cx, Panel(Cmd::Category(1)));
    bounds(cx, "profile-form-info");
    assert!(cx.debug_bounds("connection-error").is_none());
}

#[gpui::test]
fn connections_and_preferences(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, NewConnection);
    perform(&view, cx, Provider(2));
    perform(
        &view,
        cx,
        Panel(crate::dialogs::Cmd::Set(3, ":memory:".into())),
    );
    let original = cx.update(|_, cx| view.read(cx).tabs.len());
    perform(&view, cx, Submit);
    let target = cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.tabs.len(), original);
        s.idle.target.clone()
    });
    perform(&view, cx, TargetQuery(target, String::new(), String::new()));
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.profile().kind, "SQLite");
        assert!(s.session().unwrap().schema.tables.is_empty());
        assert!(s.tab().editor.read(cx).value.is_empty());
        s.tab()
            .editor
            .clone()
            .update(cx, |f, cx| f.set("SELECT 1;".into(), cx));
    });
    perform(&view, cx, Run);
    cx.update(|_, cx| assert!(view.read(cx).tab().data.total > 0));
    perform(&view, cx, Preferences);
    perform(&view, cx, ToggleTheme);
    perform(&view, cx, Dense);
    perform(&view, cx, Submit);
    perform(&view, cx, Save);
    cx.simulate_keystrokes("ctrl-a d e m o enter");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.settings.dense);
        assert_eq!(s.settings.saved[&s.tab().target.key()]["demo"], "SELECT 1;");
        let stored = serde_json::to_string(&s.settings).unwrap();
        let restored: crate::Settings = serde_json::from_str(&stored).unwrap();
        assert!(!restored.profiles.last().unwrap().online);
    });
}
#[gpui::test]
fn confirm_removal_in_the_selected_database(cx: &mut TestAppContext) {
    use crate::Removal;
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let shop = Target::new(0, "shop_db");
    let other = Target::new(0, "staging");
    perform(&view, cx, Use(other.clone()));
    perform(
        &view,
        cx,
        Remove(Removal::Table(shop.clone(), "reviews".into())),
    );
    perform(&view, cx, Cancel);
    cx.update(|_, cx| {
        assert!(
            view.read(cx).sessions[&shop]
                .schema
                .ddl
                .contains_key("reviews")
        )
    });
    perform(
        &view,
        cx,
        Remove(Removal::Table(shop.clone(), "reviews".into())),
    );
    perform(&view, cx, Submit);
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(!s.sessions[&shop].schema.ddl.contains_key("reviews"));
        assert!(s.sessions[&other].schema.ddl.contains_key("reviews"));
    });
    perform(&view, cx, Save);
    perform(&view, cx, Submit);
    perform(&view, cx, Remove(Removal::Database(other.clone())));
    perform(&view, cx, Submit);
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(!s.sessions.contains_key(&other));
        assert!(!s.settings.saved.contains_key(&other.key()));
        assert_eq!(s.tab().target, shop);
    });
    perform(&view, cx, Use(Target::new(2, "demo")));
    perform(&view, cx, Save);
    perform(&view, cx, Submit);
    perform(&view, cx, Remove(Removal::Connection(1)));
    perform(&view, cx, Submit);
    cx.update(|_, cx| {
        let s = view.read(cx);
        let moved = Target::new(1, "demo");
        assert_eq!(s.tab().target, moved);
        assert!(s.settings.saved.contains_key(&moved.key()));
        assert!(s.sessions.contains_key(&moved));
        assert_eq!(s.profile().kind, "SQLite");
    });
}

#[gpui::test]
fn run_sql_from_keyboard(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.total, 2193));
    cx.simulate_keystrokes("ctrl-j");
    cx.simulate_keystrokes("s e l e c t space 4 2");
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().editor.read(cx).value, "select 42"));
    cx.simulate_keystrokes("ctrl-enter");
    cx.run_until_parked();
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.visible(0, 0), "42"));
    cx.simulate_keystrokes("ctrl-a backspace");
    cx.update(|_, cx| assert!(view.read(cx).tab().editor.read(cx).value.is_empty()));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn tab_close_and_connection_info_keep_a_small_right_inset(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    for long in [false, true] {
        if long {
            cx.update(|_, cx| {
                view.update(cx, |s, cx| {
                    s.settings.sidebar = 200.;
                    s.tabs[0].title = "Long query title ".repeat(10);
                    let target = s.tab().target.clone();
                    s.sessions.get_mut(&target).unwrap().version =
                        "Long version string ".repeat(10);
                    cx.notify();
                })
            });
            cx.run_until_parked();
        }
        let close = bounds(cx, "close-tab-0");
        let info = bounds(cx, "connection-info");
        let divider = bounds(cx, "sidebar-divider");
        assert_eq!(bounds(cx, "tab-0").right() - close.right(), px(6.));
        assert_eq!(divider.center().x - info.right(), px(6.));
        assert!(info.right() < divider.left());
        assert_eq!(close.size.width, px(17.));
        assert_eq!(info.size.width, px(24.));
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn new_query_button_keeps_its_gap_after_scrolling_tabs(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    for (width, last) in [(1400., "tab-2"), (800., "tab-3")] {
        cx.simulate_resize(gpui::size(px(width), px(760.)));
        cx.run_until_parked();
        let strip = cx.update(|_, cx| view.read(cx).tab_scroll.clone());
        if width == 800. {
            assert!(strip.max_offset().x > px(0.));
            cx.simulate_event(gpui::ScrollEvent {
                position: strip.bounds().center(),
                delta: gpui::ScrollDelta::Pixels(point(px(-1000.), px(0.))),
                ..Default::default()
            });
            cx.run_until_parked();
        }
        let plus = bounds(cx, "new-query-tab");
        assert_eq!(plus.left() - bounds(cx, last).right(), px(4.));
        assert!(plus.right() <= strip.bounds().right());
        cx.simulate_mouse_move(plus.center(), None, Modifiers::default());
        cx.run_until_parked();
        let hover = cx.update(|_, cx| view.read(cx).theme.hover);
        assert!(painted_at(cx, plus.center(), hover));
        assert!(!painted_at(
            cx,
            point(plus.left() - px(2.), plus.center().y),
            hover
        ));
        let count = cx.update(|_, cx| view.read(cx).tabs.len());
        click_control(cx, "new-query-tab");
        cx.update(|_, cx| assert_eq!(view.read(cx).tabs.len(), count + 1));
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn navigate_orders_and_filter(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    click_control(cx, "tab-1");
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.total, 2256));
    perform(&view, cx, Page(1));
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.visible(0, 0), "8831"));
    perform(&view, cx, Filter(Some(3)));
    cx.simulate_keystrokes("p a i d enter");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let out = &view.read(cx).tab().data;
        assert!(out.total > 1000 && out.total < 2256);
        assert_eq!(out.page.index, 0);
        assert!(out.rows.iter().all(|r| r[3].as_deref() == Some("paid")));
    });
    perform(&view, cx, Design(true));
    perform(&view, cx, Design(false));
    perform(&view, cx, History);
    cx.update(|_, cx| assert!(view.read(cx).tab().history));
}

#[gpui::test]
fn edit_transaction_and_isolation(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Sql("BEGIN".into()));
    perform(&view, cx, Inline(0, 1));
    cx.simulate_keystrokes("ctrl-a b o b enter");
    cx.run_until_parked();
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.visible(0, 1), "bob"));
    perform(&view, cx, Sql("ROLLBACK".into()));
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.visible(0, 1), "Olivia Martin"));
    perform(
        &view,
        cx,
        Use(Target {
            profile: 1,
            db: "commerce".into(),
            schema: "analytics".into(),
        }),
    );
    perform(
        &view,
        cx,
        Table(
            Target {
                profile: 1,
                db: "commerce".into(),
                schema: "analytics".into(),
            },
            "events".into(),
            false,
        ),
    );
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.total, 2));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn structure_switch_draft_and_shortcuts(cx: &mut TestAppContext) {
    use crate::design::Cmd;
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    click_control(cx, "view-Structure");
    cx.update(|_, cx| assert!(view.read(cx).tab().structure));
    perform(&view, cx, SchemaEdit(Cmd::Add));
    cx.simulate_keystrokes("m e m o cmd-r");
    cx.run_until_parked();
    click_control(cx, "view-Data");
    cx.update(|_, cx| {
        let tab = view.read(cx).tab();
        assert!(!tab.structure);
        assert!(tab.designer.as_ref().unwrap().dirty(cx));
    });
    perform(&view, cx, Close(1));
    cx.update(|_, cx| {
        assert!(matches!(
            view.read(cx).dialog.as_ref().unwrap().kind,
            crate::Form::CloseDraft(1)
        ))
    });
    perform(&view, cx, Cancel);
    perform(&view, cx, Design(true));
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.cols.len(), 6));
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let tab = view.read(cx).tab();
        assert_eq!(tab.data.cols[6].name, "memo");
        assert_eq!(tab.data.total, 2256);
    });
}
#[gpui::test]
fn dialog_pages_and_export_mapping(cx: &mut TestAppContext) {
    use crate::dialogs::Cmd;
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Preferences);
    for page in 0..4 {
        perform(&view, cx, Panel(Cmd::Category(page)));
    }
    perform(&view, cx, Panel(Cmd::Appearance(Some(false))));
    perform(&view, cx, Submit);
    perform(&view, cx, NewConnection);
    perform(&view, cx, Provider(1));
    perform(&view, cx, Panel(Cmd::Advanced));
    perform(&view, cx, Panel(Cmd::Set(6, "demo-secret".into())));
    perform(&view, cx, OptionToggle);
    perform(&view, cx, Submit);
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.settings.profiles.last().unwrap().kind, "PostgreSQL");
        assert!(
            !serde_json::to_string(&s.settings)
                .unwrap()
                .contains("demo-secret")
        );
    });
    perform(&view, cx, Info(1));
    perform(&view, cx, Cancel);
    perform(&view, cx, Database(1));
    perform(&view, cx, Cancel);
    perform(&view, cx, Switch(1));
    perform(&view, cx, Export);
    perform(&view, cx, Submit);
    perform(&view, cx, Panel(Cmd::Include(Some(1))));
    perform(&view, cx, Panel(Cmd::Set(4, "order_no".into())));
    perform(&view, cx, Submit);
    cx.update(|_, cx| {
        let d = view.read(cx).dialog.as_ref().unwrap();
        assert_eq!(d.page, 2, "{}", d.error);
        let text = String::from_utf8(d.transfer_bytes(2, cx).unwrap()).unwrap();
        assert!(text.starts_with("order_no,total_amount,status"));
        assert_eq!(text.lines().count(), 3);
    });
    perform(&view, cx, Cancel);
    perform(
        &view,
        cx,
        DuplicateTable(Target::new(0, "shop_db"), "orders".into()),
    );
    perform(&view, cx, Submit);
    cx.update(|_, cx| {
        let tab = view.read(cx).tab();
        assert_eq!(tab.title, "orders_copy");
        assert_eq!(tab.data.total, 2256);
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn row_write_keeps_the_grid_visible_and_allows_tab_switches(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    for a in [
        Switch(1),
        Inline(0, 4),
        CellValue(Some("pending note".into())),
    ] {
        perform(&view, cx, a);
    }
    draw_pending(&view, cx, Submit);
    bounds(cx, "row-write-status");
    bounds(cx, "writing-tab-1");
    bounds(cx, "row-0");
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.edit.is_none());
        assert!(s.session().unwrap().db.is_none());
        let draft = s.tab().row_draft.as_ref().unwrap();
        assert_eq!(draft.fields[4].value(cx), Some("pending note"));
    });
    draw_pending(&view, cx, Submit);
    draw_pending(&view, cx, Switch(2));
    bounds(cx, "writing-tab-1");
    assert!(cx.debug_bounds("row-write-status").is_none());
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.active, 2);
        assert!(s.busy.is_none() && s.session().unwrap().db.is_some());
        assert!(s.tabs[1].row_draft.is_none());
        assert_eq!(s.tabs[1].data.visible(0, 4), "pending note");
        assert_eq!(
            s.session()
                .unwrap()
                .history
                .iter()
                .filter(|h| h.statement().starts_with("UPDATE"))
                .count(),
            1
        );
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn row_write_failure_restores_the_draft_on_its_own_tab(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    cx.update(|_, cx| {
        view.read(cx).session().unwrap().db.as_ref().unwrap().local().unwrap()
            .execute_batch("CREATE TRIGGER reject BEFORE UPDATE ON orders BEGIN SELECT RAISE(ABORT, 'blocked'); END;").unwrap();
    });
    perform(&view, cx, Inline(0, 4));
    perform(&view, cx, CellValue(Some("keep me".into())));
    draw_pending(&view, cx, Switch(2));
    bounds(cx, "writing-tab-1");
    cx.update(|_, cx| assert_eq!(view.read(cx).active, 2));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.active, 2);
        assert!(s.edit.is_none() && s.busy.is_none());
    });
    perform(&view, cx, Switch(1));
    bounds(cx, "cell-error");
    cx.update(|_, cx| {
        let s = view.read(cx);
        let edit = s.edit.as_ref().unwrap();
        assert_eq!(edit.fields[4].value(cx), Some("keep me"));
        assert!(edit.error.as_ref().unwrap().message.contains("blocked"));
        assert_ne!(s.tab().data.visible(0, 4), "keep me");
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn row_write_shows_insert_and_delete_progress(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    for a in [
        Switch(2),
        SortBy(Some((0, true))),
        Edit(None, 0),
        CellValue(Some("new customer".into())),
    ] {
        perform(&view, cx, a);
    }
    draw_pending(&view, cx, Submit);
    bounds(cx, "row-write-status");
    cx.update(|_, cx| assert_eq!(view.read(cx).row_write().unwrap().1, "Adding row…"));
    cx.run_until_parked();
    let count = cx.update(|_, cx| {
        let t = view.read(cx).tab();
        assert_eq!(t.data.visible(0, 1), "new customer");
        t.data.total
    });
    perform(&view, cx, Delete(0));
    draw_pending(&view, cx, Submit);
    bounds(cx, "row-write-status");
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.dialog.is_none());
        assert_eq!(s.row_write().unwrap().1, "Deleting row…");
        assert_eq!(s.tab().data.total, count);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.busy.is_none());
        assert_eq!(s.tab().data.total, count - 1);
    });
}

#[gpui::test]
fn row_write_follows_the_clicked_record_after_resorting(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    perform(&view, cx, SortBy(Some((2, false))));
    let clicked = cx.update(|_, cx| view.read(cx).tab().data.visible(1, 0));
    for a in [
        Inline(0, 2),
        CellValue(Some("98765".into())),
        PickCell(1, 4),
    ] {
        perform(&view, cx, a);
    }
    cx.update(|_, cx| {
        let t = view.read(cx).tab();
        let (row, column) = t.selected.unwrap();
        assert_eq!(column, 4);
        assert_eq!(t.data.visible(row, 0), clicked);
    });
}

#[gpui::test]
fn saving_a_row_opens_the_log_and_preserves_the_page(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    for action in [
        Switch(1),
        Limit(25),
        FilterValue(3, "paid".into()),
        Sort(0),
        Page(1),
        Hide(5),
    ] {
        perform(&view, cx, action);
    }
    let (before, key) = cx.update(|_, cx| {
        let s = view.read(cx);
        (
            s.session().unwrap().history.len(),
            s.tab().data.visible(2, 0),
        )
    });
    perform(&view, cx, Inline(2, 4));
    perform(&view, cx, CellValue(Some("Max's ?".into())));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = view.read(cx);
        let t = s.tab();
        assert!(t.log && !t.log_expanded);
        assert_eq!(t.selected, Some((2, 4)));
        assert_eq!(t.data.page.filters[0].value, "paid");
        assert_eq!(t.data.page.sort, [(0, false)]);
        assert_eq!(t.data.page.index, 1);
        assert!(t.hidden.contains(&5));
        let h = &s.session().unwrap().history;
        assert_eq!(h.len(), before + 1);
        let sql = h[0].statement();
        assert!(sql.contains("UPDATE main.\"orders\""));
        assert!(sql.contains("'Max''s ?'"));
        assert!(sql.contains(&format!("WHERE \"id\" = {key}")));
        assert!(!sql.contains("SELECT"));
    });
    #[cfg(debug_assertions)]
    assert!(bounds(cx, "sql-log").size.height >= px(58.));
    perform(&view, cx, Log);
    for action in [
        Inline(2, 4),
        Cancel,
        Inline(2, 4),
        Submit,
        Inline(2, 2),
        CellValue(Some("invalid".into())),
        Submit,
    ] {
        perform(&view, cx, action);
    }
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(!s.tab().log);
        assert!(s.edit.as_ref().unwrap().error.is_some());
        assert_eq!(s.session().unwrap().history.len(), before + 1);
    });
}

#[gpui::test]
fn writes_and_rollback_survive_cross_tab_refresh(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    for action in [
        Switch(1),
        Sql("BEGIN;".into()),
        SortBy(Some((0, true))),
        Inline(0, 2),
        CellValue(Some("881.5".into())),
        Submit,
        Switch(0),
    ] {
        perform(&view, cx, action);
    }
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.tab().data.visible(0, 2), "881.50");
        assert!(
            s.session().unwrap().history[0]
                .statement()
                .starts_with("UPDATE")
        );
        assert!(!s.tab().log);
    });
    perform(&view, cx, Sql("ROLLBACK;".into()));
    perform(&view, cx, Switch(1));
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.tab().data.visible(0, 2), "299.00");
        assert_eq!(s.session().unwrap().history[0].statement(), "ROLLBACK;");
    });
    perform(&view, cx, Delete(0));
    perform(&view, cx, Submit);
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.tab().log);
        assert_eq!(s.tab().data.total, 2255);
        assert!(
            s.session().unwrap().history[0]
                .statement()
                .starts_with("DELETE FROM")
        );
    });
}

#[gpui::test]
fn linked_update_is_atomic_and_logs_only_the_committed_pair(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let query = "SELECT o.id, o.total_amount, c.name AS person FROM orders AS o INNER JOIN customers AS c ON o.customer_id=c.id ORDER BY o.id DESC LIMIT 10;";
    for action in [
        Open(String::new(), query.into()),
        Run,
        Inline(0, 1),
        CellValue(Some("300".into())),
        Inline(0, 2),
        CellValue(Some("Lee".into())),
    ] {
        perform(&view, cx, action);
    }
    cx.update(|_,cx|{
        let s=view.read(cx);
        let db=s.session().unwrap().db.as_ref().unwrap().local().unwrap();
        db.execute_batch("CREATE TRIGGER reject_name BEFORE UPDATE ON customers BEGIN SELECT RAISE(ABORT, 'invalid customer'); END;").unwrap();
    });
    perform(&view, cx, Submit);
    cx.update(|_, cx| {
        let s = view.read(cx);
        let session = s.session().unwrap();
        assert!(!s.tab().log);
        assert_eq!(session.history.len(), 2);
        assert!(
            s.edit
                .as_ref()
                .unwrap()
                .error
                .as_ref()
                .unwrap()
                .message
                .contains("invalid customer")
        );
        let db = session.db.as_ref().unwrap().local().unwrap();
        assert_eq!(
            db.query_row("SELECT total_amount FROM orders WHERE id=10086", [], |r| {
                r.get::<_, f64>(0)
            })
            .unwrap(),
            299.
        );
        db.execute_batch("DROP TRIGGER reject_name").unwrap();
    });
    perform(&view, cx, Submit);
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.tab().log);
        assert_eq!(s.tab().data.visible(0, 2), "Lee");
        let h = &s.session().unwrap().history;
        assert_eq!(h.len(), 3);
        assert_eq!(h[0].sql.matches("UPDATE").count(), 2);
        assert!(h[0].sql.contains("main.\"orders\"") && h[0].sql.contains("main.\"customers\""));
    });
}

#[gpui::test]
fn linked_insert_checks_names_and_records_both_statements(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Edit(None, 0));
    perform(&view, cx, CellValue(Some("New O'Brien".into())));
    cx.simulate_keystrokes("tab 4 5 0 enter");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.tab().log);
        let h = &s.session().unwrap().history;
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].sql.matches("INSERT INTO").count(), 2);
        assert!(h[0].sql.contains("New O''Brien"));
        assert_eq!(s.tab().data.total, 2194);
        let db = s.session().unwrap().db.as_ref().unwrap().local().unwrap();
        db.execute_batch("INSERT INTO customers(name) VALUES ('same'), ('same')")
            .unwrap();
    });
    perform(&view, cx, Log);
    perform(&view, cx, Edit(None, 0));
    cx.simulate_keystrokes("s a m e tab 3 5 0 enter");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(
            s.edit
                .as_ref()
                .unwrap()
                .error
                .as_ref()
                .unwrap()
                .message
                .contains("Multiple rows in \"customers\"")
        );
        assert_eq!(s.session().unwrap().history.len(), 2);
        assert!(!s.tab().log);
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn history_filters_previews_and_reopens_original_sql(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let click = |cx: &mut VisualTestContext, selector| {
        let p = bounds(cx, selector).center();
        cx.simulate_click(p, Modifiers::default());
        cx.run_until_parked();
    };
    for a in [Open("".into(), "SELECT 42;".into()), Run, Log] {
        perform(&view, cx, a);
    }
    click(cx, "copy-log-2");
    cx.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().and_then(|c| c.text()).unwrap(),
            "SELECT 42 LIMIT 1000 OFFSET 0;"
        )
    });
    perform(
        &view,
        cx,
        Open("".into(), "SELECT nope FROM missing;".into()),
    );
    perform(&view, cx, Run);
    perform(&view, cx, History);
    perform(&view, cx, HistoryFilter(Some(true)));
    click(cx, "history-search");
    cx.simulate_keystrokes("t a b l e");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = view.read(cx);
        let matches = s.matching_history(cx);
        assert_eq!(matches.len(), 1);
        assert!(matches[0].error.as_ref().unwrap().contains("no such table"));
    });
    cx.simulate_keystrokes("ctrl-a backspace");
    perform(&view, cx, HistoryFilter(Some(false)));
    click(cx, "history-row-0");
    click(cx, "history-copy");
    cx.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().and_then(|c| c.text()).unwrap(),
            "SELECT 42;"
        )
    });
    click(cx, "history-open");
    cx.update(|w, cx| {
        let s = view.read(cx);
        assert!(!s.tab().history);
        assert_eq!(s.tab().editor.read(cx).value, "SELECT 42;");
        assert!(s.tab().editor.read(cx).focus.is_focused(w));
        assert!(s.tab().data.rows.is_empty());
    });
}

#[gpui::test]
fn execution_modes_and_background_refresh_never_replay_writes(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let script =
        "INSERT INTO customers(name) VALUES ('one off');\nSELECT COUNT(*) AS n FROM customers;";
    perform(&view, cx, Open(String::new(), script.into()));
    perform(&view, cx, RunSelection);
    cx.update(|_, cx| assert_eq!(view.read(cx).session().unwrap().history.len(), 1));
    cx.simulate_keystrokes("ctrl-end shift-home");
    cx.update(|_, cx| {
        assert_eq!(
            view.read(cx).tab().editor.read(cx).selection(),
            "SELECT COUNT(*) AS n FROM customers;"
        )
    });
    perform(&view, cx, RunSelection);
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.visible(0, 0), "30"));
    cx.simulate_keystrokes("ctrl-end");
    perform(&view, cx, Run);
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.visible(0, 0), "30"));
    perform(&view, cx, RunAll);
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.visible(0, 0), "31"));
    for action in [
        Switch(2),
        Inline(0, 1),
        CellValue(Some("Renamed".into())),
        Submit,
        Switch(3),
    ] {
        perform(&view, cx, action);
    }
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.tab().data.visible(0, 0), "31");
        assert_eq!(s.tab().editor.read(cx).value, script);
        assert_eq!(
            s.session()
                .unwrap()
                .history
                .iter()
                .filter(|entry| entry.sql == script)
                .count(),
            1
        );
    });
}

#[gpui::test]
fn view_sql_reproduces_a_filtered_page_without_internal_columns(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    for action in [
        Switch(1),
        FilterValue(3, "paid".into()),
        Limit(25),
        SortBy(Some((2, true))),
        Page(1),
    ] {
        perform(&view, cx, action);
    }
    let expected = cx.update(|_, cx| view.read(cx).tab().data.rows.clone());
    perform(&view, cx, ViewSql);
    cx.update(|_, cx| {
        let s = view.read(cx);
        let query = &s.tab().editor.read(cx).value;
        assert!(query.contains("paid") && query.contains("ORDER BY 3 DESC LIMIT 25 OFFSET 25;"));
        assert!(!query.contains("rowid"));
    });
    perform(&view, cx, Run);
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.rows, expected));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn click_outside_edit_saves_before_navigation(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    perform(&view, cx, Inline(0, 1));
    cx.simulate_keystrokes("9");
    click_control(cx, "sidebar-search");
    cx.update(|w, cx| {
        let s = view.read(cx);
        assert!(s.search.read(cx).focus.is_focused(w));
        assert!(s.tab().log);
        assert!(s.edit.is_none());
        assert_eq!(s.tab().data.visible(0, 1), "9");
    });
    perform(&view, cx, Inline(0, 1));
    cx.simulate_keystrokes("z");
    click_control(cx, "sidebar-search");
    cx.update(|w, cx| {
        let s = view.read(cx);
        let edit = s.edit.as_ref().unwrap();
        assert!(edit.fields[1].input.read(cx).focus.is_focused(w));
        assert!(edit.error.is_some());
        assert_eq!(s.tab().data.visible(0, 1), "9");
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn sidebar_menu_survives_stationary_pointer(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollEvent, TouchPhase};

    let clock = cx.executor();
    let (_view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let node = "node-Tables-orders";
    let position = bounds(cx, node).center();
    cx.simulate_mouse_move(position, None, Modifiers::default());
    right_click(cx, node);
    let panel = bounds(cx, "menu-panel");
    assert!(!panel.contains(&position));
    cx.simulate_mouse_move(position, None, Modifiers::default());
    clock.advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(bounds(cx, "menu-panel"), panel);

    for touch_phase in [TouchPhase::Started, TouchPhase::Ended] {
        cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), px(0.))),
            touch_phase,
            ..Default::default()
        });
        cx.run_until_parked();
        assert_eq!(bounds(cx, "menu-panel"), panel);
    }
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Lines(point(0., -1.)),
        ..Default::default()
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("menu-panel").is_none());
}

#[cfg(debug_assertions)]
#[gpui::test]
fn sidebar_menu_only_closes_when_window_bounds_actually_change(cx: &mut TestAppContext) {
    let (_view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    right_click(cx, "node-Tables-orders");
    let panel = bounds(cx, "menu-panel");
    cx.update(|w, cx| w.bounds_changed(cx));
    cx.run_until_parked();
    assert_eq!(bounds(cx, "menu-panel"), panel);
    cx.simulate_resize(gpui::size(px(940.), px(640.)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("menu-panel").is_none());
}

#[cfg(debug_assertions)]
#[gpui::test]
fn sidebar_context_submenus_and_multiselect(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let right_click = |cx: &mut VisualTestContext, key| {
        let p = bounds(cx, key).center();
        cx.simulate_mouse_down(p, gpui::MouseButton::Right, Modifiers::default());
        cx.simulate_mouse_up(p, gpui::MouseButton::Right, Modifiers::default());
        cx.run_until_parked();
    };
    right_click(cx, "node-Tables-orders");
    let copy = bounds(cx, "menu-Copy");
    cx.simulate_mouse_move(copy.center(), None, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_event(gpui::ScrollEvent {
        position: copy.center(),
        touch_phase: gpui::TouchPhase::Ended,
        ..Default::default()
    });
    cx.run_until_parked();
    assert!(bounds(cx, "menu-Copy DDL").left() > copy.center().x);
    bounds(cx, "menu-icon-Copy Name");
    assert!(cx.debug_bounds("menu-icon-Copy DDL").is_none());
    assert_eq!(
        bounds(cx, "menu-label-Copy Name").left(),
        bounds(cx, "menu-label-Copy DDL").left()
    );
    cx.simulate_keystrokes("left");
    cx.run_until_parked();
    assert!(cx.debug_bounds("menu-Copy DDL").is_none());
    let dump = bounds(cx, "menu-Dump SQL");
    cx.simulate_mouse_move(dump.center(), None, Modifiers::default());
    cx.run_until_parked();
    bounds(cx, "menu-Structure Only");
    bounds(cx, "menu-Data Only");
    bounds(cx, "menu-icon-Structure and Data");
    assert!(cx.debug_bounds("menu-icon-Structure Only").is_none());
    cx.simulate_keystrokes("escape escape");
    cx.run_until_parked();
    for key in ["node-Tables-orders", "node-Tables-customers"] {
        let p = bounds(cx, key).center();
        cx.simulate_click(
            p,
            Modifiers {
                platform: true,
                ..Default::default()
            },
        );
        cx.run_until_parked();
    }
    right_click(cx, "node-Tables-customers");
    let p = bounds(cx, "menu-Delete Tables…").center();
    cx.simulate_click(p, Modifiers::default());
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = view.read(cx);
        let crate::Form::Remove { object, .. } = &s.dialog.as_ref().unwrap().kind else {
            panic!()
        };
        let (_, sql) = object.sql().unwrap();
        assert_eq!(sql, "DROP TABLE \"orders\";\nDROP TABLE \"customers\";");
        assert!(
            s.sessions[&s.tab().target]
                .schema
                .tables
                .contains(&"orders".into())
        );
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn submenu_icons_cover_dynamic_and_grouped_items(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.open_node(crate::explorer::Node::Connection(0), w);
            cx.notify();
        })
    });
    cx.run_until_parked();
    click_control(cx, "menu-Dump Database");
    bounds(cx, "menu-icon-shop_db");
    assert!(cx.debug_bounds("menu-icon-analytics").is_none());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    click_control(cx, "menu-Move to Group");
    bounds(cx, "menu-icon-New Group…");
    cx.simulate_keystrokes("escape escape");
    cx.run_until_parked();
    right_click(cx, "cell-0-0");
    click_control(cx, "menu-Column Options");
    for key in [
        "menu-icon-Sort Ascending",
        "menu-icon-Filter by Column",
        "menu-icon-Hide Column",
        "menu-icon-Refresh",
    ] {
        bounds(cx, key);
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn preview_switch_and_rename_indexed_column(cx: &mut TestAppContext) {
    use crate::{design::Cmd::*, schema::Prop::Name};
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    perform(&view, cx, Design(true));
    perform(&view, cx, SchemaEdit(Section(5)));
    let preview = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            view.read(cx)
                .tab()
                .designer
                .as_ref()
                .unwrap()
                .preview_sql(cx)
                .unwrap()
        })
    };
    let click = |cx: &mut VisualTestContext, k| {
        let p = bounds(cx, k).center();
        cx.simulate_click(p, Modifiers::default());
        cx.run_until_parked();
    };
    let full = preview(cx);
    assert!(full.contains("CREATE TABLE") && full.contains("CREATE INDEX"));
    click(cx, "preview-Changes");
    assert!(preview(cx).is_empty());
    bounds(cx, "no-changes");
    perform(&view, cx, SchemaEdit(Section(0)));
    perform(&view, cx, SchemaEdit(Set(1, Name, "buyer_id".into())));
    perform(&view, cx, SchemaEdit(Section(5)));
    assert_eq!(
        preview(cx),
        "ALTER TABLE \"orders\" RENAME COLUMN \"customer_id\" TO \"buyer_id\";"
    );
    click(cx, "preview-Full SQL");
    let full = preview(cx);
    assert!(!full.contains("customer_id") && !full.contains("__luma_new"));
    let clone = rusqlite::Connection::open_in_memory().unwrap();
    clone.execute_batch(&full).unwrap();
    assert_eq!(crate::db::catalog(&clone).unwrap().indexes.len(), 2);
    click(cx, "preview-Changes");
    perform(&view, cx, SchemaEdit(Apply));
    assert!(preview(cx).is_empty());
    cx.update(|_, cx| {
        let tab = view.read(cx).tab();
        assert_eq!(tab.data.total, 2256);
        assert_eq!(tab.data.cols[1].name, "buyer_id");
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn sparse_columns_do_not_stretch(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    for i in [1, 2, 4, 5] {
        perform(&view, cx, Hide(i));
    }
    let id = bounds(cx, "header-0");
    let status = bounds(cx, "header-3");
    assert!(id.size.width <= px(138.) && status.size.width <= px(180.));
    assert_eq!(status.right(), bounds(cx, "cell-0-3").right());
}

#[gpui::test]
fn explorer_scopes_groups_indexes_and_exports(cx: &mut TestAppContext) {
    use crate::explorer::Cmd::*;
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let other = Target::new(0, "staging");
    perform(
        &view,
        cx,
        Explore(Members(
            Some(other.clone()),
            None,
            vec!["orders".into()],
            false,
        )),
    );
    cx.simulate_keystrokes("s a l e s");
    perform(&view, cx, Explore(Check(Some("customers".into()))));
    perform(&view, cx, Submit);
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(
            s.settings.table_groups[&other.key()]["sales"],
            ["orders", "customers"]
        );
        assert_ne!(s.tab().target, other);
    });
    perform(
        &view,
        cx,
        Explore(Transfer(other.clone(), Some("orders".into()), false)),
    );
    perform(&view, cx, Submit);
    cx.update(|_, cx| {
        let s = view.read(cx);
        let d = s.dialog.as_ref().unwrap();
        assert_eq!(d.transfer.as_ref().unwrap().source.rows.len(), 2256);
        let bytes = d.transfer_bytes(10, cx).unwrap();
        assert!(
            String::from_utf8(bytes)
                .unwrap()
                .starts_with("id,customer_id")
        );
    });
    perform(&view, cx, Cancel);
    perform(
        &view,
        cx,
        Explore(Index(other.clone(), "idx_customer".into())),
    );
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.tab().target, other);
        assert_eq!(
            s.tab().data.visible(0, 0),
            "customer_id",
            "{}",
            s.tab().error
        );
    });
    perform(
        &view,
        cx,
        Remove(crate::Removal::TableGroup(other.clone(), "sales".into())),
    );
    perform(&view, cx, Submit);
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.settings.table_groups[&other.key()].is_empty());
        assert!(
            s.sessions[&other]
                .schema
                .tables
                .contains(&"customers".into())
        );
    });
}

#[gpui::test]
fn scoped_append_mapping_and_batch_rollback(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let t = Target::new(0, "staging");
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply_write_at(
                t.clone(),
                "CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT, qty INT DEFAULT 5);",
                cx,
            )
            .unwrap();
        })
    });
    perform(
        &view,
        cx,
        Explore(crate::explorer::Cmd::Transfer(
            t.clone(),
            Some("items".into()),
            true,
        )),
    );
    cx.update(|_, cx| {
        view.update(cx, |s, _| {
            s.dialog.as_mut().unwrap().transfer.as_mut().unwrap().bytes =
                b"name,id\nO'Brien,3\n".to_vec();
        })
    });
    perform(&view, cx, Submit);
    cx.update(|_, cx| {
        let d = view.read(cx).dialog.as_ref().unwrap();
        assert!(d.transfer.as_ref().unwrap().skip.contains(&0));
        assert_eq!(d.val(5, cx), "id");
    });
    perform(
        &view,
        cx,
        Panel(crate::dialogs::Cmd::Set(4, "unknown".into())),
    );
    perform(&view, cx, Submit);
    cx.update(|_, cx| {
        assert!(
            view.read(cx)
                .dialog
                .as_ref()
                .unwrap()
                .error
                .contains("Unknown target column")
        )
    });
    perform(
        &view,
        cx,
        Panel(crate::dialogs::Cmd::Set(4, "label".into())),
    );
    perform(&view, cx, Submit);
    perform(&view, cx, Submit);
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.tab().target, t);
        assert_eq!(s.tab().data.visible(0, 1), "O'Brien");
        assert_eq!(s.tab().data.visible(0, 2), "5");
        assert!(
            !s.sessions[&Target::new(0, "shop_db")]
                .schema
                .tables
                .contains(&"items".into())
        );
    });
    perform(
        &view,
        cx,
        Remove(crate::Removal::Tables(
            t.clone(),
            vec!["items".into(), "missing".into()],
            true,
        )),
    );
    perform(&view, cx, Submit);
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(!s.dialog.as_ref().unwrap().error.is_empty());
        let db = s.sessions[&t].db.as_ref().unwrap().local().unwrap();
        assert_eq!(crate::db::all_rows(db, "items").unwrap().total, 1);
    });
}

#[gpui::test]
fn saved_query_conflict_and_open_draft(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let target = Target::new(0, "shop_db");
    perform(&view, cx, Save);
    perform(&view, cx, Submit);
    perform(
        &view,
        cx,
        TargetQuery(target.clone(), String::new(), "SELECT 8".into()),
    );
    perform(&view, cx, Save);
    perform(
        &view,
        cx,
        Panel(crate::dialogs::Cmd::Set(0, "Query 1".into())),
    );
    perform(&view, cx, Submit);
    cx.update(|_, cx| {
        assert!(
            view.read(cx)
                .dialog
                .as_ref()
                .unwrap()
                .error
                .contains("Save again")
        )
    });
    perform(&view, cx, Submit);
    perform(&view, cx, Switch(0));
    perform(
        &view,
        cx,
        TargetQuery(target, "Query 1".into(), "SELECT 2".into()),
    );
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.tabs.len(), 4);
        assert_eq!(s.tab().editor.read(cx).value, "SELECT 8");
    });
}

#[gpui::test]
fn export_script_and_database_options(cx: &mut TestAppContext) {
    use crate::dialogs::Cmd::Set;
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Export);
    perform(&view, cx, Panel(Set(1, "SQL".into())));
    perform(&view, cx, Submit);
    cx.update(|_, cx| {
        let s = view.read(cx);
        let d = s.dialog.as_ref().unwrap();
        assert_eq!(d.page, 2);
        assert_eq!(
            d.transfer_bytes(usize::MAX, cx).unwrap(),
            s.tab().editor.read(cx).value.as_bytes()
        );
    });
    perform(&view, cx, Cancel);
    perform(&view, cx, Database(0));
    perform(&view, cx, Panel(Set(1, "latin1".into())));
    cx.update(|_, cx| {
        assert_eq!(
            view.read(cx).dialog.as_ref().unwrap().val(2, cx),
            "latin1_swedish_ci"
        )
    });
    perform(&view, cx, Cancel);
    perform(&view, cx, Database(1));
    perform(&view, cx, Panel(Set(0, "newdb".into())));
    perform(&view, cx, Panel(Set(7, "-2".into())));
    perform(&view, cx, Submit);
    cx.update(|_, cx| {
        assert!(
            view.read(cx)
                .dialog
                .as_ref()
                .unwrap()
                .error
                .contains("nonnegative")
        )
    });
}

#[cfg(debug_assertions)]
fn right_click(cx: &mut VisualTestContext, name: &'static str) {
    let p = bounds(cx, name).center();
    cx.simulate_mouse_down(p, gpui::MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(p, gpui::MouseButton::Right, Modifiers::default());
    cx.run_until_parked();
}
#[cfg(debug_assertions)]
pub(super) fn click_control(cx: &mut VisualTestContext, name: &'static str) {
    let p = bounds(cx, name).center();
    cx.simulate_click(p, Modifiers::default());
    cx.run_until_parked();
}
#[cfg(debug_assertions)]
#[gpui::test]
fn editor_context_preserves_selection_and_keyboard_focus(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let sql = "select 1;\nselect 42 as score;";
    perform(&view, cx, Open("Demo".into(), sql.into()));
    right_click(cx, "sql-editor");
    cx.update(|_, cx| {
        assert!(matches!(
            view.read(cx).menu.as_ref().unwrap().entries[0].1,
            Noop
        ))
    });
    assert_eq!(
        bounds(cx, "menu-label-Run Selection").left(),
        bounds(cx, "menu-label-Run All").left()
    );
    assert!(bounds(cx, "separator-Copy SQL").top() > bounds(cx, "menu-Save Query…").bottom());
    cx.simulate_keystrokes("end enter");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let t = view.read(cx).tab();
        assert_eq!(t.editor.read(cx).selection(), sql);
    });
    cx.simulate_keystrokes("ctrl-end shift-home");
    right_click(cx, "sql-editor");
    click_control(cx, "menu-Copy SQL");
    cx.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            "select 42 as score;"
        )
    });
    right_click(cx, "sql-editor");
    click_control(cx, "menu-Run Selection");
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.visible(0, 0), "42"));
    right_click(cx, "sql-editor");
    click_control(cx, "menu-Format SQL");
    cx.update(|_, cx| assert!(view.read(cx).tab().editor.read(cx).value.contains("SELECT")));
    cx.simulate_keystrokes("ctrl-z");
    cx.run_until_parked();
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().editor.read(cx).value, sql));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn result_context_copies_raw_rows_and_filters_by_display(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(
        &view,
        cx,
        Open(
            "Report".into(),
            "SELECT 12.5 AS amount, NULL AS missing, '水' AS name UNION ALL SELECT 3, 4, '火'"
                .into(),
        ),
    );
    perform(&view, cx, RunAll);
    perform(&view, cx, Hide(1));
    for (item, text) in [
        ("menu-Copy Value", "12.5"),
        ("menu-Copy Row", "12.5\tNULL\t水"),
    ] {
        right_click(cx, "cell-0-0");
        click_control(cx, item);
        cx.update(|_, cx| assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), text));
    }
    right_click(cx, "cell-0-0");
    assert_eq!(
        bounds(cx, "menu-label-Copy Value").left(),
        bounds(cx, "menu-label-Copy Row as JSON").left()
    );
    click_control(cx, "menu-Copy Row as JSON");
    cx.update(|_, cx| {
        let row: serde_json::Value =
            serde_json::from_str(&cx.read_from_clipboard().unwrap().text().unwrap()).unwrap();
        assert_eq!(
            row,
            serde_json::json!({"amount":12.5,"missing":null,"name":"水"})
        );
    });
    right_click(cx, "cell-0-0");
    click_control(cx, "menu-Filter by Value");
    cx.update(|_, cx| {
        let t = view.read(cx).tab();
        assert_eq!(t.data.page.filters[0].value, "12.5");
        assert_eq!(t.data.total, 1);
    });
    perform(&view, cx, ClearFilter);
    right_click(cx, "header-0");
    click_control(cx, "menu-Sort Ascending");
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.visible(0, 0), "3"));
    right_click(cx, "header-0");
    click_control(cx, "menu-Refresh");
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.page.sort, [(0, false)]));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn tab_menu_uses_clicked_query_and_confirms_drafts(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    right_click(cx, "tab-0");
    click_control(cx, "menu-Duplicate Query");
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(
            s.tab().editor.read(cx).value,
            crate::fixtures::RECENT.trim()
        );
        assert!(s.tab().saved_name.is_none());
    });
    right_click(cx, "tab-1");
    click_control(cx, "menu-Close Other Tabs");
    cx.update(|_, cx| {
        assert!(
            view.read(cx)
                .dialog
                .as_ref()
                .unwrap()
                .info
                .contains("2 tabs")
        )
    });
    perform(&view, cx, Cancel);
    cx.update(|_, cx| assert_eq!(view.read(cx).tabs.len(), 4));
    perform(&view, cx, CloseOthers(1));
    perform(&view, cx, Submit);
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.tabs.len(), 1);
        assert_eq!(s.tab().title, "orders");
    });
}

#[gpui::test]
fn local_filter_and_sort_never_replay_returning(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view,cx,Open("Local".into(),"CREATE TABLE numbers(n INTEGER); INSERT INTO numbers VALUES (20),(3),(11) RETURNING n;".into()));
    for a in [RunAll, SortBy(Some((0, false))), FilterValue(0, "1".into())] {
        perform(&view, cx, a);
    }
    cx.update(|_, cx| {
        let out = &view.read(cx).tab().data;
        assert_eq!(out.total, 0);
    });
    perform(&view, cx, SetOperator(crate::Op::Contains));
    perform(&view, cx, ApplyFilter);
    cx.update(|_, cx| {
        let out = &view.read(cx).tab().data;
        assert_eq!(out.total, 1);
        assert_eq!(out.visible(0, 0), "11");
    });
    perform(&view, cx, ClearFilter);
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.tab().data.visible(0, 0), "3");
        assert_eq!(s.tab().data.total, 3);
        assert_eq!(
            s.session()
                .unwrap()
                .db
                .as_ref()
                .unwrap()
                .local()
                .unwrap()
                .query_row("SELECT count(*) FROM numbers", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            3
        );
    });
}

#[gpui::test]
fn custom_limit_validates_and_can_be_cancelled(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Limit(0));
    cx.simulate_keystrokes("0 enter");
    cx.run_until_parked();
    cx.update(|_, cx| assert!(view.read(cx).limit_input.is_some()));
    cx.simulate_keystrokes("ctrl-a 2 0 enter");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.tab().data.rows.len(), 20);
        assert!(s.limit_input.is_none());
    });
    perform(&view, cx, Limit(0));
    cx.simulate_keystrokes("4 0 escape");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.tab().data.page.size, 20);
        assert!(s.limit_input.is_none());
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn column_keyboard_resize_and_fit(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    click_control(cx, "resize-0");
    let right = bounds(cx, "resize-0").center().x;
    let next = bounds(cx, "resize-1").center().x;
    cx.simulate_keystrokes("right");
    cx.run_until_parked();
    assert_eq!(bounds(cx, "resize-0").center().x, right + gpui::px(12.));
    assert_eq!(bounds(cx, "resize-1").center().x, next + gpui::px(12.));
    cx.simulate_keystrokes("tab left");
    cx.run_until_parked();
    assert_eq!(bounds(cx, "resize-1").center().x, next);
    cx.simulate_keystrokes("shift-tab enter escape");
    cx.run_until_parked();
    assert_ne!(bounds(cx, "resize-0").center().x, right + gpui::px(12.));
    cx.update(|_, cx| assert!(view.read(cx).resize_column.is_none()));
}

#[test]
fn multiline_sql_runs_keep_utf8_boundaries() {
    let sql = "/* 说明\nSELECT */ SELECT 'a''b\n中文' AS col";
    let base = gpui::TextRun {
        len: 0,
        font: gpui::font("Menlo"),
        color: gpui::rgb(0xffffff).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let mut highlight = crate::input::highlighter(sql, &base, true);
    let mut start = 0;
    let mut lines = vec![];
    for line in sql.lines() {
        let runs = highlight(start..start + line.len());
        let mut end = 0;
        for r in &runs {
            end += r.len;
            assert!(line.is_char_boundary(end));
        }
        assert_eq!(end, line.len());
        lines.push(runs);
        start += line.len() + 1;
    }
    assert_eq!(lines[0][0].color, lines[1][0].color);
    assert_ne!(lines[1][0].color, lines[2][0].color);
    assert_eq!(lines[1].last().unwrap().color, lines[2][0].color);
}

#[cfg(debug_assertions)]
#[gpui::test]
fn strings_use_plain_cells_even_for_sample_names(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    assert!(cx.debug_bounds("enum-badge-0-3").is_none());
    for (i, picker) in [
        (1, "enum-picker-1"),
        (3, "enum-picker-3"),
        (4, "enum-picker-4"),
    ] {
        perform(&view, cx, Inline(0, i));
        assert!(cx.debug_bounds(picker).is_none());
        perform(&view, cx, CellChoices);
        cx.update(|_, cx| assert!(view.read(cx).menu.is_none()));
        perform(&view, cx, Cancel);
    }
    perform(&view, cx, Inline(0, 3));
    cx.simulate_keystrokes("r e v i e w enter");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.edit.is_none());
        assert_eq!(s.tab().data.visible(0, 3), "review");
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn only_driver_enum_members_enable_badges_and_picker(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(
        &view,
        cx,
        Open(
            "".into(),
            "CREATE TABLE levels(level ENUM, status TEXT CHECK(status IN ('paid','pending')));
        INSERT INTO levels VALUES ('Low', 'paid'), (NULL,'pending'), ('unknown','paid');
        SELECT * FROM levels ORDER BY rowid;"
                .into(),
        ),
    );
    perform(&view, cx, RunAll);
    // A SQLite type name or a CHECK constraint is not a native enum.
    assert!(cx.debug_bounds("enum-badge-0-0").is_none());
    assert!(cx.debug_bounds("enum-badge-0-1").is_none());
    perform(&view, cx, Inline(0, 0));
    assert!(cx.debug_bounds("enum-picker-0").is_none());
    perform(&view, cx, Cancel);
    // Simulate catalog metadata from a driver with native enum support.
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            std::sync::Arc::make_mut(&mut s.tab_mut().data).cols[0].enum_values =
                vec!["Low".into(), "HIGH".into(), "NULL".into()];
            cx.notify();
        })
    });
    cx.run_until_parked();
    bounds(cx, "enum-badge-0-0");
    assert!(cx.debug_bounds("enum-badge-1-0").is_none());
    assert!(cx.debug_bounds("enum-badge-2-0").is_none());
    perform(&view, cx, Inline(0, 0));
    click_control(cx, "enum-picker-0");
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert_eq!(
            view.read(cx).edit.as_ref().unwrap().fields[0].value(cx),
            Some("HIGH")
        )
    });
    perform(&view, cx, CellValue(Some("high".into())));
    perform(&view, cx, Submit);
    cx.update(|_, cx| assert!(view.read(cx).edit.as_ref().unwrap().error.is_some()));
    perform(&view, cx, CellValue(Some("HIGH".into())));
    perform(&view, cx, Submit);
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.visible(0, 0), "HIGH"));
}

#[gpui::test]
fn join_edit_and_insert_follow_the_projection_and_database_defaults(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let sql = "CREATE TABLE teams(code INTEGER PRIMARY KEY, label VARCHAR(30));
        CREATE TABLE tasks(task INTEGER PRIMARY KEY, team INTEGER NOT NULL,
        status TEXT DEFAULT 'draft', created_at TEXT DEFAULT 'from db');
        INSERT INTO teams VALUES(1,'One');
        INSERT INTO tasks(team) VALUES(1);
        SELECT a.task, b.label AS title, a.status, a.created_at
        FROM tasks a JOIN teams b ON b.code=a.team ORDER BY a.task;";
    for action in [
        Open("".into(), sql.into()),
        RunAll,
        Inline(0, 1),
        CellValue(Some("Alpha".into())),
        Submit,
        Edit(None, 0),
        CellValue(Some("Beta".into())),
        Submit,
    ] {
        perform(&view, cx, action);
    }
    cx.update(|_, cx| {
        let s = view.read(cx);
        let out = &s.tab().data;
        assert_eq!(out.total, 2);
        assert_eq!(out.visible(0, 1), "Alpha");
        assert_eq!(out.visible(1, 1), "Beta");
        assert_eq!(out.visible(1, 2), "draft");
        assert_eq!(out.visible(1, 3), "from db");
    });
}

#[gpui::test]
fn foreign_key_draft_waits_for_a_table_then_uses_its_primary_key(cx: &mut TestAppContext) {
    use crate::{
        design::Cmd,
        schema::{FK, Prop},
    };
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    for a in [
        Sql("CREATE TABLE lookup(label TEXT, code INTEGER PRIMARY KEY);".into()),
        Switch(1),
        Design(true),
        SchemaEdit(Cmd::Section(FK)),
        SchemaEdit(Cmd::Add),
        SchemaEdit(Cmd::Set(0, Prop::Columns, "customer_id".into())),
    ] {
        perform(&view, cx, a);
    }
    let preview = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            view.read(cx)
                .tab()
                .designer
                .as_ref()
                .unwrap()
                .preview_sql(cx)
        })
    };
    assert!(preview(cx).is_err());
    perform(
        &view,
        cx,
        SchemaEdit(Cmd::Set(0, Prop::References, "lookup".into())),
    );
    assert!(
        preview(cx)
            .unwrap()
            .contains(r#"REFERENCES "lookup" ("code")"#)
    );
}

#[gpui::test]
fn structure_requested_while_first_page_is_pending(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    for (i, cancel) in [(1, false), (2, true)] {
        cx.update(|w, cx| {
            view.update(cx, |s, cx| {
                s.action(Switch(i), w, cx);
                assert!(s.active_busy().is_some());
                if cancel {
                    s.action(Stop, w, cx);
                }
                s.action(Design(true), w, cx);
                assert!(s.tab().designer.is_none());
            })
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let s = view.read(cx);
            assert!(s.busy.is_none());
            assert!(s.tab().structure && s.tab().designer.is_some());
            assert_eq!(s.tab().data.rows.is_empty(), cancel);
        });
    }
}

#[gpui::test]
fn data_view_defers_structure_and_keeps_rows_on_structure_failure(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    let total = cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.tab().designer.is_none());
        assert!(!s.tab().data.rows.is_empty());
        // Simulate a concurrent schema change after the grid was populated.
        s.session()
            .unwrap()
            .db
            .as_ref()
            .unwrap()
            .local()
            .unwrap()
            .execute_batch("ALTER TABLE orders RENAME TO archived_orders")
            .unwrap();
        s.tab().data.total
    });
    perform(&view, cx, Design(true));
    cx.update(|_, cx| {
        let tab = view.read(cx).tab();
        assert!(tab.designer.is_none() && !tab.structure_error.is_empty());
    });
    perform(&view, cx, Design(false));
    cx.update(|_, cx| {
        let tab = view.read(cx).tab();
        assert!(tab.error.is_empty());
        assert_eq!(tab.data.total, total);
        assert!(!tab.data.rows.is_empty());
    });
}

#[gpui::test]
fn opening_structure_defers_rows_and_preserves_drafts(cx: &mut TestAppContext) {
    use crate::design::Cmd;
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let target = Target::new(0, "shop_db");
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.action(Table(target.clone(), "orders".into(), true), w, cx);
            assert!(s.active_busy().is_some());
            assert!(s.tab().data.rows.is_empty());
        })
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.tab().designer.is_some());
        assert!(s.tab().data.source.is_empty());
        assert!(s.tab().data.grid_metadata.is_none());
        assert!(s.session().unwrap().db.is_some());
    });
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.action(SchemaEdit(Cmd::Reload), w, cx);
            assert!(s.busy.is_some() && s.tab().designer.is_none());
        })
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let tab = view.read(cx).tab();
        assert!(tab.designer.is_some());
        assert!(tab.data.grid_metadata.is_none());
        assert!(tab.data.rows.is_empty());
    });
    perform(&view, cx, Design(false));
    let entries = cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(!s.tab().data.rows.is_empty());
        s.session().unwrap().history.len()
    });
    for action in [
        Page(0),
        Design(true),
        SchemaEdit(Cmd::Add),
        Design(false),
        Design(true),
    ] {
        perform(&view, cx, action);
    }
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.session().unwrap().history.len(), entries);
        assert!(s.tab().designer.as_ref().unwrap().dirty(cx));
    });
    perform(
        &view,
        cx,
        Explore(crate::explorer::Cmd::Refresh(
            crate::explorer::Node::Database(target.clone()),
            vec![target],
        )),
    );
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.tab().designer.as_ref().unwrap().dirty(cx));
        assert!(!s.tab().stale);
    });
}

#[gpui::test]
fn switching_during_structure_load_restores_session_and_loads_active_tab(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.action(Table(s.tab().target.clone(), "orders".into(), true), w, cx);
            s.action(Switch(2), w, cx);
        })
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.busy.is_none());
        assert!(s.session().unwrap().db.is_some());
        assert!(s.tabs[1].designer.is_some());
        assert!(s.tabs[1].data.rows.is_empty());
        assert_eq!(s.tab().title, "customers");
        assert!(!s.tab().data.rows.is_empty());
    });
}

#[gpui::test]
fn structure_error_does_not_retry_on_render(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(
        &view,
        cx,
        Table(Target::new(0, "shop_db"), "no_such_table".into(), true),
    );
    for _ in 0..2 {
        perform(&view, cx, Sidebar);
        cx.update(|_, cx| {
            let s = view.read(cx);
            assert!(!s.tab().structure_error.is_empty());
            assert!(s.tab().error.is_empty());
            assert!(s.session().unwrap().db.is_some());
            assert!(s.busy.is_none());
        });
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn inspector_tooltip_tracks_visibility(root: &mut TestAppContext) {
    let clock = root.executor();
    let (view, cx) = root.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    let button = bounds(cx, "inspect-toggle").center();
    for label in ["tooltip-Show Row Inspector", "tooltip-Hide Row Inspector"] {
        cx.simulate_mouse_move(button, None, Modifiers::default());
        cx.run_until_parked();
        clock.advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        bounds(cx, label);
        cx.simulate_mouse_move(point(px(10.), px(10.)), None, Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds(label).is_none());
        click_control(cx, "inspect-toggle");
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn inspector_keeps_grid_at_full_height(root: &mut TestAppContext) {
    let (view, cx) = root.add_window_view(Workspace::with_fixtures);
    cx.simulate_resize(gpui::size(px(1326.), px(802.)));
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    click_control(cx, "inspect-toggle");
    for action in [Log, ExpandLog, Log] {
        perform(&view, cx, action);
        let pane = bounds(cx, "row-inspector");
        assert_eq!(bounds(cx, "header-0").top(), pane.top());
        assert_eq!(bounds(cx, "horizontal-scrollbar").bottom(), pane.bottom());
        assert!(bounds(cx, "row-2").bottom() <= pane.bottom());
    }
    click_control(cx, "inspect-toggle");
    assert!(cx.debug_bounds("row-inspector").is_none());
    bounds(cx, "row-2");
}

#[cfg(debug_assertions)]
#[gpui::test]
fn inspector_and_jump_controls_cross_pages(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    perform(&view, cx, Limit(3));
    right_click(cx, "cell-2-0");
    click_control(cx, "menu-Inspect Row");
    bounds(cx, "row-inspector");
    let click = |cx: &mut VisualTestContext, selector| {
        let pos = bounds(cx, selector).center();
        cx.simulate_click(pos, Modifiers::default());
        cx.run_until_parked();
    };
    click(cx, "inspect-next");
    cx.update(|_, cx| {
        let t = view.read(cx).tab();
        assert_eq!(t.selected, Some((0, 0)));
        assert_eq!(t.data.page.index, 1);
    });
    click(cx, "inspect-copy-0");
    cx.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            view.read(cx).tab().data.visible(0, 0)
        );
    });
    click(cx, "inspect-prev");
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().selected, Some((2, 0))));
    cx.simulate_keystrokes("ctrl-g");
    cx.run_until_parked();
    bounds(cx, "row-jump-input");
    cx.simulate_keystrokes("0 enter");
    cx.run_until_parked();
    bounds(cx, "row-jump-input");
    cx.simulate_keystrokes("ctrl-a 1 1 enter");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let t = view.read(cx).tab();
        assert_eq!(t.data.page.index, 3);
        assert_eq!(t.selected, Some((1, 0)));
        assert_eq!(t.data.page.size, 3);
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("row-inspector").is_none());
}

#[cfg(debug_assertions)]
#[gpui::test]
fn click_filters_and_shift_sort(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(
        &view,
        cx,
        Open(
            "".into(),
            "SELECT 1 AS n, 'x' AS tag UNION ALL SELECT 10, 'z' UNION ALL SELECT 1, NULL".into(),
        ),
    );
    perform(&view, cx, RunAll);
    right_click(cx, "cell-0-0");
    click_control(cx, "menu-Filter by Value");
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.total, 2));
    click_control(cx, "filter-op");
    click_control(cx, "menu-label-Contains");
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.total, 2));
    click_control(cx, "filter-apply");
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.total, 3));
    click_control(cx, "filter-pin");
    right_click(cx, "cell-2-1");
    click_control(cx, "menu-Filter by Value");
    cx.update(|_, cx| {
        let o = &view.read(cx).tab().data;
        assert_eq!(o.total, 1);
        assert_eq!(o.page.filters.len(), 2);
        assert_eq!(o.page.filters[1].op, crate::Op::Null);
    });
    perform(&view, cx, ClearFilter);
    click_control(cx, "header-0");
    let pos = bounds(cx, "header-1").center();
    cx.simulate_click(
        pos,
        Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    cx.run_until_parked();
    cx.update(|_, cx| {
        let o = &view.read(cx).tab().data;
        assert_eq!(o.page.sort, [(0, false), (1, false)]);
        assert_eq!(o.rows[0][1], None);
        assert_eq!(o.visible(1, 1), "x");
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn editor_completion_and_statement_controls(cx: &mut TestAppContext) {
    let clock = cx.executor();
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, NewQuery);
    let text = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| view.read(cx).tab().editor.read(cx).value.clone())
    };
    cx.simulate_keystrokes("s e l");
    cx.run_until_parked();
    clock.advance_clock(std::time::Duration::from_millis(60));
    cx.run_until_parked();
    click_control(cx, "sql-suggestion-0");
    assert_eq!(text(cx), "SELECT");
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(text(cx), "sel");
    cx.simulate_keystrokes("ctrl-shift-z space c o u");
    cx.run_until_parked();
    clock.advance_clock(std::time::Duration::from_millis(60));
    cx.run_until_parked();
    cx.simulate_keystrokes("tab");
    assert_eq!(text(cx), "SELECT COUNT()");
    cx.simulate_keystrokes("1");
    assert_eq!(text(cx), "SELECT COUNT(1)");
    cx.simulate_keystrokes("end space ctrl-space");
    cx.run_until_parked();
    cx.update(|_, cx| assert!(view.read(cx).completion.is_some()));
    cx.simulate_keystrokes("down up escape");
    cx.update(|_, cx| assert!(view.read(cx).completion.is_none()));
    cx.simulate_keystrokes("ctrl-space");
    cx.run_until_parked();
    cx.update(|_, cx| assert!(view.read(cx).completion.is_some()));
    cx.simulate_keystrokes("escape");
    perform(
        &view,
        cx,
        Open("".into(), "SELECT 1;\nSELECT '水;x';\nSELECT 3;".into()),
    );
    cx.simulate_keystrokes("ctrl-home down end cmd-enter");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.tab().data.visible(0, 0), "水;x");
        assert_eq!(s.session().unwrap().history[0].sql, "SELECT '水;x';");
        assert!(s.tab().results.is_empty());
    });
    cx.simulate_keystrokes("ctrl-shift-enter");
    cx.run_until_parked();
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().results.len(), 3));
    click_control(cx, "result-tab-0");
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.visible(0, 0), "1"));
    click_control(cx, "result-tab-1");
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.visible(0, 0), "水;x"));
    click_control(cx, "result-tab-2");
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.tab().data.visible(0, 0), "3");
        assert_eq!(s.session().unwrap().history[0].outcome, "3 results");
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn encrypted_history_is_opt_in_scoped_and_clearable(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.sqlite3");
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    cx.update(|_, cx| {
        view.update(cx, |s, _| {
            s.store = crate::storage::Store::isolated(&path).unwrap().0
        })
    });
    for a in [
        Open("".into(), "SELECT 'private-query';".into()),
        Run,
        History,
    ] {
        perform(&view, cx, a)
    }
    let (p, t) = cx.update(|_, cx| {
        let s = view.read(cx);
        (s.profile().clone(), s.tab().target.clone())
    });
    let read = || {
        crate::storage::Store::isolated(&path)
            .unwrap()
            .0
            .history(&p, &t)
            .unwrap()
    };
    assert!(read().is_none());
    click_control(cx, "history-keep");
    let initial = read().unwrap().1.len();
    assert_eq!(read().unwrap().1[0].sql, "SELECT 'private-query';");
    assert!(
        !std::fs::read(&path)
            .unwrap()
            .windows(13)
            .any(|w| w == b"private-query")
    );
    click_control(cx, "history-toggle-sql");
    click_control(cx, "history-copy");
    cx.update(|_, cx| {
        assert!(
            cx.read_from_clipboard()
                .unwrap()
                .text()
                .unwrap()
                .contains("LIMIT")
        )
    });
    for a in [
        Open("".into(), "SELECT 1; SELECT 2;".into()),
        RunAll,
        History,
    ] {
        perform(&view, cx, a)
    }
    assert_eq!(read().unwrap().1.len(), initial + 1);
    let other = crate::Target::new(t.profile, "other");
    assert!(
        crate::storage::Store::isolated(&path)
            .unwrap()
            .0
            .history(&p, &other)
            .unwrap()
            .is_none()
    );
    perform(&view, cx, Connect(t.profile));
    cx.update(|_, cx| assert!(view.read(cx).session().is_none()));
    perform(&view, cx, Connect(t.profile));
    cx.update(|_, cx| {
        let s = view.read(cx).session().unwrap();
        assert_eq!(s.history.len(), initial + 1);
        assert!(s.history_revision.is_some());
        assert_eq!(s.history[0].outcome, "2 results");
    });
    click_control(cx, "history-delete");
    assert_eq!(read().unwrap().1.len(), initial);
    click_control(cx, "history-clear");
    click_control(cx, "menu-label-Clear all history for this database");
    assert!(read().unwrap().1.is_empty());
    click_control(cx, "history-keep");
    assert!(read().is_none());
}

#[gpui::test]
fn completion_debounces_and_discards_stale_requests(cx: &mut TestAppContext) {
    let clock = cx.executor();
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view,cx,Open("".into(),"WITH sales AS (SELECT total_amount AS amount FROM orders) SELECT * FROM sales s WHERE s".into()));
    cx.simulate_keystrokes("ctrl-end");
    cx.simulate_input(".");
    cx.run_until_parked();
    let advance = |cx: &mut VisualTestContext, ms| {
        clock.advance_clock(std::time::Duration::from_millis(ms));
        cx.run_until_parked();
    };
    advance(cx, 40);
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.completion.is_none());
        assert!(s.completion_task.is_some());
        assert!(s.busy.is_none());
    });
    cx.simulate_input("a");
    cx.run_until_parked();
    advance(cx, 30);
    cx.update(|_, cx| assert!(view.read(cx).completion.is_none()));
    advance(cx, 30);
    cx.update(|_, cx| {
        let s = view.read(cx);
        let c = s
            .completion
            .as_ref()
            .expect("current prefix after debounce");
        assert_eq!(c.items[0].insert, "amount");
        assert_eq!(&s.tab().editor.read(cx).value[c.range.clone()], "a");
    });
    cx.simulate_keystrokes("m escape");
    advance(cx, 100);
    cx.update(|_, cx| assert!(view.read(cx).completion.is_none()));
    cx.simulate_keystrokes("o");
    perform(&view, cx, NewQuery);
    advance(cx, 100);
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.completion.is_none() && s.completion_task.is_none());
        assert!(s.tab().editor.read(cx).value.is_empty());
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn temporal_editor_changes_draft_before_save(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    cx.simulate_resize(gpui::size(px(800.), px(510.)));
    cx.run_until_parked();
    perform(&view, cx, Inline(0, 5));
    perform(&view, cx, CellValue(Some("2024-01-31 12:59:35.020".into())));
    let current = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            view.read(cx).edit.as_ref().unwrap().fields[5]
                .value(cx)
                .map(str::to_owned)
        })
    };
    let old = current(cx).unwrap();
    let pick = bounds(cx, "temporal-picker");
    assert!(pick.size.height > px(200.));
    assert!(pick.bottom() <= px(510.) && pick.right() <= px(800.));
    assert!(!pick.contains(&bounds(cx, "cell-0-5").center()));
    click_control(cx, "month-chevron-right");
    assert_eq!(current(cx).as_deref(), Some(old.as_str()));
    let day = bounds(cx, "day-2024-02-29").center();
    cx.simulate_mouse_move(day, None, Modifiers::default());
    cx.run_until_parked();
    let hover = cx.update(|_, cx| view.read(cx).theme.hover);
    assert!(painted_at(cx, day, hover));
    click_control(cx, "day-2024-02-29");
    assert_eq!(current(cx).unwrap(), format!("2024-02-29{}", &old[10..]));
    click_control(cx, "clock-1-chevron-up");
    let edited = current(cx).unwrap();
    assert_eq!(edited, "2024-02-29 12:00:35.020");
    cx.simulate_keystrokes("ctrl-z");
    cx.run_until_parked();
    assert_eq!(&current(cx).unwrap()[10..], &old[10..]);
    cx.simulate_keystrokes("ctrl-shift-z");
    cx.run_until_parked();
    click_control(cx, "temporal-save");
    cx.update(|_, cx| {
        assert!(view.read(cx).edit.is_none());
        assert_eq!(view.read(cx).tab().data.visible(0, 5), edited);
    });
    perform(&view, cx, Inline(0, 5));
    perform(&view, cx, CellValue(Some("infinity".into())));
    bounds(cx, "temporal-manual");
    assert_eq!(current(cx).as_deref(), Some("infinity"));
    perform(&view, cx, CellValue(Some("2025-02-29 10:00:00".into())));
    perform(&view, cx, Submit);
    bounds(cx, "cell-error");
    perform(&view, cx, CellValue(None));
    assert_eq!(current(cx), None);
    perform(&view, cx, Cancel);
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.visible(0, 5), edited));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn multiline_grid_preserves_breaks_and_row_height(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    perform(&view, cx, Dense);
    let text = "第一行🙂\r\n\r\nsecond line\n第三行\rlast\n";
    assert_eq!(
        crate::grid::cell_preview(text.into()),
        "第一行🙂 ↵  ↵ second line ↵ 第三行 ↵ last ↵ "
    );
    let row = bounds(cx, "row-0");
    perform(&view, cx, Inline(0, 4));
    cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.into())));
    cx.simulate_keystrokes("ctrl-v");
    cx.run_until_parked();
    assert_eq!(bounds(cx, "row-0"), row);
    assert!(bounds(cx, "multiline-editor").size.height > px(140.));
    cx.simulate_keystrokes("ctrl-a ctrl-c");
    cx.update(|_, cx| assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), text));
    click_control(cx, "multiline-save");
    cx.update(|_, cx| {
        assert!(view.read(cx).edit.is_none());
        assert_eq!(view.read(cx).tab().data.visible(0, 4), text);
    });
    assert_eq!(bounds(cx, "row-0").size.height, row.size.height);
    perform(&view, cx, Inline(0, 4));
    bounds(cx, "multiline-editor");
    cx.simulate_keystrokes("ctrl-home end shift-enter x");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let edit = view.read(cx).edit.as_ref().unwrap();
        assert_eq!(
            edit.fields[4].value(cx),
            Some("第一行🙂\nx\r\n\r\nsecond line\n第三行\rlast\n")
        );
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.visible(0, 4), text));
    perform(&view, cx, Inline(0, 3));
    cx.simulate_keystrokes("a shift-enter b");
    cx.run_until_parked();
    bounds(cx, "multiline-editor");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.visible(0, 3), "a\nb"));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn temporal_controls_follow_column_types_in_query_results(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let sql = "CREATE TABLE appointments(day DATE, starts TIME, notes TEXT);
        INSERT INTO appointments VALUES ('2024-02-20', '23:59:00.100', '2024-02-29');
        SELECT * FROM appointments;";
    perform(&view, cx, Open("".into(), sql.into()));
    perform(&view, cx, RunAll);
    perform(&view, cx, Inline(0, 0));
    assert!(cx.debug_bounds("clock-0-chevron-up").is_none());
    click_control(cx, "day-2024-02-29");
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    assert!(cx.debug_bounds("month-chevron-right").is_none());
    click_control(cx, "clock-2-chevron-down");
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    assert!(cx.debug_bounds("temporal-picker").is_none());
    perform(&view, cx, Submit);
    cx.update(|_, cx| {
        let data = &view.read(cx).tab().data;
        assert_eq!(data.visible(0, 0), "2024-02-29");
        assert_eq!(data.visible(0, 1), "23:59:59.100");
        assert_eq!(data.visible(0, 2), "2024-02-29");
    });
}

#[cfg(debug_assertions)]
fn dialog_opacity(cx: &mut VisualTestContext) -> f32 {
    cx.update(|w, _| {
        let mask = gpui::Hsla::from(gpui::rgba(0x0a112356));
        w.painted_quads()
            .iter()
            .filter_map(|q| q.background.as_solid())
            .find(|c| c.h == mask.h && c.s == mask.s && c.l == mask.l)
            .map(|c| c.a / mask.a)
            .expect("missing dialog backdrop")
    })
}

#[cfg(debug_assertions)]
#[gpui::test]
fn dialog_submit_during_fade_in_and_rapid_reopen(root: &mut TestAppContext) {
    use std::time::Duration;
    let clock = root.executor();
    let (view, cx) = root.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Preferences);
    clock.advance_clock(Duration::from_millis(65));
    cx.run_until_parked();
    let opening = dialog_opacity(cx);
    assert!(
        (0.77..0.95).contains(&opening),
        "midpoint opening opacity {opening}"
    );
    click_control(cx, "prefs-done");
    cx.update(|_, cx| assert!(view.read(cx).dialog.is_none()));
    assert!((dialog_opacity(cx) - opening).abs() < 0.01);
    clock.advance_clock(Duration::from_millis(50));
    cx.run_until_parked();
    assert!(dialog_opacity(cx) < opening);
    click_control(cx, "quick-open");
    clock.advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert!(matches!(
            view.read(cx).dialog.as_ref().unwrap().kind,
            crate::Form::Finder(_)
        ))
    });
    assert!(cx.debug_bounds("prefs-done").is_none());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    bounds(cx, "dialog-frame");
    clock.advance_clock(Duration::from_millis(140));
    cx.run_until_parked();
    assert!(cx.debug_bounds("dialog-frame").is_none());
}

#[cfg(debug_assertions)]
#[gpui::test]
fn dialog_animation_finishes_and_respects_reduced_motion(cx: &mut TestAppContext) {
    use std::time::Duration;
    let clock = cx.executor();
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let notifications = std::rc::Rc::new(std::cell::Cell::new(0));
    let _observer = cx.update(|_, cx| {
        let counter = notifications.clone();
        cx.observe(&view, move |_, _| counter.set(counter.get() + 1))
    });
    for reduced in [false, true] {
        cx.update(|_, cx| cx.set_reduce_motion(reduced));
        perform(&view, cx, Preferences);
        let frame = bounds(cx, "dialog-frame");
        let start = notifications.get();
        for _ in 0..8 {
            clock.advance_clock(Duration::from_millis(25));
            cx.run_until_parked();
        }
        assert_eq!(frame, bounds(cx, "dialog-frame"));
        let frames = notifications.get() - start;
        if reduced {
            assert_eq!(frames, 0);
        } else {
            assert!((1..=6).contains(&frames), "{frames}");
        }
        let settled = notifications.get();
        clock.advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(notifications.get(), settled);
        let tab = bounds(cx, "pref-1").center();
        cx.simulate_mouse_move(tab, None, Modifiers::default());
        cx.run_until_parked();
        let theme = cx.update(|_, cx| view.read(cx).theme);
        assert!(painted_at(cx, tab, theme.ink.opacity(0.055)));
        perform(&view, cx, Cancel);
        cx.update(|_, cx| assert!(view.read(cx).dialog.is_none()));
        if !reduced {
            assert_eq!(bounds(cx, "dialog-frame"), frame);
            clock.advance_clock(Duration::from_millis(65));
            cx.run_until_parked();
            let alpha = dialog_opacity(cx);
            assert!(
                (0.70..0.90).contains(&alpha),
                "midpoint fade opacity {alpha}"
            );
            clock.advance_clock(Duration::from_millis(70));
            cx.run_until_parked();
        }
        assert!(cx.debug_bounds("dialog-frame").is_none());
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn busy_indicator_does_not_request_workspace_frames(cx: &mut TestAppContext) {
    let clock = cx.executor();
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.busy = Some(crate::Busy {
                operation: crate::Operation::Query(s.tab().id),
                cancel: Default::default(),
            });
            cx.notify();
        })
    });
    cx.run_until_parked();
    bounds(cx, "busy-indicator");
    let _observe =
        cx.update(|_, cx| cx.observe(&view, |_, _| panic!("spinner invalidated workspace")));
    for _ in 0..10 {
        clock.advance_clock(std::time::Duration::from_millis(34));
        cx.run_until_parked();
        cx.update(|w, cx| assert_eq!(w.simulate_next_frame(cx), 0));
    }
    drop(_observe);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.busy = None;
            cx.notify();
        })
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("busy-indicator").is_none());
}

#[gpui::test]
fn duplicate_preview_reuses_columns_across_redraws(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let target = Target::new(0, "shop_db");
    perform(&view, cx, DuplicateTable(target.clone(), "orders".into()));
    // Simulate the connection being on loan to a worker during subsequent renders.
    let _connection = cx.update(|_, cx| {
        view.update(cx, |s, _| {
            s.sessions.get_mut(&target).unwrap().db.take().unwrap()
        })
    });
    for include_rows in [false, true] {
        perform(&view, cx, OptionToggle);
        cx.update(|_, cx| {
            let s = view.read(cx);
            let d = s.dialog.as_ref().unwrap();
            let crate::Form::DuplicateTable(t, old, Some(source)) = &d.kind else {
                panic!("expected loaded columns");
            };
            let sql = s
                .duplicate_sql(t, old, source, d.val(0, cx), d.option)
                .unwrap();
            assert!(sql.contains("orders_copy"));
            assert_eq!(sql.contains("INSERT INTO"), include_rows);
        });
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn horizontal_scrollbar_tracks_wheel_drag_and_resize(cx: &mut TestAppContext) {
    use gpui::{MouseButton::Left, ScrollDelta, ScrollEvent};
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    cx.simulate_resize(gpui::size(px(800.), px(780.)));
    cx.run_until_parked();
    let mods = Modifiers::default();
    for tab in [0, 1] {
        perform(&view, cx, Switch(tab));
        let rail = bounds(cx, "horizontal-scrollbar");
        assert_eq!(bounds(cx, "grid-scrollbar").bottom(), rail.top());
        let handle = cx.update(|_, cx| view.read(cx).tab().horizontal.clone());
        assert_eq!(handle.bounds().size.width, rail.size.width);
        assert_eq!(handle.bounds().bottom(), rail.bottom());
        let left = point(rail.left() + px(4.), rail.center().y);
        let right = point(rail.right() - px(4.), rail.center().y);
        let theme = cx.update(|_, cx| view.read(cx).theme);
        let thumb = gpui::rgba(0x8891a576);
        let vertical = bounds(cx, "grid-scrollbar");
        assert!(painted_at(
            cx,
            point(vertical.center().x, vertical.top() + px(4.)),
            thumb
        ));
        assert!(painted_at(cx, left, thumb));
        assert!(!painted_at(cx, right, thumb));
        assert!(!painted_at(cx, right, theme.head));
        cx.simulate_mouse_move(right, None, mods);
        cx.run_until_parked();
        assert!(!painted_at(cx, right, theme.hover));
        assert!(painted_at(cx, left, thumb));
        let position = bounds(cx, "cell-0-1").center();
        cx.simulate_mouse_move(position, None, mods);
        cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(-70.), px(0.))),
            ..Default::default()
        });
        cx.run_until_parked();
        assert!(handle.offset().x < px(0.));
        assert!(!painted_at(cx, left, thumb));
        cx.simulate_click(left, mods);
        cx.run_until_parked();
        assert_eq!(handle.offset().x, px(0.));
        cx.simulate_mouse_down(left, Left, mods);
        cx.run_until_parked();
        assert!(painted_at(cx, left, thumb));
        assert_eq!(handle.offset().x, px(0.));
        cx.simulate_mouse_move(right, Some(Left), mods);
        cx.simulate_mouse_up(right, Left, mods);
        cx.run_until_parked();
        assert_eq!(handle.offset().x, -handle.max_offset().x);
        assert!(painted_at(cx, right, thumb));
        assert_eq!(bounds(cx, "header-5").right(), rail.right());
        let rows = cx.update(|_, cx| view.read(cx).tab().scroll.0.borrow().base_handle.clone());
        assert_eq!(rows.offset().y, px(0.));
        assert_eq!(bounds(cx, "cell-0-5").right(), rail.right());
        cx.simulate_mouse_move(position, None, mods);
        for dy in [-70., 70.] {
            cx.simulate_event(ScrollEvent {
                position,
                delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
                ..Default::default()
            });
            cx.run_until_parked();
            assert_eq!(handle.offset().x, -handle.max_offset().x);
            assert_eq!(rows.offset().y, px(dy.min(0.)));
        }
        cx.simulate_mouse_move(right, None, mods);
        cx.simulate_event(ScrollEvent {
            position: right,
            delta: ScrollDelta::Pixels(point(px(0.), px(40.))),
            ..Default::default()
        });
        cx.run_until_parked();
        assert_eq!(handle.offset().x, -handle.max_offset().x + px(40.));
        assert_eq!(rows.offset().y, px(0.));
    }
    cx.simulate_resize(gpui::size(px(1600.), px(780.)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("horizontal-scrollbar").is_none());
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().horizontal.offset().x, px(0.)));
    cx.simulate_resize(gpui::size(px(1240.), px(780.)));
    cx.run_until_parked();
    perform(&view, cx, InspectRow);
    assert_eq!(
        bounds(cx, "horizontal-scrollbar").right(),
        bounds(cx, "row-inspector").left()
    );
    perform(&view, cx, InspectRow);
    assert!(cx.debug_bounds("horizontal-scrollbar").is_none());
}

#[cfg(debug_assertions)]
#[gpui::test]
fn horizontal_scrollbar_overlays_the_last_row_without_selecting_it(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.simulate_resize(gpui::size(px(800.), px(780.)));
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    perform(&view, cx, Limit(100));
    for _ in 0..2 {
        let vertical = bounds(cx, "grid-scrollbar");
        let horizontal = bounds(cx, "horizontal-scrollbar");
        cx.simulate_click(
            point(vertical.center().x, vertical.bottom() - px(1.)),
            Modifiers::default(),
        );
        cx.run_until_parked();
        let last = bounds(cx, "row-99");
        assert_eq!(last.bottom(), horizontal.bottom());
        assert!(last.contains(&horizontal.center()));
        let selected = cx.update(|_, cx| view.read(cx).tab().selected);
        cx.simulate_click(
            point(horizontal.right() - px(2.), horizontal.center().y),
            Modifiers::default(),
        );
        cx.run_until_parked();
        cx.update(|_, cx| {
            let t = view.read(cx).tab();
            assert_eq!(t.selected, selected);
            assert_eq!(t.horizontal.offset().x, -t.horizontal.max_offset().x);
        });
        assert_eq!(bounds(cx, "row-99").bottom(), last.bottom());
        perform(&view, cx, Dense);
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn horizontal_scrollbar_in_structure_and_history(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    cx.simulate_resize(gpui::size(px(780.), px(720.)));
    perform(&view, cx, Switch(1));
    for (action, row, table) in [
        (Design(true), "design-row-0", "design-grid"),
        (History, "history-row-0", "history-table"),
    ] {
        perform(&view, cx, action);
        let rail = bounds(cx, "horizontal-scrollbar");
        let before = bounds(cx, row);
        assert_eq!(bounds(cx, table).bottom(), rail.bottom());
        assert!(before.right() > rail.right());
        cx.simulate_click(
            point(rail.right() - px(1.), rail.center().y),
            Modifiers::default(),
        );
        cx.run_until_parked();
        let after = bounds(cx, row);
        assert_eq!(after.right(), rail.right());
        assert_eq!(after.top(), before.top());
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn filter_drafts_wait_for_submission_across_pauses_tabs_and_results(cx: &mut TestAppContext) {
    use std::time::Duration;
    let clock = cx.executor();
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(
        &view,
        cx,
        Open(
            "".into(),
            "SELECT 10; SELECT 1 AS n UNION ALL SELECT 12 UNION ALL SELECT 123".into(),
        ),
    );
    perform(&view, cx, RunAll);
    let count = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| view.read(cx).session().unwrap().history.len())
    };
    let start = count(cx);
    perform(&view, cx, Filter(Some(0)));
    for key in ["1", "2", "3", "backspace"] {
        cx.simulate_keystrokes(key);
        clock.advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(count(cx), start);
    }
    for action in [
        SetOperator(crate::Op::Equals),
        SelectResult(0),
        SelectResult(1),
        Switch(0),
        Switch(3),
    ] {
        perform(&view, cx, action);
        assert_eq!(count(cx), start);
    }
    cx.update(|_, cx| {
        let tab = view.read(cx).tab();
        assert!(tab.data.page.filters.is_empty());
        assert_eq!(tab.filter.as_ref().unwrap().input.read(cx).value, "12");
    });
    click_control(cx, "filter-apply");
    assert_eq!(count(cx), start + 1);
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.total, 1));
    click_control(cx, "filter-input");
    cx.simulate_keystrokes("enter enter");
    cx.run_until_parked();
    assert_eq!(count(cx), start + 1);
    cx.simulate_keystrokes("ctrl-a 1");
    clock.advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(count(cx), start + 1);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(count(cx), start + 2);
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.visible(0, 0), "1"));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn filter_or_and_precedence_matches_local_and_sql_results(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    cx.simulate_resize(gpui::size(px(800.), px(760.)));
    for sql in [
        "SELECT 1 AS n, NULL AS tag UNION ALL SELECT 2,'b' UNION ALL SELECT 2,'c' UNION ALL SELECT 3,'c'",
        "CREATE TABLE mixed(n INTEGER, tag TEXT); INSERT INTO mixed VALUES (1,NULL),(2,'b'),(2,'c'),(3,'c') RETURNING n,tag",
    ] {
        perform(&view, cx, Open("".into(), sql.into()));
        perform(&view, cx, RunAll);
        perform(&view, cx, Filter(Some(0)));
        cx.simulate_keystrokes("1");
        cx.run_until_parked();
        click_control(cx, "filter-or");
        cx.simulate_keystrokes("2");
        cx.run_until_parked();
        click_control(cx, "filter-pin");
        perform(&view, cx, FilterField(Some(1)));
        cx.simulate_keystrokes("c");
        cx.run_until_parked();
        assert!(bounds(cx, "filter-input").size.width > px(50.));
        cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.total, 4));
        click_control(cx, "filter-apply");
        cx.update(|_, cx| {
            let data = &view.read(cx).tab().data;
            assert_eq!(data.total, 2, "{}", data.executed);
            assert_eq!(data.rows[0][1], None);
            assert_eq!(data.visible(1, 0), "2");
            assert_eq!(data.visible(1, 1), "c");
            assert_eq!(data.page.filters[1].join, crate::FilterJoin::Or);
            assert_eq!(data.page.filters[2].join, crate::FilterJoin::And);
        });
        click_control(cx, "filter-join-1");
        cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.total, 2));
        click_control(cx, "filter-apply");
        cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.total, 0));
        click_control(cx, "filter-chip-0");
        click_control(cx, "filter-join-1");
        cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.total, 0));
        click_control(cx, "filter-apply");
        cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.total, 3));
    }
}

#[gpui::test]
fn filter_response_and_paging_never_submit_newer_text(cx: &mut TestAppContext) {
    let clock = cx.executor();
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    perform(&view, cx, Limit(10));
    let start = cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            let count = s.session().unwrap().history.len();
            s.action(FilterValue(3, "paid".into()), w, cx);
            assert!(s.active_busy().is_some());
            s.tab()
                .filter
                .as_ref()
                .unwrap()
                .input
                .update(cx, |field, cx| field.set("unsubmitted".into(), cx));
            count
        })
    });
    cx.run_until_parked();
    clock.advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    for index in 0..2 {
        if index != 0 {
            perform(&view, cx, Page(index));
        }
        cx.update(|_, cx| {
            let s = view.read(cx);
            let t = s.tab();
            assert_eq!(s.session().unwrap().history.len(), start + index + 1);
            assert_eq!(t.data.page.index, index);
            assert_eq!(t.data.page.filters[0].value, "paid");
            assert_eq!(
                t.filter.as_ref().unwrap().input.read(cx).value,
                "unsubmitted"
            );
        });
    }
    perform(&view, cx, ApplyFilter);
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.session().unwrap().history.len(), start + 3);
        assert_eq!(s.tab().data.page.index, 0);
        assert_eq!(s.tab().data.total, 0);
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn structure_inline_mixed_index_order(cx: &mut TestAppContext) {
    use crate::design::Cmd;
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.simulate_resize(gpui::size(px(1350.), px(780.)));
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    perform(&view, cx, Design(true));
    click_control(cx, "schema-tab-1");
    let verify = |cx: &mut VisualTestContext, expected: &str| {
        cx.update(|_, cx| {
            let sql = view
                .read(cx)
                .tab()
                .designer
                .as_ref()
                .unwrap()
                .preview_sql(cx)
                .unwrap();
            assert!(sql.contains(expected), "{sql}");
        });
    };
    click_control(cx, "design-0-Columns");
    click_control(cx, "menu-label-status");
    click_control(cx, "index-order-status-DESC");
    click_control(cx, "menu-label-id");
    verify(cx, r#"("created_at" ASC, "status" DESC, "id" ASC)"#);
    click_control(cx, "menu-label-created_at");
    verify(cx, r#"("status" DESC, "id" ASC)"#);
    cx.simulate_keystrokes("escape");
    click_control(cx, "design-0-Order");
    click_control(cx, "index-order-id-DESC");
    verify(cx, r#"("status" DESC, "id" DESC)"#);
    cx.simulate_keystrokes("left");
    verify(cx, r#"("status" DESC, "id" ASC)"#);
    cx.simulate_keystrokes("escape");
    perform(&view, cx, SchemaEdit(Cmd::Apply));
    perform(&view, cx, SchemaEdit(Cmd::Apply));
    click_control(cx, "schema-tab-1");
    click_control(cx, "design-0-Order");
    let dirty = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| view.read(cx).tab().designer.as_ref().unwrap().dirty(cx))
    };
    assert!(!dirty(cx));
    let selected = cx.update(|_, cx| view.read(cx).theme.selected);
    for name in ["index-order-status-DESC", "index-order-id-ASC"] {
        let p = bounds(cx, name).center();
        assert!(painted_at(cx, p, selected));
    }
    click_control(cx, "index-order-id-DESC");
    assert!(dirty(cx));
    click_control(cx, "index-order-id-ASC");
    assert!(!dirty(cx));
    click_control(cx, "menu-label-ASC");
    verify(cx, r#"("status" ASC, "id" ASC)"#);
}

#[cfg(debug_assertions)]
#[gpui::test]
fn structure_inline_indexes_and_unsaved_rows(cx: &mut TestAppContext) {
    use crate::design::Cmd;
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.simulate_resize(gpui::size(px(1350.), px(780.)));
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    perform(&view, cx, Design(true));
    click_control(cx, "schema-tab-1");
    let yellow = |cx: &mut VisualTestContext, name| {
        let rect = bounds(cx, name);
        let theme = cx.update(|_, cx| view.read(cx).theme);
        if name.starts_with("design-row-") {
            let bottom = point(rect.center().x, rect.bottom() - px(0.5));
            assert!(painted_at(cx, bottom, theme.grid));
        }
        let tint = gpui::rgb(if theme.dark { 0x514420 } else { 0xfff2b3 });
        painted_at(cx, rect.center(), tint)
    };
    assert!(!yellow(cx, "design-row-0"));
    let cell = bounds(cx, "design-0-Columns");
    click_control(cx, "design-0-Columns");
    assert!(bounds(cx, "menu-label-status").top() >= cell.bottom());
    click_control(cx, "menu-label-status");
    bounds(cx, "key-position-1");
    click_control(cx, "menu-label-id");
    bounds(cx, "key-position-2");
    cx.simulate_keystrokes("escape");
    click_control(cx, "design-0-Order");
    click_control(cx, "menu-label-DESC");
    assert!(yellow(cx, "design-row-0"));
    assert!(yellow(cx, "design-count-1"));
    assert!(!yellow(cx, "design-row-1"));
    cx.update(|_, cx| {
        let sql = view
            .read(cx)
            .tab()
            .designer
            .as_ref()
            .unwrap()
            .preview_sql(cx)
            .unwrap();
        assert!(sql.contains(r#""status" DESC, "id" DESC"#), "{sql}");
    });
    perform(&view, cx, ToggleTheme);
    assert!(yellow(cx, "design-row-0"));
    perform(&view, cx, SchemaEdit(Cmd::Remove));
    assert!(!yellow(cx, "design-row-0"));
    assert!(yellow(cx, "design-count-1"));
    perform(&view, cx, SchemaEdit(Cmd::Discard));
    assert!(!yellow(cx, "design-count-1"));
    click_control(cx, "schema-tab-3");
    perform(&view, cx, SchemaEdit(Cmd::Add));
    assert!(yellow(cx, "design-row-0"));
    click_control(cx, "design-0-Columns");
    click_control(cx, "menu-label-id");
    cx.simulate_keystrokes("escape");
    perform(&view, cx, SchemaEdit(Cmd::Apply));
    perform(&view, cx, SchemaEdit(Cmd::Apply));
    click_control(cx, "schema-tab-3");
    assert!(!yellow(cx, "design-row-0"));
    assert!(!yellow(cx, "design-count-3"));
    click_control(cx, "schema-tab-0");
    perform(&view, cx, SchemaEdit(Cmd::Required(2)));
    assert!(yellow(cx, "design-row-2"));
    perform(&view, cx, SchemaEdit(Cmd::Required(2)));
    assert!(!yellow(cx, "design-row-2"));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn structure_inline_foreign_keys_and_triggers(cx: &mut TestAppContext) {
    use crate::design::Cmd;
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.simulate_resize(gpui::size(px(1450.), px(800.)));
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    perform(&view, cx, Design(true));
    click_control(cx, "schema-tab-2");
    perform(&view, cx, SchemaEdit(Cmd::Add));
    for control in [
        "pair-0-Columns-0",
        "menu-label-customer_id",
        "design-0-References",
        "menu-label-customers",
        "pair-0-0-plus",
        "pair-0-Columns-1",
        "menu-label-status",
        "pair-0-RefColumns-1",
        "menu-label-city",
        "design-0-OnDelete",
        "menu-label-CASCADE",
    ] {
        click_control(cx, control);
    }
    let preview = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            view.read(cx)
                .tab()
                .designer
                .as_ref()
                .unwrap()
                .preview_sql(cx)
                .unwrap()
        })
    };
    let sql = preview(cx);
    assert!(
        sql.contains(r#"("customer_id", "status") REFERENCES "customers" ("id", "city")"#),
        "{sql}"
    );
    assert!(sql.contains("ON DELETE CASCADE"));
    click_control(cx, "pair-0-1-x");
    assert!(cx.debug_bounds("pair-0-Columns-1").is_none());
    click_control(cx, "schema-tab-4");
    perform(&view, cx, SchemaEdit(Cmd::Add));
    for control in [
        "design-0-Timing",
        "menu-label-BEFORE",
        "design-0-Event",
        "menu-label-UPDATE",
        "design-0-Body",
    ] {
        click_control(cx, control);
    }
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("SELECT 123;");
    let sql = preview(cx);
    assert!(
        sql.contains("BEFORE UPDATE") && sql.contains("SELECT 123;"),
        "{sql}"
    );
}

#[cfg(debug_assertions)]
#[gpui::test]
fn structure_inline_postgres_index_method(cx: &mut TestAppContext) {
    use crate::design::Cmd;
    let (view, cx) = cx.add_window_view(|w, cx| {
        let mut settings = crate::fixtures::settings();
        settings.profiles[0].kind = "PostgreSQL".into();
        Workspace::from_store((Default::default(), settings), w, cx)
    });
    cx.simulate_resize(gpui::size(px(1300.), px(760.)));
    cx.run_until_parked();
    perform(&view, cx, NewTable);
    cx.simulate_input("example");
    click_control(cx, "schema-tab-1");
    perform(&view, cx, SchemaEdit(Cmd::Add));
    click_control(cx, "design-0-Columns");
    click_control(cx, "menu-label-id");
    cx.simulate_keystrokes("escape");
    click_control(cx, "design-0-Method");
    click_control(cx, "menu-label-HASH");
    click_control(cx, "design-0-Order");
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.menu.is_none());
        let sql = s.tab().designer.as_ref().unwrap().preview_sql(cx).unwrap();
        assert!(sql.contains(r#"USING HASH ("id")"#), "{sql}");
    });
    click_control(cx, "schema-tab-3");
    perform(&view, cx, SchemaEdit(Cmd::Add));
    click_control(cx, "design-0-Method");
    cx.update(|_, cx| assert!(view.read(cx).menu.is_none()));
}

#[cfg(debug_assertions)]
fn check_assistant_input(cx: &mut VisualTestContext, action: &'static str) {
    let panel = bounds(cx, "assistant-panel");
    let prompt = bounds(cx, "assistant-prompt");
    let input = bounds(cx, "assistant-input");
    let button = bounds(cx, action);
    assert!(bounds(cx, "assistant-close").top() - panel.top() <= px(8.));
    assert!((px(8.)..=px(12.)).contains(&(panel.bottom() - prompt.bottom())));
    assert!(input.size.height >= px(86.) && input.right() < button.left());
    assert!((px(6.)..=px(9.)).contains(&(prompt.bottom() - button.bottom())));
    assert!((px(6.)..=px(9.)).contains(&(prompt.right() - button.right())));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn query_assistant_setup_and_focus(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    cx.simulate_resize(gpui::size(px(800.), px(510.)));
    cx.run_until_parked();
    click_control(cx, "query-ai");
    let panel = bounds(cx, "assistant-panel");
    assert!(panel.top() > bounds(cx, "query-ai").bottom() && panel.right() <= px(800.));
    click_control(cx, "assistant-setup");
    bounds(cx, "ai-enabled");
    click_control(cx, "prefs-close");
    click_control(cx, "assistant-close");
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.settings.ai.enabled = true;
            cx.notify();
        })
    });
    click_control(cx, "query-ai");
    check_assistant_input(cx, "assistant-send");
    cx.simulate_input("第一行");
    cx.simulate_keystrokes("shift-enter");
    cx.simulate_input("第二行");
    cx.simulate_keystrokes("escape");
    assert!(cx.debug_bounds("assistant-panel").is_none());
    cx.update(|w, cx| {
        let f = view.read(cx).tab().editor.read(cx);
        assert!(f.focus.is_focused(w));
        assert_eq!(f.value, crate::fixtures::RECENT.trim());
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn query_assistant_edits_the_scoped_sql_without_executing(cx: &mut TestAppContext) {
    // The real HTTP transport wakes the test dispatcher from a Tokio worker.
    cx.executor().allow_parking();
    use serde_json::{Value, json};
    use std::{
        io::{BufRead, BufReader, Read, Write},
        time::{Duration, Instant},
    };
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let endpoint = format!("http://{}/v1/", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let call = |id: &str, name: &str, args: Value| json!({"id":id,"type":"function","function":{"name":name,"arguments":args.to_string()}});
        let mut history = Vec::new();
        for message in [
            json!({"role":"assistant","content":null,"tool_calls":[call("a","get_query",json!({})),call("b","list_tables",json!({"search":"orders"}))]}),
            json!({"role":"assistant","content":null,"tool_calls":[call("c","describe_table",json!({"name":"orders"})),call("d","execute_sql",json!({"sql":"DELETE FROM orders"}))]}),
            json!({"role":"assistant","content":null,"tool_calls":[call("edit","edit_query",json!({"summary":"Corrected column.", "sql":"SELECT total_amount FROM orders"}))]}),
            json!({"role":"assistant","content":null,"tool_calls":[call("limit","edit_query",json!({"summary":"只返回前五笔订单的金额。","sql":"SELECT total_amount FROM orders LIMIT 5;"}))]}),
            json!({"role":"assistant","content":"Which column?"}),
            json!({"role":"assistant","content":null,"tool_calls":[call("fragment","edit_query",json!({"summary":"改用订单编号。","sql":"order_id"}))]}),
            json!({"role":"assistant","content":null,"tool_calls":[call("conflict","edit_query",json!({"summary":"Changed.","sql":"SELECT 0;"}))]}),
            json!({"role":"assistant","content":null,"tool_calls":[call("new","edit_query",json!({"summary":"List orders.","sql":"SELECT * FROM orders;"}))]}),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut input = BufReader::new(&socket);
            let headers = input
                .by_ref()
                .lines()
                .map(|l| l.unwrap())
                .take_while(|l| !l.is_empty())
                .collect::<Vec<_>>();
            assert_eq!(headers[0], "POST /v1/chat/completions HTTP/1.1");
            assert!(
                headers
                    .iter()
                    .any(|line| line.eq_ignore_ascii_case("authorization: Bearer mock-key"))
            );
            let len = headers
                .iter()
                .find_map(|h| {
                    h.to_lowercase()
                        .strip_prefix("content-length: ")?
                        .parse::<usize>()
                        .ok()
                })
                .unwrap();
            let mut bytes = vec![0; len];
            input.read_exact(&mut bytes).unwrap();
            history.push(serde_json::from_slice::<Value>(&bytes).unwrap());
            let body = json!({"choices":[{"message":message}]}).to_string();
            write!(socket, "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        }
        history
    });
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.simulate_resize(gpui::size(px(800.), px(510.)));
    cx.run_until_parked();
    let original = "SELECT oops FROM orders;\nSELECT 'other-private-statement';";
    let (editor, count) = cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.settings.ai = crate::ai::Config {
                enabled: true,
                endpoint,
                key: "mock-key".into(),
                model: "demo".into(),
            };
            let t = s.tab_mut();
            t.editor.update(cx, |f, cx| f.set(original.into(), cx));
            t.error = "no such column: oops".into();
            t.error_sql = "SELECT oops FROM orders;".into();
            (t.editor.clone(), s.session().unwrap().history.len())
        })
    });
    let wait_for_reply = |cx: &mut VisualTestContext| {
        let start = Instant::now();
        while cx.debug_bounds("assistant-stop").is_some() {
            assert!(start.elapsed() < Duration::from_secs(8));
            std::thread::sleep(Duration::from_millis(5));
            cx.run_until_parked();
        }
    };
    click_control(cx, "query-ai");
    cx.simulate_input("Fix the error");
    cx.simulate_keystrokes("enter");
    wait_for_reply(cx);
    bounds(cx, "assistant-summary");
    assert!(cx.debug_bounds("assistant-panel").is_none());
    let corrected = "SELECT total_amount FROM orders;\nSELECT 'other-private-statement';";
    cx.update(|w, cx| {
        assert_eq!(editor.read(cx).value, corrected);
        assert!(editor.read(cx).focus.is_focused(w));
        assert_eq!(view.read(cx).session().unwrap().history.len(), count);
    });
    click_control(cx, "assistant-follow-up");
    check_assistant_input(cx, "assistant-send");
    cx.simulate_input("只取五条");
    click_control(cx, "assistant-send");
    wait_for_reply(cx);
    let limited = "SELECT total_amount FROM orders LIMIT 5;\nSELECT 'other-private-statement';";
    cx.update(|_, cx| assert_eq!(editor.read(cx).value, limited));
    cx.simulate_keystrokes("cmd-z");
    cx.update(|_, cx| assert_eq!(editor.read(cx).value, corrected));
    cx.simulate_keystrokes("cmd-z");
    cx.update(|_, cx| assert_eq!(editor.read(cx).value, original));
    assert!(cx.debug_bounds("assistant-summary").is_none());

    let fragment = "SELECT '价格', oops FROM orders;";
    cx.update(|_, cx| {
        editor.update(cx, |f, cx| {
            f.set(fragment.into(), cx);
            let start = fragment.find("oops").unwrap();
            f.select_sql(start..start + 5, cx);
        })
    });
    cx.run_until_parked();
    click_control(cx, "query-ai");
    cx.simulate_input("Replace this");
    cx.simulate_keystrokes("enter");
    wait_for_reply(cx);
    bounds(cx, "assistant-message");
    cx.update(|_, cx| assert_eq!(editor.read(cx).value, fragment));
    cx.simulate_input("订单编号");
    cx.simulate_keystrokes("enter");
    wait_for_reply(cx);
    cx.update(|_, cx| {
        assert_eq!(
            editor.read(cx).value,
            "SELECT '价格', order_id FROM orders;"
        )
    });
    cx.simulate_keystrokes("cmd-z");
    cx.update(|_, cx| assert_eq!(editor.read(cx).selection(), "oops "));

    click_control(cx, "query-ai");
    cx.simulate_input("Change it");
    // Change the buffer in the same event turn, before the worker can deliver a reply.
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.action(AskAi(crate::ai::query::Cmd::Send), w, cx);
            editor.update(cx, |f, cx| f.set("SELECT 42".into(), cx));
        })
    });
    cx.run_until_parked();
    wait_for_reply(cx);
    bounds(cx, "assistant-error");
    cx.update(|_, cx| assert_eq!(editor.read(cx).value, "SELECT 42"));
    click_control(cx, "assistant-close");

    perform(&view, cx, NewQuery);
    click_control(cx, "query-ai");
    cx.simulate_input("List orders");
    let background = cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            let origin = s.tab().editor.clone();
            s.action(AskAi(crate::ai::query::Cmd::Send), w, cx);
            s.action(NewQuery, w, cx);
            origin
        })
    });
    let start = Instant::now();
    while cx.update(|_, cx| background.read(cx).value.is_empty()) {
        assert!(start.elapsed() < Duration::from_secs(8));
        std::thread::sleep(Duration::from_millis(5));
        cx.run_until_parked();
    }
    cx.update(|w, cx| {
        let s = view.read(cx);
        assert_eq!(background.read(cx).value, "SELECT * FROM orders;");
        assert!(s.tab().editor.read(cx).value.is_empty());
        assert!(s.tab().editor.read(cx).focus.is_focused(w));
        assert_eq!(s.session().unwrap().history.len(), count);
    });
    let history = server.join().unwrap();
    for request in &history {
        let system = &request["messages"][0];
        assert_eq!(system["role"], "system");
        let instructions = system["content"].as_str().unwrap();
        assert!(instructions.is_ascii());
        assert!(instructions.contains("exactly one concise sentence"));
        assert!(instructions.contains("language of the user's latest question"));
    }
    assert_eq!(history[3]["messages"][3]["content"], "只取五条");
    assert_eq!(history[0]["model"], "demo");
    let tools = history[0]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 4);
    assert!(tools.iter().any(|t| t["function"]["name"] == "edit_query"));
    assert!(!history[5]["messages"].to_string().contains("价格"));
    let transcript = history[2]["messages"].to_string();
    for wanted in [
        "SELECT oops FROM orders",
        "no such column: oops",
        "total_amount",
        "DECIMAL(10,2)",
        "Unknown tool",
    ] {
        assert!(transcript.contains(wanted), "{wanted}");
    }
    for private in [
        "mock-key",
        "other-private-statement",
        "@example.com",
        "@comment:",
        "CREATE TABLE orders",
    ] {
        assert!(!transcript.contains(private), "{private}");
    }
    assert!(
        history[3]["messages"]
            .to_string()
            .contains("Corrected column")
    );
}

#[cfg(debug_assertions)]
#[gpui::test]
fn query_assistant_stop_is_local_to_the_request(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    // Hold the HTTP request open without responding.
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let count = cx.update(|_, cx| {
        view.update(cx, |s, _| {
            s.settings.ai = crate::ai::Config {
                enabled: true,
                endpoint: format!("http://{}", listener.local_addr().unwrap()),
                key: "test".into(),
                model: "test".into(),
            };
            s.session().unwrap().history.len()
        })
    });
    click_control(cx, "query-ai");
    cx.simulate_input("Write a query");
    cx.simulate_keystrokes("cmd-enter");
    check_assistant_input(cx, "assistant-stop");
    perform(&view, cx, NewQuery);
    assert!(cx.debug_bounds("assistant-panel").is_none());
    perform(&view, cx, Switch(0));
    click_control(cx, "assistant-stop");
    bounds(cx, "assistant-send");
    drop(listener);
    cx.run_until_parked();
    assert!(cx.debug_bounds("assistant-error").is_none());
    assert!(cx.debug_bounds("assistant-summary").is_none());
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.busy.is_none());
        assert_eq!(s.session().unwrap().history.len(), count);
        assert_eq!(
            s.tab().editor.read(cx).value,
            crate::fixtures::RECENT.trim()
        );
    });
}

#[gpui::test]
fn workspace_restores_drafts_and_table_filters_without_running_sql(root: &mut TestAppContext) {
    use crate::storage::Store;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tabs.sqlite");
    let mut store = Store::isolated(&path).unwrap().0;
    let settings = crate::fixtures::settings();
    store.save(&settings).unwrap();
    let clock = root.executor();
    let (view, cx) =
        root.add_window_view(move |w, cx| Workspace::from_store((store, settings), w, cx));
    perform(
        &view,
        cx,
        Open("Draft".into(), "DELETE FROM orders; -- 恢复".into()),
    );
    cx.update(|_, cx| {
        view.read(cx).tab().editor.clone().update(cx, |f, cx| {
            f.restore_cursor(6, 0);
            cx.notify()
        })
    });
    let t = cx.update(|_, cx| view.read(cx).tab().target.clone());
    perform(&view, cx, Table(t, "orders".into(), false));
    perform(&view, cx, Filter(Some(3)));
    cx.simulate_input("paid");
    perform(&view, cx, ApplyFilter);
    perform(&view, cx, Sort(0));
    clock.advance_clock(std::time::Duration::from_millis(700));
    cx.run_until_parked();
    cx.update(|_, cx| assert!(view.read(cx).store.tabs().unwrap().is_some()));
    cx.update(|w, _| w.remove_window());
    drop(view);
    cx.run_until_parked();
    let (store, mut settings) = Store::isolated(&path).unwrap();
    settings.profiles[0].fixture = true;
    let (view, cx) =
        root.add_window_view(move |w, cx| Workspace::from_store((store, settings), w, cx));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.tabs.len(), 2);
        assert_eq!(s.active, 1);
        assert_eq!(
            s.tab().filter.as_ref().unwrap().input.read(cx).value,
            "paid"
        );
        assert_eq!(s.tab().data.page.filters.len(), 1);
        assert_eq!(s.tab().data.page.sort.len(), 1);
        assert!(
            s.session()
                .unwrap()
                .history
                .iter()
                .all(|h| !h.sql.contains("DELETE"))
        );
        let f = s.tabs[0].editor.read(cx);
        assert_eq!(f.selection(), "DELETE");
        assert!(f.value.ends_with("恢复"));
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn interrupted_workspace_waits_for_consent_before_reopening_tabs_and_reconnecting(
    root: &mut TestAppContext,
) {
    use crate::{Form, storage::Store};
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let clock = root.executor();
    let mut store = Store::isolated(&dir.path().join("live.sqlite")).unwrap().0;
    let settings = crate::fixtures::settings();
    store.save(&settings).unwrap();
    let (view, cx) =
        root.add_window_view(move |w, cx| Workspace::from_store((store, settings), w, cx));
    let shop = Target::new(0, "shop_db");
    let staging = Target::new(0, "staging");
    perform(&view, cx, Table(shop.clone(), "orders".into(), false));
    perform(&view, cx, Open("Draft".into(), "DELETE FROM orders".into()));
    perform(&view, cx, Table(staging.clone(), "orders".into(), false));
    perform(&view, cx, Switch(0));
    clock.advance_clock(Duration::from_millis(700));
    cx.run_until_parked();
    // Capture the last autosave before either clean shutdown hook runs.
    let payload = cx.update(|_, cx| view.read(cx).store.tabs().unwrap().unwrap().0);
    cx.update(|w, _| w.remove_window());
    for decision in [
        "dialog-cancel",
        "escape",
        "dialog-submit",
        "offline",
        "quit",
    ] {
        let path = dir.path().join(decision);
        let mut store = Store::isolated(&path).unwrap().0;
        let mut settings = crate::fixtures::settings();
        settings.profiles[0].online = false;
        store.save(&settings).unwrap();
        let offline = decision == "offline";
        let payload = if offline {
            // A draft-only session must prompt even with no connection to restore.
            let mut saved: serde_json::Value = serde_json::from_str(&payload).unwrap();
            let mut draft = saved["tabs"][1].take();
            draft["connected"] = false.into();
            saved["tabs"] = serde_json::json!([draft]);
            saved.to_string()
        } else if decision == "escape" {
            // A pre-upgrade workspace has no shutdown marker.
            let mut old: serde_json::Value = serde_json::from_str(&payload).unwrap();
            old.as_object_mut().unwrap().remove("clean_exit");
            old.to_string()
        } else {
            payload.clone()
        };
        store.save_tabs(&payload, None).unwrap();
        let (view, cx) =
            root.add_window_view(move |w, cx| Workspace::from_store((store, settings), w, cx));
        cx.run_until_parked();
        clock.advance_clock(Duration::from_secs(31));
        cx.run_until_parked();
        bounds(cx, "restore-workspace-prompt");
        cx.simulate_click(point(px(5.), px(5.)), Modifiers::default());
        cx.run_until_parked();
        cx.update(|_, cx| {
            let s = view.read(cx);
            let Form::RestoreWorkspace { tabs, targets } = &s.dialog.as_ref().unwrap().kind else {
                panic!()
            };
            if offline {
                assert_eq!(*tabs, 1);
                assert!(targets.is_empty());
            } else {
                assert_eq!(*tabs, 3);
                assert_eq!(targets, &[shop.clone(), staging.clone()]);
            }
            assert!(s.tabs.is_empty() && s.sessions.is_empty());
            assert!(s.busy.is_none() && s.recovery.connecting.is_empty());
            assert_eq!(s.store.tabs().unwrap().unwrap().0, payload);
        });
        if decision == "quit" {
            cx.update(|w, _| w.remove_window());
            cx.run_until_parked();
            let (store, _) = Store::isolated(&path).unwrap();
            assert_eq!(store.tabs().unwrap().unwrap().0, payload);
            continue;
        }
        if decision == "escape" {
            cx.simulate_keystrokes("escape");
            cx.run_until_parked();
        } else if offline {
            cx.simulate_keystrokes("enter");
            cx.run_until_parked();
        } else {
            click_control(cx, decision);
        }
        let approved = decision == "dialog-submit";
        cx.update(|_, cx| {
            let s = view.read(cx);
            assert!(s.dialog.is_none());
            assert!(s.recovery.connecting.is_empty());
            assert_eq!(s.active, 0);
            if approved {
                assert_eq!(s.tabs.len(), 3);
                assert_eq!(s.sessions.len(), 2);
                assert!(s.sessions.contains_key(&shop) && s.sessions.contains_key(&staging));
                assert_eq!(s.tab().data.total, 2256);
                assert!(s.tabs[2].data.executed.is_empty());
                assert_eq!(s.tabs[1].editor.read(cx).value, "DELETE FROM orders");
            } else if offline {
                assert!(s.sessions.is_empty());
                assert_eq!(s.tabs.len(), 1);
                assert_eq!(s.tab().editor.read(cx).value, "DELETE FROM orders");
            } else {
                assert!(s.tabs.is_empty() && s.sessions.is_empty());
                let saved = s.store.tabs().unwrap().unwrap().0;
                let snapshot: serde_json::Value = serde_json::from_str(&saved).unwrap();
                assert_eq!(snapshot["tabs"], serde_json::json!([]));
            }
        });
        if approved {
            perform(&view, cx, Switch(2));
            perform(&view, cx, Switch(1));
        }
        clock.advance_clock(Duration::from_secs(31));
        cx.run_until_parked();
        cx.update(|w, cx| {
            let s = view.read(cx);
            assert_eq!(s.sessions.len(), if approved { 2 } else { 0 });
            assert!(
                s.sessions
                    .values()
                    .flat_map(|s| &s.history)
                    .all(|h| !h.sql.contains("DELETE"))
            );
            w.remove_window();
        });
        let (store, mut settings) = Store::isolated(&path).unwrap();
        settings.profiles[0].fixture = true;
        let (view, cx) =
            root.add_window_view(move |w, cx| Workspace::from_store((store, settings), w, cx));
        cx.run_until_parked();
        cx.update(|w, cx| {
            let s = view.read(cx);
            assert!(s.dialog.is_none());
            assert_eq!(s.session().is_some(), approved);
            if approved || offline {
                let saved = s.store.tabs().unwrap().unwrap().0;
                let snapshot: serde_json::Value = serde_json::from_str(&saved).unwrap();
                assert_eq!(snapshot["clean_exit"], false);
                assert_eq!(s.tab().editor.read(cx).value, "DELETE FROM orders");
            } else {
                assert!(s.tabs.is_empty() && s.sessions.is_empty());
            }
            w.remove_window();
        });
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn toolbar_utilities_share_spacing_and_quick_open_shows_shortcut(root: &mut TestAppContext) {
    let clock = root.executor();
    let (_view, cx) = root.add_window_view(Workspace::with_fixtures);
    for width in [900., 1326.] {
        cx.simulate_resize(gpui::size(px(width), px(802.)));
        cx.run_until_parked();
        let buttons =
            ["quick-open", "toggle-theme", "query-history", "settings"].map(|id| bounds(cx, id));
        for pair in buttons.windows(2) {
            assert_eq!(pair[0].size, pair[1].size);
            assert_eq!(pair[0].top(), pair[1].top());
            assert_eq!(pair[1].left() - pair[0].right(), px(3.));
        }
    }
    let button = bounds(cx, "quick-open");
    cx.simulate_mouse_move(button.center(), None, Modifiers::default());
    cx.run_until_parked();
    clock.advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    bounds(
        cx,
        if cfg!(target_os = "macos") {
            "tooltip-Quick Open  ⌘P"
        } else {
            "tooltip-Quick Open  Ctrl+P"
        },
    );
    assert_eq!(bounds(cx, "quick-open"), button);
}

#[cfg(debug_assertions)]
#[gpui::test]
fn quick_open_navigates_columns_views_and_offline_queries(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    cx.update(|_, cx| {
        view.update(cx, |s, _| {
            let key = s.settings.profiles[1].target(1, "reporting").key();
            s.settings
                .saved
                .entry(key)
                .or_default()
                .insert("Monthly totals".into(), "SELECT 42".into());
        })
    });
    cx.simulate_keystrokes("cmd-p");
    cx.simulate_input("orders.total_amount");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let t = view.read(cx).tab();
        assert_eq!(t.table.as_deref(), Some("orders"));
        assert_eq!(t.selected, Some((0, 2)));
    });
    click_control(cx, "quick-open");
    cx.simulate_input("paid_orders");
    click_control(cx, "quick-result-0");
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().table.as_deref(), Some("paid_orders")));
    perform(&view, cx, QuickOpen);
    cx.simulate_input("monthly totals");
    cx.simulate_keystrokes("enter");
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.tab().target.profile, 1);
        assert_eq!(s.tab().editor.read(cx).value, "SELECT 42");
        assert!(s.session().is_none());
    });
}

#[gpui::test]
fn parallel_queries_have_independent_results_cancellation_and_transactions(
    cx: &mut TestAppContext,
) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.action(Open("first".into(), "SELECT 11".into()), w, cx);
            s.action(Run, w, cx);
            let first = s.tab().id;
            s.action(Open("second".into(), "SELECT 22".into()), w, cx);
            s.action(Run, w, cx);
            assert_eq!(s.queries.len(), 2);
            s.action(Stop, w, cx);
            assert!(
                !s.queries[&first]
                    .cancel
                    .load(std::sync::atomic::Ordering::Relaxed)
            );
            assert!(
                s.active_busy()
                    .unwrap()
                    .cancel
                    .load(std::sync::atomic::Ordering::Relaxed)
            );
        })
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.tabs[3].data.visible(0, 0), "11");
        assert!(s.queries.is_empty());
        assert!(s.tab().data.rows.is_empty());
        assert!(s.tab().private_db.is_some());
    });
    perform(&view, cx, Sql("BEGIN".into()));
    perform(&view, cx, Switch(3));
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(!s.tab_in_transaction(s.tab()));
        assert!(s.tab_in_transaction(&s.tabs[4]));
    });
    perform(&view, cx, Switch(4));
    perform(&view, cx, Sql("ROLLBACK".into()));
    perform(&view, cx, Run);
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.visible(0, 0), "22"));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn batch_edit_stages_previews_discards_and_commits(cx: &mut TestAppContext) {
    use crate::batch::Cmd;
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    click_control(cx, "batch-start");
    click_control(cx, "batch-row-0");
    perform(&view, cx, Batch(Cmd::Toggle(2, true)));
    click_control(cx, "batch-edit");
    perform(
        &view,
        cx,
        Panel(crate::dialogs::Cmd::Set(0, "status".into())),
    );
    cx.simulate_input("reviewed");
    perform(&view, cx, Submit);
    perform(&view, cx, Sort(1));
    perform(&view, cx, Switch(2));
    perform(&view, cx, Switch(1));
    cx.update(|_, cx| {
        let t = view.read(cx).tab();
        assert_eq!(t.batch.as_ref().unwrap().pending.len(), 3);
        assert_ne!(t.data.visible(0, 3), "reviewed");
    });
    click_control(cx, "batch-apply");
    cx.update(|_, cx| {
        let t = view.read(cx).tab();
        assert!(t.batch.is_none());
        for r in 0..3 {
            assert_eq!(t.data.visible(r, 3), "reviewed");
        }
    });
    for cmd in [
        Cmd::Start,
        Cmd::All,
        Cmd::Delete,
        Cmd::Discard,
        Cmd::Start,
        Cmd::Toggle(1, false),
        Cmd::Toggle(2, false),
        Cmd::Delete,
        Cmd::Apply,
    ] {
        perform(&view, cx, Batch(cmd));
    }
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(matches!(
            s.dialog.as_ref().unwrap().kind,
            crate::Form::BatchDelete
        ));
        assert_eq!(s.tab().data.total, 2256);
    });
    perform(&view, cx, Submit);
    cx.update(|_, cx| {
        let t = view.read(cx).tab();
        assert!(t.batch.is_none());
        assert_eq!(t.data.total, 2254);
    });
}

#[gpui::test]
fn batch_conflict_keeps_edits_and_protects_the_tab(cx: &mut TestAppContext) {
    use crate::batch::Cmd;
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    for a in [
        Switch(1),
        Batch(Cmd::Start),
        Batch(Cmd::Toggle(0, false)),
        Batch(Cmd::Edit),
        Panel(crate::dialogs::Cmd::Set(0, "payment_method".into())),
        OptionToggle,
        Submit,
    ] {
        perform(&view, cx, a);
    }
    cx.update(|_, cx| {
        let s = view.read(cx);
        let id = s.tab().data.editable.as_ref().unwrap().ids[0];
        let Some(crate::Database::Local(db)) = s.session().unwrap().db.as_ref() else {
            panic!()
        };
        db.execute("UPDATE orders SET status='external' WHERE id=?", [id])
            .unwrap();
    });
    perform(&view, cx, Batch(Cmd::Apply));
    perform(&view, cx, Connect(0));
    perform(&view, cx, Close(1));
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.profile().online);
        assert!(s.tab().pending_rows());
        assert!(matches!(
            s.dialog.as_ref().unwrap().kind,
            crate::Form::CloseTabs(_)
        ));
    });
    perform(&view, cx, Cancel);
    perform(&view, cx, Batch(Cmd::Discard));
    perform(&view, cx, Refresh);
    cx.update(|_, cx| {
        let t = view.read(cx).tab();
        assert_eq!(t.data.visible(0, 3), "external");
        assert!(t.data.rows[0][4].is_some());
    });
}

#[gpui::test]
fn restored_offline_tab_retries_without_replaying_editor(root: &mut TestAppContext) {
    let clock = root.executor();
    let (view, cx) = root.add_window_view(|w, cx| {
        let mut settings = crate::fixtures::settings();
        let p = &mut settings.profiles[0];
        p.online = false;
        p.fixture = false;
        p.port = "invalid".into();
        Workspace::from_store((Default::default(), settings), w, cx)
    });
    perform(
        &view,
        cx,
        Open("Offline".into(), "DELETE FROM orders".into()),
    );
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.tab_mut().resume_connection = true;
            s.load_active(cx);
        })
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        view.update(cx, |s, _| {
            assert!(s.tab().resume_connection && s.session().is_none());
            s.settings.profiles[0].fixture = true;
        })
    });
    clock.advance_clock(std::time::Duration::from_secs(31));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.session().unwrap().history.is_empty());
        assert!(!s.tab().resume_connection);
        assert_eq!(s.tab().editor.read(cx).value, "DELETE FROM orders");
    });
    perform(&view, cx, Connect(0));
    clock.advance_clock(std::time::Duration::from_secs(31));
    cx.run_until_parked();
    cx.update(|_, cx| assert!(view.read(cx).session().is_none()));
}

#[gpui::test]
fn parallel_tabs_never_fork_an_in_memory_sqlite_database(root: &mut TestAppContext) {
    let (view, cx) = root.add_window_view(|w, cx| {
        let mut p = crate::Profile::new(2, "scratch", &["main"]);
        p.options.insert("Database file".into(), ":memory:".into());
        let settings = crate::Settings {
            profiles: vec![p],
            ..Default::default()
        };
        Workspace::from_store((Default::default(), settings), w, cx)
    });
    perform(&view, cx, Connect(0));
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.action(
                Open(
                    "create".into(),
                    "CREATE TABLE notes AS SELECT 42 AS value".into(),
                ),
                w,
                cx,
            );
            s.action(Run, w, cx);
            s.action(Open("read".into(), "SELECT value FROM notes".into()), w, cx);
            s.action(Run, w, cx);
            assert_eq!(s.queries.len(), 1);
            assert!(s.notice.contains("in-memory"));
        })
    });
    cx.run_until_parked();
    perform(&view, cx, Run);
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.visible(0, 0), "42"));
}

#[gpui::test]
fn sql_editor_regex_replace_and_undo(cx: &mut TestAppContext) {
    use crate::editor::Cmd;
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, NewQuery);
    let sql = "select 水1, 水2, 水3";
    cx.simulate_input(sql);
    cx.simulate_keystrokes("ctrl-h");
    perform(&view, cx, SqlEdit(Cmd::Regex));
    cx.simulate_input("水(");
    cx.update(|_, cx| assert!(view.read(cx).tab().editor.read(cx).matches.is_empty()));
    cx.simulate_input("[0-9])");
    cx.update(|_, cx| {
        let f = view.read(cx).tab().editor.read(cx);
        assert_eq!(f.matches.len(), 3);
        assert_eq!(f.selection(), "水1");
    });
    cx.simulate_keystrokes("enter tab");
    cx.simulate_input("col_$1");
    cx.simulate_keystrokes("enter");
    cx.update(|_, cx| {
        let f = view.read(cx).tab().editor.read(cx);
        assert_eq!(f.value, "select 水1, col_2, 水3");
        assert_eq!(f.selection(), "水3");
    });
    cx.simulate_keystrokes("ctrl-enter escape");
    cx.update(|_, cx| {
        assert_eq!(
            view.read(cx).tab().editor.read(cx).value,
            "select col_1, col_2, col_3"
        )
    });
    cx.simulate_keystrokes("ctrl-z ctrl-z");
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().editor.read(cx).value, sql));
}

#[gpui::test]
fn sql_editor_multi_cursor_and_graphemes(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, NewQuery);
    cx.simulate_input("水 + 水 + 水");
    cx.simulate_keystrokes("ctrl-home ctrl-d ctrl-d ctrl-d");
    cx.simulate_input("新值");
    let value = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| view.read(cx).tab().editor.read(cx).value.clone())
    };
    assert_eq!(value(cx), "新值 + 新值 + 新值");
    cx.simulate_keystrokes("backspace");
    assert_eq!(value(cx), "新 + 新 + 新");
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(value(cx), "新值 + 新值 + 新值");
    cx.simulate_keystrokes("ctrl-z ctrl-z");
    assert_eq!(value(cx), "水 + 水 + 水");
    cx.simulate_input("id");
    assert_eq!(value(cx), "id + id + id");
    cx.simulate_keystrokes("escape");
    cx.simulate_input("3");
    assert_eq!(value(cx), "id + id + id3");
}

#[gpui::test]
fn sql_editor_snippets_library_and_expansion(cx: &mut TestAppContext) {
    use crate::editor::Cmd;
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, NewQuery);
    perform(&view, cx, SqlEdit(Cmd::Snippets));
    perform(&view, cx, Submit);
    cx.simulate_input("qq");
    cx.simulate_keystrokes("tab");
    cx.simulate_input("SELECT 42");
    cx.simulate_keystrokes("ctrl-s");
    cx.update(|_, cx| assert_eq!(view.read(cx).settings.snippets["qq"], "SELECT 42"));
    perform(&view, cx, SqlEdit(Cmd::InsertSnippet("qq".into())));
    cx.simulate_keystrokes("ctrl-a q q tab");
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().editor.read(cx).value, "SELECT 42"));
    cx.simulate_keystrokes("ctrl-z");
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().editor.read(cx).value, "qq"));
    perform(&view, cx, SqlEdit(Cmd::DeleteSnippet("qq".into())));
    perform(&view, cx, Submit);
    cx.update(|_, cx| assert!(view.read(cx).settings.snippets.is_empty()));
}

#[gpui::test]
fn sql_editor_error_marks_and_clears(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, NewQuery);
    let sql = "SELECT '水';\nSELECT 1 FRM abc;";
    cx.simulate_input(sql);
    for action in [RunCurrent, RunAll] {
        perform(&view, cx, action);
        cx.update(|_, cx| {
            let t = view.read(cx).tab();
            let f = t.editor.read(cx);
            assert!(!t.error.is_empty());
            let r = f
                .diagnostic
                .clone()
                .unwrap_or_else(|| panic!("{}", t.error));
            assert_eq!(r.start, sql.find("abc").unwrap());
            assert_eq!(&sql[r], "abc");
        });
    }
    cx.simulate_input("a");
    cx.update(|_, cx| assert!(view.read(cx).tab().editor.read(cx).diagnostic.is_none()));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn sql_editor_mouse_cursors_fold_and_find(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, NewQuery);
    cx.simulate_input("SELECT (\n42\n);\nSELECT 1;");
    cx.run_until_parked();
    let b = bounds(cx, "sql-editor");
    let gutter = point(b.left() + px(45.), b.top() + px(16.));
    let second = point(b.left() + px(55.), b.top() + px(36.));
    cx.simulate_click(gutter, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_click(second, Modifiers::default());
    cx.update(|_, cx| {
        let f = view.read(cx).tab().editor.read(cx);
        assert_eq!(&f.value[f.cursor..], "SELECT 1;");
    });
    cx.simulate_keystrokes("ctrl-f");
    cx.simulate_input("42");
    cx.simulate_keystrokes("escape");
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().editor.read(cx).selection(), "42"));
    cx.simulate_click(second, Modifiers::default());
    cx.simulate_click(
        point(second.x, b.top() + px(16.)),
        Modifiers {
            alt: true,
            ..Default::default()
        },
    );
    cx.simulate_input("x");
    cx.update(|_, cx| {
        assert_eq!(
            view.read(cx).tab().editor.read(cx).value,
            "xSELECT (\nx42\n);\nSELECT 1;"
        )
    });
}

#[gpui::test]
fn sql_editor_zero_width_and_literal_replacements(cx: &mut TestAppContext) {
    use crate::editor::Cmd;
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, NewQuery);
    cx.simulate_input("A.\na.");
    cx.simulate_keystrokes("ctrl-h");
    cx.simulate_input("a.");
    perform(&view, cx, SqlEdit(Cmd::Case));
    cx.simulate_keystrokes("tab");
    cx.simulate_input("$1");
    cx.simulate_keystrokes("ctrl-enter escape");
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().editor.read(cx).value, "A.\n$1"));
    cx.simulate_keystrokes("ctrl-home ctrl-h");
    perform(&view, cx, SqlEdit(Cmd::Regex));
    cx.simulate_input("^");
    cx.simulate_keystrokes("tab");
    cx.simulate_input("--");
    cx.simulate_keystrokes("enter");
    cx.update(|_, cx| {
        let f = view.read(cx).tab().editor.read(cx);
        assert_eq!(f.value, "--A.\n$1");
        assert_eq!(f.cursor, 5);
    });
    cx.simulate_keystrokes("enter");
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().editor.read(cx).value, "--A.\n--$1"));
}

#[gpui::test]
fn sql_editor_bracket_navigation(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, NewQuery);
    let sql = "(SELECT ')', (2))";
    cx.simulate_input(sql);
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-home ctrl-shift-\\");
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().editor.read(cx).cursor, sql.len() - 1));
}

#[gpui::test]
fn sql_editor_multi_cursor_composition(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, NewQuery);
    cx.simulate_input("x, x");
    cx.simulate_keystrokes("ctrl-home ctrl-d ctrl-d");
    cx.update(|w, cx| {
        let field = view.read(cx).tab().editor.clone();
        field.update(cx, |f, cx| {
            f.replace_and_mark_text_in_range(None, "s", Some(1..1), w, cx);
            f.replace_and_mark_text_in_range(None, "shui", Some(4..4), w, cx);
            assert_eq!(f.value, "shui, shui");
            assert_eq!(f.marked_text_range(w, cx), Some(6..10));
            f.replace_text_in_range(Some(6..10), "水", w, cx);
            assert_eq!(f.value, "水, 水");
        });
    });
    cx.simulate_keystrokes("ctrl-z");
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().editor.read(cx).value, "x, x"));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn sql_find_first_row_stays_in_place(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Open("Test".into(), "SELECT 1;\n".repeat(12)));
    for width in [900., 1380.] {
        cx.simulate_resize(gpui::size(px(width), px(802.)));
        cx.run_until_parked();
        let bottom = bounds(cx, "sql-editor").bottom();
        click_control(cx, "sql-find");
        let input = bounds(cx, "find-input");
        let toggle = bounds(cx, "find-toggle-replace");
        for _ in 0..2 {
            click_control(cx, "find-toggle-replace");
            assert_eq!(bounds(cx, "find-input"), input);
            assert_eq!(bounds(cx, "find-toggle-replace"), toggle);
            assert_eq!(bounds(cx, "replace-input").left(), input.left());
            assert_eq!(bounds(cx, "sql-editor").bottom(), bottom);
            click_control(cx, "find-toggle-replace");
            assert_eq!(bounds(cx, "find-input"), input);
            assert!(cx.debug_bounds("replace-input").is_none());
        }
        cx.simulate_input("SELECT");
        assert_eq!(bounds(cx, "find-input"), input);
        perform(&view, cx, SqlEdit(crate::editor::Cmd::Regex));
        cx.simulate_input("(");
        assert_eq!(bounds(cx, "find-input"), input);
        cx.simulate_keystrokes("escape");
    }
}

#[cfg(debug_assertions)]
fn assert_button_tip(cx: &mut VisualTestContext, id: &'static str, tip: &'static str) {
    let button = bounds(cx, id);
    cx.simulate_mouse_move(button.center(), None, Modifiers::default());
    cx.run_until_parked();
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    bounds(cx, tip);
    assert_eq!(bounds(cx, id), button);
    cx.simulate_mouse_move(point(px(10.), px(10.)), None, Modifiers::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds(tip).is_none());
}

#[cfg(debug_assertions)]
#[gpui::test]
fn sql_toolbar_buttons_show_tips_in_compact_and_full_layouts(root: &mut TestAppContext) {
    let (_view, cx) = root.add_window_view(Workspace::with_fixtures);
    let mac = cfg!(target_os = "macos");
    for width in [900., 1380.] {
        cx.simulate_resize(gpui::size(px(width), px(802.)));
        cx.run_until_parked();
        for (id, tip) in [
            (
                "run-query",
                if mac {
                    "tooltip-Run query  ⌘Enter"
                } else {
                    "tooltip-Run query  Ctrl+Enter"
                },
            ),
            ("run-menu", "tooltip-Run options"),
            ("stop-query", "tooltip-Stop query"),
            (
                "query-save",
                if mac {
                    "tooltip-Save query  ⌘S"
                } else {
                    "tooltip-Save query  Ctrl+S"
                },
            ),
            ("query-format", "tooltip-Format SQL"),
            ("query-explain", "tooltip-Show query execution plan"),
            (
                "sql-find",
                if mac {
                    "tooltip-Find in SQL  ⌘F"
                } else {
                    "tooltip-Find in SQL  Ctrl+F"
                },
            ),
            ("sql-snippets", "tooltip-SQL snippets"),
            ("query-ai", "tooltip-SQL Assistant"),
            ("transaction-trigger", "tooltip-Transaction options"),
        ] {
            assert_button_tip(cx, id, tip);
        }
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn workspace_and_table_icon_tips(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.simulate_resize(gpui::size(px(830.), px(760.)));
    cx.run_until_parked();
    for (id, tip) in [
        ("new-table-button", "tooltip-New Table"),
        ("hide-sidebar", "tooltip-Hide sidebar"),
        ("new-group", "tooltip-New connection group"),
        ("collapse-tree", "tooltip-Collapse all"),
        ("add-connection", "tooltip-New connection"),
        ("connection-info", "tooltip-Connection info"),
        ("close-tab-0", "tooltip-Close tab"),
    ] {
        assert_button_tip(cx, id, tip);
    }
    perform(&view, cx, Switch(1));
    for (id, tip) in [
        ("view-Structure", "tooltip-Structure"),
        ("filter-trigger", "tooltip-Filter by column"),
        ("sort-trigger", "tooltip-Sort rows"),
        ("columns-trigger", "tooltip-Show or hide columns"),
        ("search-trigger", "tooltip-Search all columns"),
        ("export-results", "tooltip-Export results"),
        ("log-toggle", "tooltip-Show executed SQL"),
    ] {
        assert_button_tip(cx, id, tip);
    }
    click_control(cx, "sort-trigger");
    assert_button_tip(cx, "sort-0", "tooltip-Sort ascending");
    assert_button_tip(cx, "sort-1", "tooltip-Sort descending");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    click_control(cx, "search-trigger");
    assert_button_tip(cx, "search-trigger", "tooltip-Clear filters");
    click_control(cx, "search-trigger");
    click_control(cx, "log-toggle");
    assert_button_tip(cx, "log-toggle", "tooltip-Hide executed SQL");
    click_control(cx, "view-Structure");
    assert_button_tip(cx, "structure-reset-widths", "tooltip-Reset column widths");
    click_control(cx, "view-Data");
    cx.simulate_resize(gpui::size(px(1326.), px(802.)));
    cx.run_until_parked();
    for (id, tip) in [
        ("row-action-0", "tooltip-Add row"),
        ("row-action-1", "tooltip-Save row changes"),
        (
            "grid-refresh-cw",
            if cfg!(target_os = "macos") {
                "tooltip-Refresh data  ⌘ R"
            } else {
                "tooltip-Refresh data  Ctrl+R"
            },
        ),
        ("grid-chevrons-left", "tooltip-First page"),
        ("grid-chevron-right", "tooltip-Next page"),
    ] {
        assert_button_tip(cx, id, tip);
    }
    click_control(cx, "inspect-toggle");
    assert_button_tip(cx, "inspect-next", "tooltip-Next row");
    assert_button_tip(cx, "inspect-copy-0", "tooltip-Copy value");
}

#[cfg(debug_assertions)]
#[gpui::test]
fn picker_and_settings_icon_tips(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    perform(&view, cx, Inline(0, 5));
    perform(&view, cx, CellValue(Some("2024-01-31 12:59:35.020".into())));
    assert_button_tip(cx, "month-chevron-right", "tooltip-Next month");
    assert_button_tip(cx, "clock-1-chevron-up", "tooltip-Increase minute");
    perform(&view, cx, Cancel);
    perform(&view, cx, Preferences);
    assert_button_tip(cx, "prefs-close", "tooltip-Close settings");
    click_control(cx, "pref-4");
    click_control(cx, "ai-enabled");
    assert_button_tip(cx, "toggle-secret-1", "tooltip-Show API key");
    click_control(cx, "toggle-secret-1");
    assert_button_tip(cx, "toggle-secret-1", "tooltip-Hide API key");
}

#[cfg(debug_assertions)]
fn begin_sidebar_drag(cx: &mut VisualTestContext, from: &'static str) {
    use gpui::MouseButton::Left;
    let start = bounds(cx, from).center();
    let mods = Modifiers::default();
    cx.simulate_mouse_move(start, None, mods);
    cx.simulate_mouse_down(start, Left, mods);
    cx.run_until_parked();
    cx.simulate_mouse_move(start + point(px(8.), px(0.)), Left, mods);
    cx.run_until_parked();
}

#[cfg(debug_assertions)]
fn finish_sidebar_drag(cx: &mut VisualTestContext, to: &'static str, dy: f32) {
    use gpui::MouseButton::Left;
    let dest = bounds(cx, to).center() + point(px(0.), px(dy));
    let mods = Modifiers::default();
    cx.simulate_mouse_move(dest, Left, mods);
    cx.run_until_parked();
    cx.simulate_mouse_up(dest, Left, mods);
    cx.run_until_parked();
}

#[cfg(debug_assertions)]
fn drag_sidebar(cx: &mut VisualTestContext, from: &'static str, to: &'static str) {
    begin_sidebar_drag(cx, from);
    finish_sidebar_drag(cx, to, 0.);
}

#[cfg(debug_assertions)]
#[gpui::test]
fn sidebar_drag_groups_and_connections(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("workspace.sqlite3");
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.store = crate::storage::Store::isolated(&path).unwrap().0;
            s.settings.groups = vec!["Dev".into(), "Staging".into()];
            s.settings.profiles[0].group = "Dev".into();
            cx.notify();
        })
    });
    cx.run_until_parked();
    let left = bounds(cx, "group-icon-Dev").left();
    assert_eq!(bounds(cx, "profile-icon-0").left(), left + px(15.));
    assert_eq!(bounds(cx, "db-icon-0-shop_db").left(), left + px(30.));
    assert_eq!(bounds(cx, "profile-icon-1").left(), left);
    assert_eq!(
        bounds(cx, "profile-0").size.height,
        bounds(cx, "profile-1").size.height
    );
    drag_sidebar(cx, "group-Dev", "group-Staging");
    assert!(bounds(cx, "group-Dev").top() > bounds(cx, "group-Staging").top());
    bounds(cx, "db-icon-0-shop_db");
    drag_sidebar(cx, "profile-0", "group-Staging");
    assert!(bounds(cx, "profile-0").top() < bounds(cx, "group-Dev").top());
    bounds(cx, "db-icon-0-shop_db");
    drag_sidebar(cx, "profile-0", "connections-heading");
    assert_eq!(bounds(cx, "profile-icon-0").left(), left);
    drag_sidebar(cx, "profile-2", "group-Dev");
    assert_eq!(bounds(cx, "profile-icon-2").left(), left + px(15.));
    drag_sidebar(cx, "profile-2", "connections-empty");
    assert_eq!(bounds(cx, "profile-icon-2").left(), left);
    drag_sidebar(cx, "profile-2", "profile-1");
    assert!(bounds(cx, "profile-2").top() < bounds(cx, "profile-1").top());
    drag_sidebar(cx, "profile-0", "group-Staging");
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.tab().target.profile, 0);
        assert_eq!(s.settings.profiles[0].name, "Local MySQL");
        assert!(s.sessions.contains_key(&s.tab().target));
        assert!(s.opened.contains("p0"));
        assert_eq!(s.settings.profiles[0].group, "Staging");
    });
    let (_, saved) = crate::storage::Store::isolated(&path).unwrap();
    assert_eq!(saved.groups, ["Staging", "Dev"]);
    assert_eq!(saved.profiles[0].group, "Staging");
    assert!(saved.profiles[2].group.is_empty());
    assert!(
        saved.profiles[2].sidebar_position.unwrap() < saved.profiles[1].sidebar_position.unwrap()
    );
    for id in ["profile-1", "profile-2"] {
        let pos = bounds(cx, id).center();
        cx.simulate_click(
            pos,
            Modifiers {
                control: true,
                ..Default::default()
            },
        );
        cx.run_until_parked();
    }
    drag_sidebar(cx, "profile-1", "group-Dev");
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.settings.profiles[1].group, "Dev");
        assert_eq!(s.settings.profiles[2].group, "Dev");
        assert!(s.group_expanded("group:Dev"));
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn sidebar_postgres_schemas_load_and_expand_independently(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let public = Target {
        profile: 1,
        db: "commerce".into(),
        schema: "public".into(),
    };
    let analytics = Target {
        schema: "analytics".into(),
        ..public.clone()
    };
    perform(&view, cx, Collapse);
    perform(&view, cx, Use(public.clone()));
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.sessions.get_mut(&public).unwrap().schemas =
                vec!["analytics".into(), "public".into()];
            cx.notify();
        })
    });
    cx.run_until_parked();
    let db = bounds(cx, "db-icon-1-commerce");
    let schema = bounds(cx, "schema-icon-1-commerce-public");
    assert_eq!(schema.left(), db.left() + px(15.));
    assert!(db.bottom() < schema.top());
    assert!(schema.bottom() < bounds(cx, "folder-Tables").top());
    bounds(cx, "node-Tables-orders");
    assert!(cx.debug_bounds("objects-1-commerce-analytics").is_none());
    cx.update(|_, cx| assert!(!view.read(cx).sessions.contains_key(&analytics)));
    click_control(cx, "schema-1-commerce-analytics");
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(!s.sessions.contains_key(&analytics));
        assert!(s.node_selected(&crate::explorer::Node::Schema(analytics.clone())));
    });
    let pos = bounds(cx, "schema-1-commerce-analytics").center();
    double_click(cx, pos);
    bounds(cx, "objects-1-commerce-analytics");
    bounds(cx, "objects-1-commerce-public");
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.tab().target, public);
        assert_eq!(s.sessions[&analytics].schema.tables, ["events"]);
    });
    click_control(cx, "toggle-public");
    assert!(cx.debug_bounds("objects-1-commerce-public").is_none());
    click_control(cx, "toggle-Tables");
    bounds(cx, "node-Tables-events");
    click_control(cx, "toggle-commerce");
    assert!(cx.debug_bounds("schema-1-commerce-analytics").is_none());
    click_control(cx, "toggle-commerce");
    bounds(cx, "node-Tables-events");
    right_click(cx, "schema-1-commerce-analytics");
    assert!(cx.debug_bounds("menu-Delete Database…").is_none());
    click_control(cx, "menu-New Query");
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().target, analytics));
    bounds(cx, "schema-1-commerce-public");
    bounds(cx, "node-Tables-events");
}

#[cfg(debug_assertions)]
#[gpui::test]
fn sidebar_creation_follows_database_and_schema_scope(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    right_click(cx, "database-0-shop_db");
    bounds(cx, "menu-New Table…");
    assert!(cx.debug_bounds("menu-New Schema…").is_none());
    cx.simulate_keystrokes("escape");
    let public = Target {
        profile: 1,
        db: "commerce".into(),
        schema: "public".into(),
    };
    perform(&view, cx, Collapse);
    perform(&view, cx, Use(public.clone()));
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.sessions.get_mut(&public).unwrap().schemas =
                vec!["analytics".into(), "public".into()];
            cx.notify();
        })
    });
    cx.run_until_parked();
    right_click(cx, "database-1-commerce");
    assert!(cx.debug_bounds("menu-New Table…").is_none());
    assert!(cx.debug_bounds("menu-New Group…").is_none());
    click_control(cx, "menu-New Schema…");
    bounds(cx, "schema-name");
    for invalid in ["", "public", "pg_test", &"数".repeat(22)] {
        perform(
            &view,
            cx,
            Panel(crate::dialogs::Cmd::Set(0, invalid.into())),
        );
        perform(&view, cx, Submit);
        cx.update(|_, cx| {
            let s = view.read(cx);
            assert!(!s.dialog.as_ref().unwrap().error.is_empty());
            assert!(!s.creating_schema());
        });
    }
    perform(
        &view,
        cx,
        Panel(crate::dialogs::Cmd::Set(0, "reports".into())),
    );
    draw_pending(&view, cx, Submit);
    bounds(cx, "creating-schema");
    cx.run_until_parked();
    // The SQLite-backed fixture rejects PostgreSQL DDL. Keep the draft on failure.
    cx.update(|w, cx| {
        let d = view.read(cx).dialog.as_ref().unwrap();
        assert_eq!(d.val(0, cx), "reports");
        assert!(d.fields[0].1.read(cx).focus.is_focused(w));
        assert!(!d.error.is_empty());
    });
    cx.simulate_keystrokes("s");
    cx.run_until_parked();
    cx.update(|_, cx| assert!(view.read(cx).dialog.as_ref().unwrap().error.is_empty()));
    perform(&view, cx, Cancel);
    let analytics = Target {
        schema: "analytics".into(),
        ..public
    };
    cx.update(|_, cx| assert!(!view.read(cx).sessions.contains_key(&analytics)));
    right_click(cx, "schema-1-commerce-analytics");
    assert!(cx.debug_bounds("menu-New Schema…").is_none());
    click_control(cx, "menu-New Table…");
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.tab().target, analytics);
        assert!(s.tab().designer.is_some());
        assert!(s.opened.contains(&analytics.key()));
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn sidebar_group_visibility_and_order_survive_restart(root: &mut TestAppContext) {
    use crate::{dialogs::Cmd::Set, explorer::Cmd::Members, storage::Store};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("groups.sqlite");
    let mut store = Store::isolated(&path).unwrap().0;
    let mut settings = crate::fixtures::settings();
    settings
        .profiles
        .push(crate::Profile::new(2, "Offline", &["demo"]));
    store.save(&settings).unwrap();
    let clock = root.executor();
    let (view, cx) =
        root.add_window_view(move |w, cx| Workspace::from_store((store, settings), w, cx));
    let shop = Target::new(0, "shop_db");
    perform(&view, cx, Table(shop.clone(), "orders".into(), false));
    for (scope, name, members) in [
        (None, "Dev", vec!["Local MySQL".into()]),
        (None, "QA", vec!["Production".into(), "Local SQLite".into()]),
        (None, "Archive", vec!["Offline".into()]),
        (Some(shop.clone()), "Dev", vec!["orders".into()]),
    ] {
        perform(&view, cx, Explore(Members(scope, None, members, false)));
        perform(&view, cx, Panel(Set(0, name.into())));
        perform(&view, cx, Submit);
    }
    click_control(cx, "table-group-Dev");
    bounds(cx, "node-Tables-orders");
    let pos = bounds(cx, "table-group-Dev").center();
    double_click(cx, pos);
    assert!(cx.debug_bounds("node-Tables-orders").is_none());
    click_control(cx, "group-Dev");
    bounds(cx, "profile-0");
    let pos = bounds(cx, "group-Dev").center();
    double_click(cx, pos);
    assert!(cx.debug_bounds("profile-0").is_none());
    drag_sidebar(cx, "group-QA", "group-Dev");
    drag_sidebar(cx, "profile-2", "profile-1");
    click_control(cx, "toggle-group-Archive");
    assert!(cx.debug_bounds("profile-3").is_none());
    click_control(cx, "toggle-group-QA");
    assert!(cx.debug_bounds("profile-1").is_none());
    right_click(cx, "group-QA");
    click_control(cx, "menu-Expand Group");
    bounds(cx, "profile-1");
    clock.advance_clock(std::time::Duration::from_millis(700));
    cx.run_until_parked();
    cx.update(|w, _| w.remove_window());
    drop(view);
    cx.run_until_parked();

    let (store, mut settings) = Store::isolated(&path).unwrap();
    assert!(settings.collapsed_groups.contains("group:Dev"));
    assert!(settings.collapsed_groups.contains("group:Archive"));
    assert!(!settings.collapsed_groups.contains("group:QA"));
    settings.profiles[0].fixture = true;
    let (view, cx) =
        root.add_window_view(move |w, cx| Workspace::from_store((store, settings), w, cx));
    cx.run_until_parked();
    cx.update(|_, cx| assert!(view.read(cx).sessions.contains_key(&shop)));
    assert!(bounds(cx, "group-QA").top() < bounds(cx, "group-Dev").top());
    assert!(bounds(cx, "profile-2").top() < bounds(cx, "profile-1").top());
    // Only the connection group with a successfully restored session opens.
    bounds(cx, "profile-0");
    assert!(cx.debug_bounds("profile-3").is_none());
    bounds(cx, "table-group-Dev");
    assert!(cx.debug_bounds("node-Tables-orders").is_none());
    click_control(cx, "toggle-table-group-Dev");
    bounds(cx, "node-Tables-orders");
    click_control(cx, "toggle-group-Archive");
    bounds(cx, "profile-3");
    assert!(
        Store::isolated(&path)
            .unwrap()
            .1
            .collapsed_groups
            .is_empty()
    );
    perform(&view, cx, Collapse);
    let state = Store::isolated(&path).unwrap().1;
    assert_eq!(state.collapsed_groups.len(), 4);
    assert!(state.collapsed_groups.contains("group:Dev"));
    assert!(
        state
            .collapsed_groups
            .contains(&crate::explorer::group_key(Some(&shop), "Dev"))
    );
}

#[gpui::test]
fn sidebar_renaming_preserves_collapse_but_recreated_groups_open(cx: &mut TestAppContext) {
    use crate::{Removal, dialogs::Cmd::Set, explorer::Cmd::Members};
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    for action in [
        Group,
        Panel(Set(0, "Dev".into())),
        Submit,
        Collapse,
        Explore(Members(None, Some("Dev".into()), vec![], false)),
        Panel(Set(0, "Local".into())),
        Submit,
    ] {
        perform(&view, cx, action);
    }
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.settings.groups, ["Local"]);
        assert_eq!(
            s.settings.collapsed_groups,
            ["group:Local".to_owned()].into()
        );
    });
    for action in [
        Remove(Removal::Group("Local".into())),
        Submit,
        Group,
        Panel(Set(0, "Local".into())),
        Submit,
    ] {
        perform(&view, cx, action);
    }
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.settings.groups, ["Local"]);
        assert!(s.group_expanded("group:Local"));
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn sidebar_table_drag_and_order_survive_restart(root: &mut TestAppContext) {
    use crate::{explorer::Cmd, storage::Store};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tables.sqlite");
    let mut store = Store::isolated(&path).unwrap().0;
    let settings = crate::fixtures::settings();
    store.save(&settings).unwrap();
    let (view, cx) =
        root.add_window_view(move |w, cx| Workspace::from_store((store, settings), w, cx));
    let t = Target::new(0, "shop_db");
    perform(&view, cx, Use(t.clone()));
    for (name, members) in [
        ("Archive", vec!["customers".into()]),
        ("Sales", vec!["orders".into()]),
    ] {
        perform(
            &view,
            cx,
            Explore(Cmd::Move(Some(t.clone()), members, name.into())),
        );
    }
    let sales = "table-group-Sales";
    let archive = "table-group-Archive";
    let orders = "node-Tables-orders";
    let customers = "node-Tables-customers";
    let payments = "node-Tables-payments";
    let products = "node-Tables-products";
    let users = "node-Tables-users";
    let categories = "node-Tables-categories";
    click_control(cx, "toggle-table-group-Sales");
    assert!(cx.debug_bounds(orders).is_none());
    drag_sidebar(cx, sales, archive);
    assert!(bounds(cx, sales).top() < bounds(cx, archive).top());
    assert!(cx.debug_bounds(orders).is_none());
    drag_sidebar(cx, payments, sales);
    assert!(bounds(cx, orders).top() < bounds(cx, payments).top());
    drag_sidebar(cx, payments, orders);
    assert!(bounds(cx, payments).top() < bounds(cx, orders).top());
    drag_sidebar(cx, customers, "folder-Tables");
    assert!(bounds(cx, customers).top() < bounds(cx, sales).top());
    drag_sidebar(cx, users, categories);
    assert!(bounds(cx, users).top() < bounds(cx, categories).top());
    for id in [orders, products] {
        let pos = bounds(cx, id).center();
        cx.simulate_click(
            pos,
            Modifiers {
                platform: true,
                ..Default::default()
            },
        );
        cx.run_until_parked();
    }
    drag_sidebar(cx, products, archive);
    assert!(bounds(cx, archive).top() < bounds(cx, products).top());
    assert!(bounds(cx, products).top() < bounds(cx, orders).top());
    drag_sidebar(cx, orders, products);
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.tabs.is_empty());
        assert!(s.sessions[&t].history.is_empty());
        assert_eq!(s.settings.table_groups[&t.key()]["Sales"], ["payments"]);
        assert_eq!(
            s.settings.table_groups[&t.key()]["Archive"],
            ["orders", "products"]
        );
    });
    cx.update(|w, _| w.remove_window());
    drop(view);
    cx.run_until_parked();
    let (store, mut settings) = Store::isolated(&path).unwrap();
    settings.profiles[0].fixture = true;
    let (view, cx) =
        root.add_window_view(move |w, cx| Workspace::from_store((store, settings), w, cx));
    perform(&view, cx, Use(t.clone()));
    for pair in [
        users, categories, customers, sales, payments, archive, orders, products,
    ]
    .windows(2)
    {
        assert!(
            bounds(cx, pair[0]).top() < bounds(cx, pair[1]).top(),
            "{pair:?}"
        );
    }
    // A drop on another table should also move it into that table's group.
    drag_sidebar(cx, customers, orders);
    assert!(bounds(cx, orders).top() < bounds(cx, customers).top());
    drag_sidebar(cx, orders, categories);
    assert!(bounds(cx, orders).top() < bounds(cx, categories).top());
    let saved = Store::isolated(&path).unwrap().1;
    assert_eq!(
        saved.table_groups[&t.key()]["Archive"],
        ["customers", "products"]
    );
    assert_eq!(saved.table_order[&t.key()].ungrouped[1], "orders");
}

#[cfg(debug_assertions)]
#[gpui::test]
fn sidebar_table_drag_respects_schema_and_hidden_tables(cx: &mut TestAppContext) {
    use crate::explorer::Cmd;
    let (view, cx) = cx.add_window_view(Workspace::with_fixtures);
    cx.simulate_resize(gpui::size(px(1200.), px(1050.)));
    cx.run_until_parked();
    let public = Target {
        profile: 1,
        db: "commerce".into(),
        schema: "public".into(),
    };
    let analytics = Target {
        schema: "analytics".into(),
        ..public.clone()
    };
    perform(&view, cx, Collapse);
    perform(&view, cx, Use(public.clone()));
    perform(
        &view,
        cx,
        Explore(Cmd::Move(
            Some(public.clone()),
            vec!["orders".into(), "users".into(), "order_items".into()],
            "Reports".into(),
        )),
    );
    cx.update(|_, cx| {
        view.read(cx)
            .search
            .clone()
            .update(cx, |f, cx| f.set("order".into(), cx));
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("node-Tables-users").is_none());
    drag_sidebar(cx, "node-Tables-order_items", "node-Tables-orders");
    perform(&view, cx, ClearSearch);
    bounds(cx, "node-Tables-users");
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.sessions.get_mut(&public).unwrap().schemas =
                vec!["public".into(), "analytics".into()];
            cx.notify();
        })
    });
    perform(&view, cx, Use(analytics.clone()));
    drag_sidebar(cx, "node-Tables-events", "table-group-Reports");
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(
            s.settings.table_groups[&public.key()]["Reports"],
            ["order_items", "orders", "users"]
        );
        assert!(!s.settings.table_groups.contains_key(&analytics.key()));
        assert!(!s.settings.table_order.contains_key(&analytics.key()));
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn sidebar_drag_scrolls_under_a_stationary_pointer(root: &mut TestAppContext) {
    use gpui::MouseButton::Left;
    let clock = root.executor();
    let (view, cx) = root.add_window_view(Workspace::with_fixtures);
    cx.simulate_resize(gpui::size(px(1080.), px(570.)));
    cx.run_until_parked();
    let t = Target::new(0, "shop_db");
    let scroll = cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            let session = s.sessions.get_mut(&t).unwrap();
            std::sync::Arc::make_mut(&mut session.schema)
                .tables
                .extend((0..18).map(|i| format!("extra_{i}")));
            s.settings
                .table_groups
                .entry(t.key())
                .or_default()
                .insert("Reports".into(), vec![]);
            cx.notify();
            s.sidebar_scroll.clone()
        })
    });
    cx.run_until_parked();
    let area = scroll.bounds();
    let bottom = point(area.center().x, area.bottom() - px(1.));
    let top = point(area.center().x, area.top() + px(1.));
    let mods = Modifiers::default();
    let frames = |cx: &mut VisualTestContext, n| {
        for _ in 0..n {
            clock.advance_clock(std::time::Duration::from_millis(40));
            cx.update(|w, cx| w.simulate_next_frame(cx));
            cx.run_until_parked();
        }
    };
    let start = |cx: &mut VisualTestContext, id, edge| {
        let from = bounds(cx, id).center();
        assert!(area.contains(&from));
        cx.simulate_mouse_move(from, None, mods);
        cx.simulate_mouse_down(from, Left, mods);
        cx.run_until_parked();
        cx.simulate_mouse_move(from + point(px(8.), px(0.)), Left, mods);
        cx.simulate_mouse_move(edge, Left, mods);
        cx.run_until_parked();
        cx.update(|_, cx| assert!(cx.has_active_drag()));
    };
    let group = "table-group-Reports";
    let table = "node-Tables-customers";
    assert!(bounds(cx, group).top() > area.bottom());
    start(cx, table, bottom);
    frames(cx, 2);
    let first = scroll.offset().y;
    assert!(first < px(0.));
    frames(cx, 2);
    let paused = scroll.offset().y;
    assert!(paused < first);
    cx.simulate_mouse_move(area.center(), Left, mods);
    frames(cx, 2);
    assert_eq!(scroll.offset().y, paused);
    cx.simulate_mouse_move(bottom, Left, mods);
    cx.run_until_parked();
    frames(cx, 30);
    assert_eq!(scroll.offset().y, -scroll.max_offset().y);
    let dest = bounds(cx, group).center();
    assert!(area.contains(&dest));
    cx.simulate_mouse_move(dest, Left, mods);
    cx.simulate_mouse_up(dest, Left, mods);
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert_eq!(
            view.read(cx).settings.table_groups[&t.key()]["Reports"],
            ["customers"]
        )
    });
    start(cx, table, top);
    frames(cx, 3);
    let up = scroll.offset().y;
    assert!(up > -scroll.max_offset().y && up < px(0.));
    let outside = point(area.right() + px(20.), top.y);
    cx.simulate_mouse_move(outside, Left, mods);
    frames(cx, 2);
    assert_eq!(scroll.offset().y, up);
    cx.simulate_mouse_move(top, Left, mods);
    cx.run_until_parked();
    frames(cx, 2);
    let released = scroll.offset().y;
    assert!(released > up);
    cx.simulate_mouse_up(top, Left, mods);
    cx.run_until_parked();
    frames(cx, 2);
    assert_eq!(scroll.offset().y, released);
}

#[cfg(debug_assertions)]
#[gpui::test]
fn sidebar_table_drag_opens_only_the_group_hovered_continuously(root: &mut TestAppContext) {
    use gpui::MouseButton::Left;
    let clock = root.executor();
    let (view, cx) = root.add_window_view(Workspace::with_fixtures);
    cx.run_until_parked();
    let t = Target::new(0, "shop_db");
    for (name, members) in [
        (
            "Archive",
            vec!["orders".into(), "payments".into(), "products".into()],
        ),
        ("Reports", vec!["reviews".into(), "users".into()]),
        ("Sales", vec!["customers".into()]),
    ] {
        perform(
            &view,
            cx,
            Explore(crate::explorer::Cmd::Move(
                Some(t.clone()),
                members,
                name.into(),
            )),
        );
    }
    let archive = "table-group-Archive";
    let reports = "table-group-Reports";
    click_control(cx, "toggle-table-group-Archive");
    click_control(cx, "toggle-table-group-Reports");
    let mods = Modifiers::default();
    let hover = |cx: &mut VisualTestContext, group, dx, ms| {
        let pos = bounds(cx, group).center() + point(px(dx), px(0.));
        cx.simulate_mouse_move(pos, Left, mods);
        cx.run_until_parked();
        clock.advance_clock(std::time::Duration::from_millis(ms));
        cx.run_until_parked();
    };
    begin_sidebar_drag(cx, "node-Tables-customers");
    hover(cx, archive, 0., 300);
    hover(cx, reports, 0., 300);
    hover(cx, archive, 0., 300);
    assert!(cx.debug_bounds("node-Tables-orders").is_none());
    assert!(cx.debug_bounds("node-Tables-reviews").is_none());
    // Small movements within the row should not reset the dwell time.
    hover(cx, archive, 5., 220);
    cx.update(|_, cx| assert!(cx.has_active_drag()));
    finish_sidebar_drag(cx, "node-Tables-products", 0.);
    cx.update(|_, cx| {
        let s = view.read(cx);
        let groups = &s.settings.table_groups[&t.key()];
        assert_eq!(
            groups["Archive"],
            ["orders", "payments", "customers", "products"]
        );
        assert!(groups["Sales"].is_empty());
        assert!(!s.group_expanded(&crate::explorer::group_key(Some(&t), "Reports")));
    });

    // Coming from above, the top half of the first row inserts at the start.
    begin_sidebar_drag(cx, "node-Tables-categories");
    hover(cx, reports, 0., 550);
    finish_sidebar_drag(cx, "node-Tables-reviews", -7.);
    cx.update(|_, cx| {
        assert_eq!(
            view.read(cx).settings.table_groups[&t.key()]["Reports"],
            ["categories", "reviews", "users"]
        );
    });
    click_control(cx, "toggle-table-group-Reports");

    // Aborting a hover must not expand the group during the next drag.
    begin_sidebar_drag(cx, "node-Tables-customers");
    hover(cx, reports, 0., 300);
    cx.update(|w, cx| assert!(cx.stop_active_drag(w)));
    cx.run_until_parked();
    begin_sidebar_drag(cx, archive);
    hover(cx, reports, 0., 600);
    assert!(cx.debug_bounds("node-Tables-reviews").is_none());
    cx.update(|w, cx| assert!(cx.stop_active_drag(w)));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn sidebar_connection_hover_and_precise_drops_survive_restart(root: &mut TestAppContext) {
    use crate::storage::Store;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("connections.sqlite");
    let mut store = Store::isolated(&path).unwrap().0;
    let mut settings = crate::fixtures::settings();
    settings.profiles[0].online = false;
    settings
        .profiles
        .push(crate::Profile::new(2, "Sandbox", &["demo"]));
    settings.groups = vec!["Dev".into(), "Staging".into(), "QA".into()];
    settings.profiles[1].group = "Dev".into();
    settings.profiles[2].group = "Dev".into();
    store.save(&settings).unwrap();
    let clock = root.executor();
    let (view, cx) =
        root.add_window_view(move |w, cx| Workspace::from_store((store, settings), w, cx));
    perform(&view, cx, Collapse);
    let hover = |cx: &mut VisualTestContext, id, ms| {
        let pos = bounds(cx, id).center();
        cx.simulate_mouse_move(pos, gpui::MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        clock.advance_clock(std::time::Duration::from_millis(ms));
        cx.run_until_parked();
    };

    // Dragging a group reorders it without opening the other group.
    begin_sidebar_drag(cx, "group-QA");
    hover(cx, "group-Dev", 550);
    assert!(cx.debug_bounds("profile-1").is_none());
    finish_sidebar_drag(cx, "group-Dev", 7.);
    assert!(bounds(cx, "group-Dev").top() < bounds(cx, "group-QA").top());
    assert!(bounds(cx, "group-QA").top() < bounds(cx, "group-Staging").top());

    for id in ["profile-3", "profile-0"] {
        let pos = bounds(cx, id).center();
        cx.simulate_click(
            pos,
            Modifiers {
                platform: true,
                ..Default::default()
            },
        );
        cx.run_until_parked();
    }
    begin_sidebar_drag(cx, "profile-3");
    hover(cx, "group-Staging", 300);
    hover(cx, "group-Dev", 300);
    assert!(cx.debug_bounds("profile-1").is_none());
    hover(cx, "group-Dev", 220);
    bounds(cx, "profile-1");
    finish_sidebar_drag(cx, "profile-1", -7.);
    for pair in ["profile-0", "profile-3", "profile-1", "profile-2"].windows(2) {
        assert!(bounds(cx, pair[0]).top() < bounds(cx, pair[1]).top());
    }
    begin_sidebar_drag(cx, "profile-2");
    finish_sidebar_drag(cx, "profile-0", 7.);
    cx.update(|w, _| w.remove_window());
    drop(view);
    cx.run_until_parked();

    let saved = Store::isolated(&path).unwrap();
    let (view, cx) = root.add_window_view(move |w, cx| Workspace::from_store(saved, w, cx));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.settings.groups, ["Dev", "QA", "Staging"]);
        assert!(s.group_expanded("group:Dev"));
        assert!(!s.group_expanded("group:Staging"));
        assert!(
            s.settings
                .profiles
                .iter()
                .all(|p| p.group == "Dev" && !p.online)
        );
        assert_eq!(s.sidebar_profiles(), [0, 2, 3, 1]);
    });
}
