use crate::{Action, Action::*, Target, Workspace};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, point, px};

fn perform(view: &Entity<Workspace>, cx: &mut VisualTestContext, action: Action) {
    cx.update(|w, cx| view.update(cx, |s, cx| s.action(action, w, cx)));
    cx.run_until_parked();
}

#[cfg(debug_assertions)]
fn bounds(cx: &mut VisualTestContext, name: &'static str) -> gpui::Bounds<gpui::Pixels> {
    cx.debug_bounds(name)
        .unwrap_or_else(|| panic!("Missing {name}"))
}

#[cfg(debug_assertions)]
#[gpui::test]
fn table_switch_keeps_its_frame_and_hit_targets(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    let layout = |cx: &mut VisualTestContext| {
        ["view-switch", "view-Data", "view-Structure"].map(|key| bounds(cx, key))
    };
    let original = layout(cx);
    assert_eq!(original[0].size, gpui::size(px(178.), px(30.)));
    for i in [2, 1, 2, 1] {
        cx.simulate_click(original[i].center(), Modifiers::default());
        cx.run_until_parked();
        cx.update(|_, cx| assert_eq!(view.read(cx).tab().structure, i == 2));
        assert_eq!(layout(cx), original);
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn double_click_edits_one_cell_without_moving_the_grid(cx: &mut TestAppContext) {
    use gpui::{MouseButton::Left, MouseDownEvent};
    let (view, cx) = cx.add_window_view(Workspace::new);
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
    let (view, cx) = cx.add_window_view(Workspace::new);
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
fn grid_tools_keep_menu_position_and_skip_hidden_fields(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::new);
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
        assert_eq!(tab.data.page.sort, Some((0, true)));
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
    let (view, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.action(FilterValue(3, "paid".into()), w, cx);
            assert!(s.busy.is_some());
            s.action(ClearFilter, w, cx);
        })
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let t = view.read(cx).tab();
        assert!(t.filter.is_none());
        assert!(t.data.page.filter.is_empty());
        assert_eq!(t.data.total, 2256);
    });
}

#[gpui::test]
fn saved_selection_tracks_the_record_and_distinguishes_sql_null(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::new);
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

fn sidebar_color(cx: &mut VisualTestContext, y: f32, color: gpui::Rgba) -> bool {
    cx.update(|w, _| {
        let scale = w.scale_factor();
        let p = point(
            gpui::ScaledPixels(115. * scale),
            gpui::ScaledPixels(y * scale),
        );
        w.painted_quads().iter().any(|quad| {
            quad.bounds.contains(&p) && quad.background.as_solid() == Some(color.into())
        })
    })
}

#[gpui::test]
fn sidebar_hover_without_scrolling(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    let theme = cx.update(|_, cx| view.read(cx).theme);
    assert!(sidebar_color(cx, 346., theme.selected));
    cx.simulate_mouse_move(point(px(115.), px(282.)), None, Modifiers::default());
    cx.run_until_parked();
    assert!(sidebar_color(cx, 282., theme.hover));
    cx.simulate_mouse_move(point(px(115.), px(315.)), None, Modifiers::default());
    cx.run_until_parked();
    assert!(!sidebar_color(cx, 282., theme.hover));
    assert!(sidebar_color(cx, 315., theme.hover));
}

#[gpui::test]
fn sidebar_click_without_scrolling(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    let theme = cx.update(|_, cx| view.read(cx).theme);
    let customers = point(px(115.), px(282.));
    cx.simulate_mouse_move(customers, None, Modifiers::default());
    cx.simulate_click(customers, Modifiers::default());
    cx.run_until_parked();
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().title, "customers"));
    assert!(sidebar_color(cx, 282., theme.selected));
    let tables = point(px(115.), px(218.));
    cx.simulate_click(tables, Modifiers::default());
    cx.run_until_parked();
    assert!(!sidebar_color(cx, 282., theme.selected));
    cx.simulate_click(tables, Modifiers::default());
    cx.run_until_parked();
    assert!(sidebar_color(cx, 282., theme.selected));
}
#[gpui::test]
fn create_and_alter_table(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::new);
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
#[gpui::test]
fn connections_and_preferences(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    perform(&view, cx, NewConnection);
    perform(&view, cx, Provider(3));
    perform(&view, cx, Submit);
    cx.update(|_, cx| assert_eq!(view.read(cx).profile().kind, "SQLite"));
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
        assert_eq!(
            s.settings.saved[&s.tab().target.key()]["demo"],
            crate::db::RECENT
        );
        let stored = serde_json::to_string(&s.settings).unwrap();
        let restored: crate::Settings = serde_json::from_str(&stored).unwrap();
        assert!(!restored.profiles.last().unwrap().online);
    });
}
#[gpui::test]
fn confirm_removal_in_the_selected_database(cx: &mut TestAppContext) {
    use crate::Removal;
    let (view, cx) = cx.add_window_view(Workspace::new);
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
    let (view, cx) = cx.add_window_view(Workspace::new);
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

#[gpui::test]
fn navigate_orders_and_filter(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    cx.simulate_click(point(px(453.), px(72.)), Modifiers::default());
    cx.run_until_parked();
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
    let (view, cx) = cx.add_window_view(Workspace::new);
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
            analytics: true,
        }),
    );
    perform(
        &view,
        cx,
        Table(
            Target {
                profile: 1,
                db: "commerce".into(),
                analytics: true,
            },
            "events".into(),
            false,
        ),
    );
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.total, 2));
}

#[gpui::test]
fn structure_switch_draft_and_shortcuts(cx: &mut TestAppContext) {
    use crate::design::Cmd;
    let (view, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    perform(&view, cx, Switch(1));
    cx.simulate_click(point(px(399.), px(115.)), Modifiers::default());
    cx.run_until_parked();
    cx.update(|_, cx| assert!(view.read(cx).tab().structure));
    perform(&view, cx, SchemaEdit(Cmd::Add));
    cx.simulate_keystrokes("m e m o");
    cx.simulate_click(point(px(314.), px(115.)), Modifiers::default());
    cx.run_until_parked();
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
    let (view, cx) = cx.add_window_view(Workspace::new);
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
    perform(&view, cx, Submit);
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.profile().kind, "PostgreSQL");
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
