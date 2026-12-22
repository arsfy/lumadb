use super::*;
use anyhow::{Context as _, Result, bail, ensure};

impl Dialog {
    pub(super) fn new(kind: Form, title: &str, button: &str) -> Self {
        Self {
            kind,
            title: title.into(),
            button: button.into(),
            fields: vec![],
            info: String::new(),
            error: String::new(),
            option: false,
            page: 0,
            advanced: false,
            offset: Default::default(),
            focused: None,
            transfer: None,
        }
    }
    pub(super) fn field(&mut self, label: &str, value: &str, cx: &mut App) {
        self.fields
            .push((label.into(), Field::new(cx, value, "", false)));
    }
    pub(super) fn values(&self, cx: &App) -> Vec<String> {
        self.fields
            .iter()
            .map(|(_, f)| f.read(cx).value.clone())
            .collect()
    }
}
fn profile_dialog(existing: Option<usize>, p: Profile, cx: &mut App) -> Dialog {
    let mut d = Dialog::new(
        Form::Profile(existing, p.kind.clone()),
        &format!(
            "{} · {}",
            if existing.is_some() {
                "Edit Connection"
            } else {
                "New Connection"
            },
            p.kind
        ),
        if existing.is_some() {
            "Save Changes"
        } else {
            "Create Connection"
        },
    );
    d.field("Connection name", &p.name, cx);
    d.field("Database", &p.databases[0], cx);
    d.field("Connection group", &p.group, cx);
    let opt = |k: &str, fallback: &str| {
        p.options
            .get(k)
            .cloned()
            .unwrap_or_else(|| fallback.to_owned())
    };
    if p.kind == "SQLite" {
        d.field("Database file", &opt("Database file", &p.databases[0]), cx);
        d.field("Access mode", &opt("Access mode", "Read / Write"), cx);
        d.field("Timeout", &opt("Timeout", "30"), cx);
    } else {
        d.field("Host", &p.host, cx);
        d.field("Port", &p.port, cx);
        d.field("Username", &p.user, cx);
        d.field("Password", "", cx);
        d.fields[6].1.update(cx, |f, _| {
            f.hint = "Use a demo password".into();
            f.masked = true;
        });
        for (label, default) in [
            match p.kind.as_str() {
                "PostgreSQL" => ("Schema", "public"),
                "Redis" => ("Client name", ""),
                "MongoDB" => ("Authentication database", "admin"),
                _ => ("Character Set", "utf8mb4"),
            },
            (
                "SSL mode",
                if matches!(p.kind.as_str(), "Redis" | "MongoDB") {
                    "Disabled"
                } else {
                    "Preferred"
                },
            ),
            ("Timeout", "30"),
        ] {
            d.field(
                label,
                p.options.get(label).map_or(default, String::as_str),
                cx,
            );
        }
    }
    d.info =
        "This demo uses sample data. It never contacts a server or saves your password.".into();
    d.option = p.online;
    d
}
fn check_profile(kind: &str, vals: &[String]) -> Result<()> {
    ensure!(!vals[0].trim().is_empty(), "Enter a connection name");
    let file = kind == "SQLite";
    if file {
        ensure!(
            !vals[3].trim().is_empty(),
            "Enter a file name or choose a file"
        );
    } else {
        let host = vals[3].trim();
        ensure!(
            !host.is_empty()
                && !host.contains(['/', '@', '?', '#'])
                && !host.contains(char::is_whitespace)
                && host.matches(':').count() != 1,
            "Enter a host name or IP address without a URL scheme or port"
        );
        ensure!(
            vals[4].bytes().all(|c| c.is_ascii_digit())
                && vals[4].parse::<u16>().is_ok_and(|n| n > 0),
            "Port must be between 1 and 65535"
        );
        if !matches!(kind, "Redis" | "MongoDB") {
            ensure!(!vals[5].trim().is_empty(), "Enter a username");
        }
        if kind == "Redis" {
            ensure!(
                !vals[1].is_empty() && vals[1].bytes().all(|b| b.is_ascii_digit()),
                "Use a non-negative database index"
            );
        }
    }
    ensure!(
        vals[if file { 5 } else { 9 }]
            .parse::<u16>()
            .is_ok_and(|v| (1..=600).contains(&v)),
        "Enter a timeout of 1 to 600 seconds"
    );
    Ok(())
}

impl Workspace {
    pub(super) fn panel_action(&mut self, a: Action, w: &mut Window, cx: &mut Cx) {
        let tab = self.tab();
        let out = &tab.data;
        let dialog = match a {
            Cancel => {
                self.dialog = None;
                self.focus.focus(w, cx);
                return;
            }
            Submit
                if self
                    .dialog
                    .as_ref()
                    .is_some_and(|d| d.transfer.is_some() && d.page < 2) =>
            {
                self.transfer_next(cx);
                return;
            }
            Submit => {
                if let Some(mut d) = self.dialog.take() {
                    if let Err(e) = self.submit(&d, w, cx) {
                        d.error = e.to_string();
                        self.dialog = Some(d)
                    } else if self.dialog.is_none() {
                        self.focus.focus(w, cx)
                    }
                }
                return;
            }
            Check => {
                if let Some(d) = self.dialog.as_mut() {
                    let Form::Profile(_, kind) = &d.kind else {
                        return;
                    };
                    match check_profile(kind, &d.values(cx)) {
                        Ok(()) => {
                            d.error.clear();
                            d.info = "Settings valid  ·  Demo only, no network request".into()
                        }
                        Err(e) => d.error = e.to_string(),
                    }
                }
                return;
            }
            OptionToggle => {
                if let Some(d) = self.dialog.as_mut() {
                    if let Some(t) = d.transfer.as_mut() {
                        t.changed = true;
                    }
                    d.option = !d.option
                }
                return;
            }
            Preferences => Dialog::new(Form::Prefs, "Preferences", "Done"),
            NewConnection => Dialog::new(Form::Providers, "New Connection", ""),
            Provider(i) => {
                let mut p = Profile::new(
                    i,
                    PROVIDERS[i].0,
                    &[if PROVIDERS[i].0 == "Redis" {
                        "0"
                    } else {
                        "demo"
                    }],
                );
                p.online = true;
                if let Some(d) = self
                    .dialog
                    .as_ref()
                    .filter(|d| matches!(d.kind, Form::Providers))
                {
                    p.group = d.info.clone();
                }
                profile_dialog(None, p, cx)
            }
            Profile(i) | Duplicate(i) => {
                let mut p = self.settings.profiles[i].clone();
                let duplicate = matches!(a, Duplicate(_));
                if duplicate {
                    p.name.push_str(" copy");
                    p.online = false;
                }
                profile_dialog((!duplicate).then_some(i), p, cx)
            }
            Info(i) => {
                let p = &self.settings.profiles[i];
                let mut d = Dialog::new(Form::Info(i), "Connection Info", "Done");
                d.field("Database", &p.databases[0], cx);
                d
            }
            Database(i) => {
                let p = &self.settings.profiles[i];
                let mut d = Dialog::new(Form::Database(i), "New Database", "Create Database");
                d.field(
                    if p.kind == "Redis" {
                        "Database index"
                    } else {
                        "Database Name"
                    },
                    "",
                    cx,
                );
                d.fields[0]
                    .1
                    .update(cx, |f, _| f.hint = "Enter database name".into());
                for (k, v) in dialogs::database_options(p) {
                    d.field(k, v, cx);
                }
                d
            }
            Group => {
                if let Err(e) =
                    self.explore(explorer::Cmd::Members(None, None, vec![], false), w, cx)
                {
                    self.toast(e.to_string(), cx);
                }
                return;
            }
            Save => {
                if tab.table.is_some() || tab.history {
                    self.toast("Select a query tab to save SQL", cx);
                    return;
                }
                let mut d = Dialog::new(Form::Save, "Save Query", "Save");
                d.field("Query name", &tab.title, cx);
                d.info="Queries are saved on this device. Open them from the Queries folder in the sidebar.".into();
                d
            }
            Remove(object) => Dialog::new(
                Form::Remove(object.clone()),
                object.title(),
                object.button(),
            ),
            DuplicateTable(t, name) => {
                let mut d = Dialog::new(
                    Form::DuplicateTable(t, name.clone()),
                    "Duplicate Table",
                    "Duplicate",
                );
                d.field("New table name", &format!("{name}_copy"), cx);
                d.option = true;
                d
            }
            Rename(t, name) => {
                let mut d = Dialog::new(Form::Rename(t, name.clone()), "Rename Table", "Rename");
                d.field("New table name", &name, cx);
                d
            }
            Delete(r) => match row_edit::delete_sql(out, r) {
                Ok(sql) => {
                    let mut d = Dialog::new(Form::Confirm(r, sql.clone()), "Delete Row", "Delete");
                    d.info = sql;
                    d
                }
                Err(e) => {
                    self.toast(e.to_string(), cx);
                    return;
                }
            },
            Export | Import => {
                if matches!(a, Export)
                    && out.cols.is_empty()
                    && (tab.table.is_some()
                        || tab.history
                        || tab.editor.read(cx).value.trim().is_empty())
                {
                    self.toast("Run a query before exporting", cx);
                    return;
                }
                self.transfer_dialog(matches!(a, Import), cx)
            }
            _ => return,
        };
        self.show_dialog(dialog, w, cx)
    }
    pub(super) fn show_dialog(&mut self, dialog: Dialog, w: &mut Window, cx: &mut Cx) {
        if let Some((_, field)) = dialog
            .tab_order()
            .first()
            .and_then(|&i| dialog.fields.get(i))
        {
            if matches!(
                dialog.kind,
                Form::Rename(..) | Form::DuplicateTable(..) | Form::Save | Form::Profile(..)
            ) {
                field.update(cx, |f, _| f.select_all());
            }
            field.read(cx).focus.clone().focus(w, cx)
        } else {
            self.focus.focus(w, cx)
        }
        for (_, f) in &dialog.fields {
            cx.observe(f, |s, field, cx| {
                if let Some(d) = s.dialog.as_mut()
                    && matches!(d.kind, Form::Save)
                    && d.fields[0].1 == field
                {
                    d.error.clear();
                }
                cx.notify()
            })
            .detach();
        }
        self.dialog = Some(dialog)
    }
    fn submit(&mut self, d: &Dialog, w: &mut Window, cx: &mut Cx) -> Result<()> {
        let vals = d.values(cx);
        let name = vals.first().map_or("", |v| v.trim());
        let target = self.tab().target.clone();
        if matches!(d.kind, Form::Save | Form::Database(_) | Form::Rename(..)) {
            ensure!(!name.is_empty(), "Enter a name")
        }
        match &d.kind {
            Form::Members(form) => self.save_members(form, name, cx)?,
            Form::Providers => bail!("Choose an engine"),
            Form::Export | Form::Import => self.submit_transfer(d, w, cx)?,
            Form::DuplicateTable(t, old) => {
                ensure!(!name.is_empty(), "Enter a table name");
                let sql = self.duplicate_sql(t, old, name, d.option)?;
                let session = self.sessions.get_mut(t).context("Connect first")?;
                let db = session.db.as_mut().context("Database busy")?;
                let tx = db.savepoint()?;
                tx.execute_batch(&sql)?;
                tx.commit()?;
                session.schema = db::catalog(db)?;
                self.action(Table(t.clone(), name.into(), false), w, cx)
            }
            Form::Info(_) | Form::Prefs => {}
            Form::Profile(index, kind) => {
                check_profile(kind, &vals)?;
                let i = index.unwrap_or(self.settings.profiles.len());
                ensure!(
                    !self
                        .settings
                        .profiles
                        .iter()
                        .enumerate()
                        .any(|(k, p)| k != i && p.name.eq_ignore_ascii_case(name)),
                    "Name already in use"
                );
                let db = if !vals[1].trim().is_empty() {
                    vals[1].trim().to_string()
                } else if kind == "SQLite" {
                    vals[3]
                        .rsplit(['/', '\\'])
                        .next()
                        .filter(|n| !n.is_empty())
                        .unwrap_or("main")
                        .to_owned()
                } else {
                    "main".into()
                };
                let group = vals[2].trim().to_string();
                if d.fields[2].0 == "New group name" {
                    ensure!(!group.is_empty(), "Enter a group name");
                    ensure!(
                        !self
                            .settings
                            .groups
                            .iter()
                            .any(|g| g.eq_ignore_ascii_case(&group)),
                        "Group already exists"
                    );
                }
                let mut databases = vec![db.clone()];
                if let Some(n) = index {
                    for old in &self.settings.profiles[*n].databases {
                        if old != &db {
                            databases.push(old.clone())
                        }
                    }
                }
                if !group.is_empty() {
                    self.opened.insert(format!("group:{group}"));
                    if !self.settings.groups.contains(&group) {
                        self.settings.groups.push(group.clone())
                    }
                }
                let p = Profile {
                    name: name.into(),
                    kind: kind.clone(),
                    databases,
                    group,
                    online: d.option,
                    options: {
                        let mut opts = index
                            .map(|i| self.settings.profiles[i].options.clone())
                            .unwrap_or_default();
                        for (k, f) in d.fields.iter().skip(if kind == "SQLite" { 3 } else { 7 }) {
                            opts.insert(k.clone(), f.read(cx).value.clone());
                        }
                        opts
                    },
                    host: if kind == "SQLite" {
                        String::new()
                    } else {
                        vals[3].trim().into()
                    },
                    port: if kind == "SQLite" {
                        String::new()
                    } else {
                        vals[4].clone()
                    },
                    user: if kind == "SQLite" {
                        String::new()
                    } else {
                        vals[5].trim().into()
                    },
                };
                let t = Target::new(i, &db);
                if index.is_none() || !self.settings.profiles[i].databases.contains(&db) {
                    self.settings.empty.insert(t.key());
                }
                if index.is_some() {
                    self.settings.profiles[i] = p
                } else {
                    self.settings.profiles.push(p)
                }
                if d.option {
                    self.ensure_db(&t)?;
                    self.opened
                        .extend([format!("p{i}"), t.key(), format!("{}Tables", t.key())]);
                    if index.is_none() {
                        self.query(t, String::new(), String::new(), cx)
                    }
                }
                self.persist(cx)
            }
            Form::Database(i) => {
                let p = &mut self.settings.profiles[*i];
                if p.kind == "Redis" {
                    ensure!(
                        name.bytes().all(|b| b.is_ascii_digit()),
                        "Use a numeric database index"
                    );
                }
                if let Some(i) = d
                    .fields
                    .iter()
                    .position(|(label, _)| label == "Connection Limit")
                {
                    ensure!(
                        d.val(i, cx).trim().parse::<i32>().is_ok_and(|v| v >= -1),
                        "Use -1 for unlimited connections or enter a nonnegative integer"
                    );
                }
                ensure!(
                    !p.databases.iter().any(|n| n == name),
                    "Database already exists"
                );
                for (k, f) in d.fields.iter().skip(1) {
                    p.options
                        .insert(format!("{name}/{k}"), f.read(cx).value.clone());
                }
                p.databases.push(name.into());
                let t = Target::new(*i, name);
                self.settings.empty.insert(t.key());
                self.action(Use(t), w, cx);
                self.persist(cx);
            }
            Form::Save => {
                let conflict = self
                    .settings
                    .saved
                    .get(&target.key())
                    .is_some_and(|s| s.contains_key(name))
                    && self.tab().saved_name.as_deref() != Some(name);
                let warning = format!("“{name}” already exists. Save again to replace it.");
                ensure!(!conflict || d.error == warning, "{warning}");
                for tab in &mut self.tabs {
                    if tab.target == target && tab.saved_name.as_deref() == Some(name) {
                        tab.saved_name = None;
                    }
                }
                self.tab_mut().saved_name = Some(name.into());
                let sql = self.tab().editor.read(cx).value.clone();
                self.settings
                    .saved
                    .entry(target.key())
                    .or_default()
                    .insert(name.into(), sql);
                self.opened.insert(format!("{}Queries", target.key()));
                self.tab_mut().title = name.into();
                self.persist(cx);
                self.toast("Query saved", cx)
            }
            Form::CloseTabs(ids) => self.close_tabs(ids, cx),
            Form::CloseDraft(i) => {
                self.tabs[*i].designer = None;
                self.action(Close(*i), w, cx);
            }
            Form::Remove(object) => self.remove_object(object, cx)?,
            Form::Confirm(row, sql) => {
                let db = self
                    .session()
                    .and_then(|s| s.db.as_ref())
                    .context("Database busy")?;
                row_edit::check_row(db, &self.tab().data, *row)?;
                self.apply_write(sql, cx)?;
                let missing = self.tab().table.as_ref().is_some_and(|name| {
                    self.session()
                        .is_some_and(|session| !session.schema.ddl.contains_key(name))
                });
                if missing {
                    self.action(Close(self.active), w, cx);
                } else if !self.tab().data.source.is_empty() {
                    self.tab_mut().log = true;
                    self.reload(cx)
                } else {
                    self.toast("Changes applied", cx)
                }
            }
            Form::Rename(t, old) => {
                let sql = format!("ALTER TABLE {} RENAME TO {};", ident(old), ident(name));
                self.rename_table(t, old, name, &sql, cx)?;
            }
        }
        Ok(())
    }
    fn rename_table(
        &mut self,
        t: &Target,
        old: &str,
        name: &str,
        sql: &str,
        cx: &mut Cx,
    ) -> Result<()> {
        ensure!(self.busy.is_none(), "Wait for the query to finish");
        let session = self.sessions.get_mut(t).context("Connect first")?;
        let db = session.db.as_ref().context("Database busy")?;
        ensure!(
            !self.tabs.iter().any(|tab| &tab.target == t
                && tab.table.as_deref() == Some(old)
                && tab.designer.as_ref().is_some_and(|d| d.dirty(cx))),
            "Apply or discard the table design before renaming it"
        );
        let start = Instant::now();
        db.execute(sql, [])?;
        session.schema = db::catalog(db)?;
        session.record_write(sql.into(), start);
        self.invalidate(t, None, cx);
        for tab in &mut self.tabs {
            if &tab.target == t && tab.table.as_deref() == Some(old) {
                tab.designer = None;
                tab.table = Some(name.into());
                tab.title = name.into();
                tab.data.source = select(name);
            }
        }
        self.rename_member(t, old, name, cx);
        self.selected_node = format!("{}{name}", t.key());
        self.toast("Table renamed", cx);
        Ok(())
    }
    pub(super) fn apply_write(&mut self, sql: &str, cx: &mut Cx) -> Result<()> {
        self.apply_write_at(self.tab().target.clone(), sql, cx)
    }
    pub(super) fn apply_write_at(&mut self, target: Target, sql: &str, cx: &mut Cx) -> Result<()> {
        ensure!(
            self.settings.profiles[target.profile].online,
            "Connect first"
        );
        ensure!(self.busy.is_none(), "Wait for the query to finish");
        self.ensure_db(&target)?;
        let session = self.sessions.get_mut(&target).unwrap();
        let db = session.db.as_mut().unwrap();
        let start = Instant::now();
        let tx = db.savepoint()?;
        tx.execute_batch(sql)?;
        tx.commit()?;
        session.schema = db::catalog(db)?;
        session.record_write(sql.into(), start);
        self.invalidate(&target, None, cx);
        cx.notify();
        Ok(())
    }

    pub(super) fn menu_view(&self, width: f32, height: f32, cx: &Cx) -> Div {
        let menu = self.menu.as_ref().unwrap();
        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    s.menu = None;
                    cx.notify()
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|s, _, _, cx| {
                    s.menu = None;
                    cx.notify()
                }),
            )
            .on_scroll(cx.listener(|s, _, _, cx| {
                s.menu = None;
                cx.stop_propagation();
                cx.notify()
            }))
            .child(self.menu_panel(menu, None, width, height, cx))
            .when_some(menu.child.as_deref(), |d, m| {
                d.child(self.menu_panel(m, Some(menu), width, height, cx))
            })
    }
    pub(super) fn submenu(&mut self, groups: Vec<menu::Entries>, w: &Window) {
        let (entries, breaks) = menu::sections(groups);
        if let Some(menu) = &mut self.menu {
            let width = f32::from(w.viewport_size().width);
            let height = f32::from(w.viewport_size().height);
            let left = f32::from(menu.pos.x).min(width - 242.);
            let top =
                (f32::from(menu.pos.y) + 4.).min(height - menu.panel_height(false, height) - 8.);
            let offset = menu.breaks.iter().filter(|&&i| i <= menu.index).count() as f32 * 9.;
            let x = if left + 460. > width {
                left - 228.
            } else {
                left + 228.
            };
            menu.child = Some(Box::new(Menu {
                kind: MenuKind::Plain,
                highlighted: false,
                scroll: ScrollHandle::new(),
                target: None,
                breaks,
                pos: point(
                    px(x),
                    px(top
                        + f32::from(menu.scroll.offset().y)
                        + 27.
                        + menu.row_height(false) * menu.index as f32
                        + offset),
                ),
                entries,
                index: 0,
                title: None,
                child: None,
            }));
        }
    }
    fn menu_panel(
        &self,
        menu: &Menu,
        parent: Option<&Menu>,
        width: f32,
        height: f32,
        cx: &Cx,
    ) -> impl IntoElement + use<> {
        let p = self.theme;
        let child = parent.is_some();
        let heading = match menu.kind {
            MenuKind::Sort => Some("Sort by"),
            MenuKind::Columns => Some("Visible columns"),
            MenuKind::Plain => menu.title.as_deref(),
        };
        let h = menu.panel_height(child, height);
        let x = f32::from(menu.pos.x).min(width - 242.);
        let y = (f32::from(menu.pos.y) + if heading.is_some() { 4. } else { 0. })
            .clamp(8., (height - h - 8.).max(8.));
        let mut content = col()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(232.))
            .h(px(h))
            .bg(p.bar)
            .border_1()
            .border_color(p.line)
            .shadow_lg()
            .rounded(px(11.))
            .when(menu.title.is_some() || child, |d| d.text_size(px(12.5)))
            .p(px(5.))
            .id(if child {
                "context-submenu"
            } else {
                "context-menu"
            })
            .occlude()
            .track_scroll(&menu.scroll)
            .on_scroll(cx.listener(move |s, _, _, cx| {
                if !child
                    && let Some(m) = &mut s.menu
                    && m.child.take().is_some()
                {
                    cx.notify();
                }
                cx.stop_propagation();
            }))
            .overflow_y_scroll();
        if let Some(title) = heading {
            content = content.child(
                row()
                    .flex_none()
                    .h(px(27.))
                    .px(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(11.5))
                    .text_color(p.dim)
                    .truncate()
                    .child(title.to_owned()),
            );
        }
        let tab = self.tab();
        for (i, (label, a)) in menu.entries.iter().enumerate() {
            if menu.kind == MenuKind::Sort
                && let SortBy(Some((column, desc))) = *a
            {
                if desc {
                    continue;
                }
                let mut line = row()
                    .flex_none()
                    .h(px(31.))
                    .pl(px(10.))
                    .gap(px(4.))
                    .child(gap().truncate().child(label.clone()));
                for (j, symbol) in [(i, "arrow-up"), (i + 1, "arrow-down")] {
                    let active = tab.data.page.sort == Some((column, j != i));
                    line = line.child(hit(
                        row()
                            .size(px(27.))
                            .rounded(px(5.))
                            .justify_center()
                            .debug_selector(|| format!("sort-{j}"))
                            .when(j == menu.index, |d| d.bg(p.hover))
                            .when(active, |d| d.bg(p.selected))
                            .hover(move |d| d.bg(p.selected))
                            .child(icon(symbol, 15., if active { p.blue } else { p.ink })),
                        menu.entries[j].1.clone(),
                        cx,
                    ));
                }
                content = content.child(line);
                continue;
            }
            if menu.section_before(i) {
                content = content.child(
                    div()
                        .debug_selector(|| format!("separator-{label}"))
                        .flex_none()
                        .mx(px(5.))
                        .my(px(4.))
                        .h(px(1.))
                        .bg(p.line),
                );
            }
            let mut item = row()
                .flex_none()
                .h(px(menu.row_height(child)))
                .px(px(10.))
                .gap(px(8.))
                .rounded(px(5.))
                .when(i == menu.index && menu.highlighted, |d| d.bg(p.hover));
            let mut disabled =
                matches!(a, Noop) || matches!(a, SortBy(None)) && tab.data.page.sort.is_none();
            if menu.kind == MenuKind::Columns
                && let Hide(column) = a
            {
                let visible = !tab.hidden.contains(column);
                disabled = visible && tab.hidden.len() + 1 == tab.data.cols.len();
                item = item
                    .debug_selector(|| format!("visibility-{column}"))
                    .child(icon(
                        if visible { "square-check" } else { "square" },
                        15.,
                        if visible { p.blue } else { p.dim },
                    ));
            }
            let danger = matches!(a, Remove(_) | Delete(_));
            if menu.title.is_some() || child {
                let slot = div().flex_none().size(px(15.)).when_some(
                    menu.item_symbol(i, parent),
                    |d, s| {
                        d.debug_selector(|| format!("menu-icon-{label}"))
                            .child(icon(s, 15., if danger { rgb(0xf06464) } else { p.dim }))
                    },
                );
                item = item.child(slot);
            }
            item = item
                .when(menu.title.is_some() || child, |d| {
                    d.debug_selector(|| format!("menu-{label}"))
                })
                .child(
                    gap()
                        .debug_selector(|| format!("menu-label-{label}"))
                        .truncate()
                        .child(label.clone()),
                );
            if menu.title.is_some()
                && let Some(hint) = menu::shortcut(label)
            {
                item = item.child(div().text_color(p.dim).text_size(px(11.5)).child(hint));
            }
            if matches!(a, Submenu(_)) {
                item = item.child(icon("chevron-right", 14., p.dim));
            }
            if menu.title.is_some() || child {
                item = item
                    .when(danger, |d| d.text_color(rgb(0xf06464)))
                    .on_mouse_move(cx.listener(move |s, _, w, cx| {
                        let Some(root) = &mut s.menu else { return };
                        if child {
                            if let Some(m) = root.child.as_deref_mut()
                                && (m.index != i || !m.highlighted)
                            {
                                m.highlighted = !disabled;
                                m.index = i;
                                cx.notify();
                            }
                            return;
                        }
                        if root.highlighted != disabled
                            && root.index == i
                            && root.child.is_some() == matches!(root.entries[i].1, Submenu(_))
                        {
                            return;
                        }
                        root.highlighted = !disabled;
                        root.index = i;
                        root.child = None;
                        if let Submenu(entries) = root.entries[i].1.clone() {
                            s.submenu(entries, w);
                        }
                        cx.notify();
                    }));
            }
            content = content.child(if disabled {
                item.opacity(0.45)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            } else if let Submenu(groups) = a.clone() {
                item.cursor_pointer().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |s, _, w, cx| {
                        cx.stop_propagation();
                        if let Some(root) = &mut s.menu {
                            root.index = i;
                            root.highlighted = true;
                            s.submenu(groups.clone(), w);
                            cx.notify();
                        }
                    }),
                )
            } else {
                hit(item.hover(move |s| s.bg(p.selected)), a.clone(), cx)
            });
        }
        content
    }
    pub(super) fn save_file(&mut self, name: &str, bytes: Vec<u8>, cx: &mut Cx) {
        let folder = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let picker = cx.prompt_for_new_path(&folder, Some(name));
        self.dialog = None;
        cx.spawn(async move |view, cx| {
            let result: Result<_> = async {
                let Some(path) = picker.await?? else {
                    return Ok(None);
                };
                std::fs::write(&path, bytes)?;
                Ok(Some(path))
            }
            .await;
            let _ = view.update(cx, |s, cx| match result {
                Ok(Some(path)) => s.toast(format!("Exported {}", path.display()), cx),
                Err(e) => s.toast(e.to_string(), cx),
                _ => {}
            });
        })
        .detach();
    }
}
