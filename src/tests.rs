use crate::{Action, Action::*, Target, Workspace};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, point, px};

fn perform(view: &Entity<Workspace>, cx: &mut VisualTestContext, action: Action) {
    cx.update(|w, cx| view.update(cx, |s, cx| s.action(action, w, cx)));
    cx.run_until_parked();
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
    cx.simulate_keystrokes("t a s k s enter");
    cx.run_until_parked();
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().title, "tasks"));
    perform(&view, cx, Design(true));
    perform(&view, cx, Alter(crate::Change::Add));
    cx.simulate_keystrokes("n o t e enter");
    cx.update(|_, cx| {
        assert_eq!(
            view.read(cx).dialog.as_ref().unwrap().title,
            "Apply Changes"
        )
    });
    perform(&view, cx, Submit);
    cx.update(|_, cx| assert_eq!(view.read(cx).tab().data.cols[2].name, "note"));
    perform(&view, cx, Design(false));
    perform(&view, cx, Edit(None, 0));
    cx.simulate_keystrokes("tab t e s t enter");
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
