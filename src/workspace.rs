use super::*;

impl Workspace {
    pub(super) fn new(w: &mut Window, cx: &mut Cx) -> Self {
        let mut settings = if cfg!(test) {
            Settings::default()
        } else {
            Settings::load()
        };
        settings.profiles[0].online = true;
        let target = Target::new(0, &settings.profiles[0].databases[0]);
        let focus = cx.focus_handle();
        focus.focus(w, cx);
        let search = Field::new(cx, "", "Search objects", false);
        let history_search = Field::new(cx, "", "Search SQL and messages", false);
        for field in [&search, &history_search] {
            cx.observe(field, |_, _, cx| cx.notify()).detach()
        }
        let mut app = Self {
            logos: ui::ProviderLogos::new(cx),
            settings,
            focus,
            search,
            history_search,
            sessions: HashMap::new(),
            tabs: vec![
                Tab::new(1, target.clone(), "Query 1", db::RECENT.trim(), None, cx),
                Tab::new(2, target.clone(), "orders", "", Some("orders".into()), cx),
                Tab::new(
                    3,
                    target.clone(),
                    "customers",
                    "",
                    Some("customers".into()),
                    cx,
                ),
            ],
            active: 0,
            serial: 3,
            query_number: 1,
            sidebar: true,
            opened: HashSet::from(["p0".into(), target.key(), format!("{}Tables", target.key())]),
            selected_node: format!("{}orders", target.key()),
            editor_height: None,
            drag: None,
            menu: None,
            dialog: None,
            busy: None,
            notice: String::new(),
            notice_id: 0,
            theme: Theme::new(true),
            tab_scroll: ScrollHandle::new(),
        };
        app.run(db::RECENT.into(), app.first(), false, cx);
        app
    }
    pub(super) fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }
    pub(super) fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }
    pub(super) fn first(&self) -> Page {
        Page {
            size: self.settings.limit,
            ..Default::default()
        }
    }
    pub(super) fn profile(&self) -> &Profile {
        &self.settings.profiles[self.tab().target.profile]
    }
    pub(super) fn session(&self) -> Option<&Session> {
        self.sessions.get(&self.tab().target)
    }
    pub(super) fn persist(&mut self, cx: &mut Cx) {
        if let Err(e) = self.settings.save() {
            self.toast(e.to_string(), cx)
        }
    }
    pub(super) fn toast(&mut self, msg: impl Into<String>, cx: &mut Cx) {
        self.notice = msg.into();
        self.notice_id += 1;
        let id = self.notice_id;
        cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(3))
                .await;
            let _ = view.update(cx, |s, cx| {
                if s.notice_id == id {
                    s.notice.clear();
                    cx.notify()
                }
            });
        })
        .detach();
        cx.notify();
    }
    pub(super) fn ensure_db(&mut self, target: &Target) -> anyhow::Result<()> {
        if !self.sessions.contains_key(target) {
            let count = if self.settings.empty.contains(&target.key()) {
                0
            } else if target.profile == 0 {
                2256
            } else {
                256
            };
            let db = db::open(count, target.analytics)?;
            self.sessions.insert(
                target.clone(),
                Session {
                    schema: db::catalog(&db)?,
                    db: Some(db),
                    ..Default::default()
                },
            );
        }
        Ok(())
    }
    pub(super) fn run(&mut self, sql: String, page: Page, keep: bool, cx: &mut Cx) {
        if self.busy.is_some() {
            self.toast("A query is already running", cx);
            return;
        }
        let target = self.tab().target.clone();
        if !self.profile().online {
            self.toast("Connect this profile first", cx);
            return;
        }
        if let Err(e) = self.ensure_db(&target) {
            self.toast(e.to_string(), cx);
            return;
        }
        let db = self.sessions.get_mut(&target).unwrap().db.take().unwrap();
        let id = self.tab().id;
        let flag = Arc::new(AtomicBool::new(false));
        self.busy = Some(flag.clone());
        let task = cx.background_executor().spawn(async move {
            let result = db::execute(&db, &sql, page, flag);
            let schema = db::catalog(&db);
            (db, sql, result, schema)
        });
        cx.spawn(async move |view, cx| {
            let (db, sql, result, schema) = task.await;
            let _ = view.update(cx, |s, cx| {
                s.busy = None;
                let session = s.sessions.get_mut(&target).unwrap();
                session.transaction = !db.is_autocommit();
                session.db = Some(db);
                if let Ok(schema) = schema {
                    session.schema = schema
                }
                let info = match &result {
                    Ok(o) => format!("{}  ·  {:.1} ms", o.info, o.elapsed),
                    Err(e) => e.to_string(),
                };
                let text = match &result {
                    Ok(o) if !o.source.is_empty() && sql.trim() == o.source.trim() => {
                        o.executed.clone()
                    }
                    _ => sql,
                };
                session.history.insert(
                    0,
                    Log {
                        sql: text,
                        info: info.clone(),
                        error: result.is_err(),
                    },
                );
                session.history.truncate(300);
                if let Some(tab) = s.tabs.iter_mut().find(|t| t.id == id && t.target == target) {
                    match result {
                        Ok(data) => {
                            tab.error.clear();
                            if !keep {
                                if tab.data.source != data.source
                                    || tab.data.cols.len() != data.cols.len()
                                {
                                    tab.hidden.clear()
                                }
                                tab.messages = data.cols.is_empty();
                                tab.data = data;
                                tab.selected = None;
                                tab.scroll.scroll_to_item(0, ScrollStrategy::Top);
                            } else {
                                tab.log = true;
                            }
                        }
                        Err(e) => {
                            tab.error = e.to_string();
                            tab.messages = true;
                        }
                    }
                }
                if s.tab().id != id && s.tab().table.is_some() {
                    s.refresh(cx);
                } else if keep && s.tab().id == id && s.tab().target == target {
                    if !s.tab().error.is_empty() {
                        s.toast(info, cx)
                    } else if !s.tab().data.source.is_empty() {
                        s.refresh(cx)
                    } else {
                        s.toast(info, cx)
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn refresh(&mut self, cx: &mut Cx) {
        let tab = self.tab();
        if !tab.data.source.is_empty() {
            self.run(tab.data.source.clone(), tab.data.page.clone(), false, cx)
        } else if let Some(t) = &tab.table {
            self.run(select(t), self.first(), false, cx)
        }
    }
    pub(super) fn repage(&mut self, page: Page, cx: &mut Cx) {
        if !self.tab().data.source.is_empty() {
            self.run(self.tab().data.source.clone(), page, false, cx)
        }
    }
    pub(super) fn activate(&mut self, i: usize, cx: &mut Cx) {
        self.active = i;
        self.tab_scroll.scroll_to_item(i);
        if let Some(name) = self.tab().table.clone() {
            self.selected_node = format!("{}{name}", self.tab().target.key());
            if self.busy.is_none() {
                self.refresh(cx)
            }
        }
    }
    pub(super) fn query(&mut self, target: Target, title: String, sql: String, cx: &mut Cx) {
        self.serial += 1;
        let title = if title.is_empty() {
            self.query_number += 1;
            format!("Query {}", self.query_number)
        } else {
            title
        };
        self.tabs
            .push(Tab::new(self.serial, target, &title, &sql, None, cx));
        self.activate(self.tabs.len() - 1, cx);
    }
    pub(super) fn popup(&mut self, w: &Window, entries: Vec<(String, Action)>) {
        if !entries.is_empty() {
            self.menu = Some(Menu {
                pos: w.mouse_position(),
                entries,
                index: 0,
            })
        }
    }
    pub(super) fn action(&mut self, action: Action, w: &mut Window, cx: &mut Cx) {
        self.menu = None;
        if self.editing_row().is_some() && !matches!(action, Submit | Cancel) {
            self.panel_action(Submit, w, cx);
            cx.notify();
            return;
        }
        let target = self.tab().target.clone();
        let profile = target.profile;
        let editor = self.tab().editor.clone();
        let out = &self.tab().data;
        if self.busy.is_some()
            && matches!(
                action,
                Inline(..)
                    | Edit(..)
                    | Delete(_)
                    | Filter(_)
                    | Confirm(..)
                    | SortMenu
                    | Columns
                    | PageMenu
                    | Export
                    | Use(_)
            )
        {
            self.toast("Wait for the running statement or press Stop", cx);
            return;
        }
        if matches!(
            action,
            Table(..) | Switch(_) | Close(_) | Open(..) | History | TargetQuery(..)
        ) {
            self.focus.focus(w, cx)
        }
        let mut page = out.page.clone();
        match action {
            Inline(r, c) => {
                self.panel_action(Edit(Some(r), c), w, cx);
                if let Some(d) = self.dialog.as_mut()
                    && self.tabs[self.active].hidden.is_empty()
                {
                    d.option = true;
                    for (_, f) in &d.fields {
                        cx.observe(f, |_, _, cx| cx.notify()).detach()
                    }
                }
            }
            TargetQuery(t, name, sql) => self.query(t, name, sql, cx),
            ClearSearch => self.search.update(cx, |f, cx| f.set(String::new(), cx)),
            NewQuery => {
                self.query(target, "".into(), "".into(), cx);
                self.tab().editor.read(cx).focus.clone().focus(w, cx);
            }
            Open(title, sql) => self.query(target, title, sql, cx),
            History => {
                if let Some(i) = self
                    .tabs
                    .iter()
                    .position(|t| t.history && t.target == target)
                {
                    self.activate(i, cx)
                } else {
                    self.query(target, "Query History".into(), "".into(), cx);
                    self.tab_mut().history = true
                }
            }
            Table(t, name, structure) => {
                if let Some(i) = self
                    .tabs
                    .iter()
                    .position(|tab| tab.table.as_ref() == Some(&name) && tab.target == t)
                {
                    self.activate(i, cx)
                } else {
                    self.serial += 1;
                    self.tabs
                        .push(Tab::new(self.serial, t, &name, "", Some(name.clone()), cx));
                    self.activate(self.tabs.len() - 1, cx)
                }
                self.tab_mut().structure = structure;
            }
            Design(v) => self.tab_mut().structure = v,
            ViewSql => {
                let sql = if let Some(t) = &self.tab().table {
                    select(t)
                } else {
                    out.executed.clone()
                };
                self.query(target, String::new(), sql, cx)
            }
            Switch(i) => self.activate(i, cx),
            Close(i) => {
                if self.tabs.len() == 1 {
                    self.query(target, String::new(), String::new(), cx);
                }
                self.tabs.remove(i);
                let current = self
                    .active
                    .saturating_sub(usize::from(i < self.active))
                    .min(self.tabs.len() - 1);
                self.activate(current, cx);
            }
            Toggle(k) => {
                if !self.opened.remove(&k) {
                    self.opened.insert(k);
                }
            }
            Collapse => self.opened.clear(),
            Sidebar => self.sidebar = !self.sidebar,
            ToggleTheme => {
                self.settings.dark = Some(!self.theme.dark);
                self.persist(cx)
            }
            Dense => {
                self.settings.dense = !self.settings.dense;
                self.persist(cx)
            }
            FontSize(n) => {
                self.settings.font = (self.settings.font + n as f32).clamp(11., 24.);
                self.persist(cx)
            }
            Connect(i) => {
                let p = &mut self.settings.profiles[i];
                p.online = !p.online;
                if p.online {
                    self.opened.insert(format!("p{i}"));
                } else {
                    self.opened.remove(&format!("p{i}"));
                }
            }
            Use(t) => {
                self.settings.profiles[t.profile].online = true;
                self.opened.extend([
                    format!("p{}", t.profile),
                    t.key(),
                    format!("{}Tables", t.key()),
                ]);
                if let Err(e) = self.ensure_db(&t) {
                    self.toast(e.to_string(), cx)
                }
                if self.tab().table.is_some() || self.tab().history {
                    self.query(t, String::new(), String::new(), cx)
                } else {
                    let tab = self.tab_mut();
                    tab.target = t;
                    tab.data = Output::default();
                    tab.error.clear();
                    tab.selected = None;
                    tab.hidden.clear();
                    tab.messages = false;
                }
            }
            PickProfile => self.popup(
                w,
                self.settings
                    .profiles
                    .iter()
                    .enumerate()
                    .map(|(i, p)| (p.name.clone(), Use(Target::new(i, &p.databases[0]))))
                    .collect(),
            ),
            PickDb => {
                let mut entries: Vec<_> = self
                    .profile()
                    .databases
                    .iter()
                    .map(|d| (d.clone(), Use(Target::new(profile, d))))
                    .collect();
                entries.push(("+  New Database".into(), Database(profile)));
                self.popup(w, entries)
            }
            PickSchema => self.popup(
                w,
                vec![
                    (
                        "public".into(),
                        Use(Target {
                            analytics: false,
                            ..target.clone()
                        }),
                    ),
                    (
                        "analytics".into(),
                        Use(Target {
                            analytics: true,
                            ..target
                        }),
                    ),
                ],
            ),
            Run | Explain => {
                let field = editor.read(cx);
                let mut sql = if field.selection().is_empty() {
                    field.value.clone()
                } else {
                    field.selection().to_owned()
                };
                if matches!(action, Explain) {
                    sql = format!("EXPLAIN QUERY PLAN {sql}")
                }
                self.run(sql, self.first(), false, cx)
            }
            RunMenu => self.popup(
                w,
                vec![
                    ("Run selection or all".into(), Run),
                    ("Explain Query Plan".into(), Explain),
                    ("Format SQL".into(), Format),
                ],
            ),
            Stop => {
                if let Some(flag) = &self.busy {
                    flag.store(true, Ordering::Relaxed)
                }
            }
            Format => editor.update(cx, |f, cx| {
                let sql = sqlformat::format(
                    &f.value,
                    &sqlformat::QueryParams::None,
                    sqlformat::FormatOptions {
                        uppercase: true,
                        indent: sqlformat::Indent::Spaces(4),
                        ..Default::default()
                    },
                );
                f.set(sql, cx)
            }),
            Transaction => self.popup(
                w,
                if self.session().is_some_and(|s| s.transaction) {
                    vec![
                        ("Commit".into(), Sql("COMMIT;".into())),
                        ("Roll Back".into(), Sql("ROLLBACK;".into())),
                    ]
                } else {
                    vec![("Start Transaction".into(), Sql("BEGIN TRANSACTION;".into()))]
                },
            ),
            Sql(sql) => self.run(sql, self.first(), true, cx),
            Refresh => self.refresh(cx),
            Page(index) => {
                page.index = index;
                self.repage(page, cx)
            }
            Limit(0) => self.panel_action(Limit(0), w, cx),
            Limit(n) => {
                self.settings.limit = n;
                self.persist(cx);
                page.index = 0;
                page.size = n;
                self.repage(page, cx)
            }
            PageMenu => {
                let mut items: Vec<_> = [25, 50, 100, 250, 500, 1000, 5000, 10000]
                    .into_iter()
                    .map(|n| (format!("{n} per page"), Limit(n)))
                    .collect();
                items.push(("Custom…".into(), Limit(0)));
                self.popup(w, items)
            }
            ClearFilter => {
                page.filter.clear();
                page.field = None;
                page.index = 0;
                self.repage(page, cx)
            }
            SortMenu => self.popup(
                w,
                out.cols
                    .iter()
                    .enumerate()
                    .map(|(i, c)| (c.name.clone(), Sort(i)))
                    .collect(),
            ),
            Sort(i) => {
                page.sort = Some((i, page.sort == Some((i, false))));
                page.index = 0;
                self.repage(page, cx)
            }
            Columns => {
                let mut items: Vec<_> = out
                    .cols
                    .iter()
                    .enumerate()
                    .map(|(i, c)| {
                        (
                            format!(
                                "{} {}",
                                if self.tab().hidden.contains(&i) {
                                    "  "
                                } else {
                                    "✓"
                                },
                                c.name
                            ),
                            Hide(i),
                        )
                    })
                    .collect();
                items.push(("Reset Columns".into(), ResetColumns));
                self.popup(w, items);
            }
            Hide(i) => {
                let tab = self.tab_mut();
                if !tab.hidden.remove(&i) && tab.hidden.len() + 1 < tab.data.cols.len() {
                    tab.hidden.insert(i);
                }
            }
            ResetColumns => {
                self.tab_mut().hidden.clear();
                self.settings.widths.clear();
                self.persist(cx)
            }
            Log => self.tab_mut().log = !self.tab().log,
            Full => self.tab_mut().expanded = !self.tab().expanded,
            Messages(v) => self.tab_mut().messages = v,
            Copy(v) => {
                cx.write_to_clipboard(ClipboardItem::new_string(v));
                self.toast("Copied", cx)
            }
            Import => self.import(cx),
            ExportAs(json, all) => self.export(json, all, cx),
            Noop => {}
            other => self.panel_action(other, w, cx),
        }
        cx.notify();
    }
    pub(super) fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Cx) {
        let k = &e.keystroke;
        let cmd = k.modifiers.platform || k.modifiers.control;
        let action = if let Some(menu) = &mut self.menu {
            let n = menu.entries.len();
            match k.key.as_str() {
                "up" => {
                    menu.index = (menu.index + n - 1) % n;
                    Noop
                }
                "down" => {
                    menu.index = (menu.index + 1) % n;
                    Noop
                }
                "enter" => menu.entries[menu.index].1.clone(),
                _ => Cancel,
            }
        } else if let Some(dialog) = &self.dialog {
            match k.key.as_str() {
                "escape" => Cancel,
                "enter" | "s" if k.key == "enter" || cmd => Submit,
                "tab" => {
                    let fields = &dialog.fields;
                    if !fields.is_empty() {
                        let n = fields.len();
                        let idx = fields
                            .iter()
                            .position(|(_, f)| f.read(cx).focus.is_focused(w))
                            .unwrap_or(0);
                        fields[(idx + if k.modifiers.shift { n - 1 } else { 1 }) % n]
                            .1
                            .read(cx)
                            .focus
                            .clone()
                            .focus(w, cx);
                    }
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                _ => return,
            }
        } else if cmd {
            match k.key.as_str() {
                "j" | "t" => NewQuery,
                "enter" if self.tab().table.is_none() && !self.tab().history => Run,
                "s" => Save,
                "w" => Close(self.active),
                "b" => Sidebar,
                "," => Preferences,
                "k" => {
                    self.sidebar = true;
                    self.search.read(cx).focus.clone().focus(w, cx);
                    cx.notify();
                    return;
                }
                "c" if self.tab().selected.is_some() => {
                    let (r, c) = self.tab().selected.unwrap();
                    Copy(self.tab().data.visible(r, c))
                }
                "q" => {
                    cx.quit();
                    return;
                }
                _ => return,
            }
        } else {
            match k.key.as_str() {
                "escape" => {
                    self.search.update(cx, |f, cx| f.set(String::new(), cx));
                    self.focus.focus(w, cx);
                    self.tab_mut().selected = None;
                    Noop
                }
                "enter"
                    if self.selected_node.starts_with('p')
                        && self.selected_node[1..].parse::<usize>().is_ok_and(|i| {
                            self.settings.profiles.get(i).is_some_and(|p| !p.online)
                        }) =>
                {
                    Connect(self.selected_node[1..].parse().unwrap())
                }
                "enter" if self.tab().selected.is_some() => {
                    let (r, c) = self.tab().selected.unwrap();
                    Inline(r, c)
                }
                _ => return,
            }
        };
        if !matches!(action, Noop) {
            self.action(action, w, cx)
        }
        cx.notify();
        cx.stop_propagation();
    }
}
