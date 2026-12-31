use super::*;
use anyhow::{Context as _, Result, bail, ensure};

impl Dialog {
    pub(super) fn new(kind: Form, title: &str, button: &str) -> Self {
        Self {
            kind,
            opacity: Default::default(),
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
        d.field("Password", &p.password, cx);
        d.fields[6].1.update(cx, |f, _| {
            f.hint = "Database password".into();
            f.masked = true;
        });
        for (label, default) in [
            match p.kind.as_str() {
                "PostgreSQL" => ("Schema", "public"),
                _ => ("Character Set", "utf8mb4"),
            },
            ("SSL mode", "Preferred"),
            ("Timeout", "30"),
        ] {
            d.field(
                label,
                p.options.get(label).map_or(default, String::as_str),
                cx,
            );
        }
        let ssh = &p.ssh;
        d.field("SSH tunnel", if ssh.enabled { "On" } else { "Off" }, cx);
        d.field("SSH host", &ssh.host, cx);
        d.field(
            "SSH port",
            if ssh.port.is_empty() { "22" } else { &ssh.port },
            cx,
        );
        d.field("SSH username", &ssh.user, cx);
        d.field("Private key file", &ssh.identity, cx);
        d.fields[14].1.update(cx, |f, _| {
            f.hint = "Optional · choose an OpenSSH private key".into()
        });
        d.field("SSH password or key passphrase", &ssh.password, cx);
        d.fields[15].1.update(cx, |f, _| {
            f.masked = true;
            f.hint = "Leave blank to use SSH agent or an unencrypted key".into();
        });
        d.field(
            "Accept new hosts",
            if ssh.accept_new { "On" } else { "Off" },
            cx,
        );
    }
    d.info = "Connection details are encrypted on this device.".into();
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
        ensure!(!vals[1].trim().is_empty(), "Enter the database name");
        ensure!(!vals[5].trim().is_empty(), "Enter a username");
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
            Cancel | Submit if self.creating_schema() => return,
            Cancel => {
                if self
                    .dialog
                    .as_ref()
                    .is_some_and(|d| matches!(d.kind, Form::RestoreWorkspace { .. }))
                    && let Err(e) = self.start_fresh(cx)
                {
                    if let Some(d) = &mut self.dialog {
                        d.error = e.to_string()
                    }
                    return;
                }
                self.dismiss_dialog(cx);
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
            Submit
                if self
                    .dialog
                    .as_ref()
                    .is_some_and(|d| matches!(d.kind, Form::DuplicateTable(_, _, None))) =>
            {
                return;
            }
            Submit => {
                if self
                    .dialog
                    .as_ref()
                    .is_some_and(|d| matches!(d.kind, Form::Profile(..)))
                {
                    self.connect_dialog(false, cx);
                    return;
                }
                if let Some(mut d) = self.dialog.take() {
                    if let Err(e) = self.submit(&d, w, cx) {
                        if matches!(d.kind, Form::Prefs(_)) {
                            d.page = ai::PAGE;
                        }
                        d.error = e.to_string();
                        self.dialog = Some(d)
                    } else if self.creating_schema() {
                        d.error.clear();
                        self.dialog = Some(d);
                    } else if self.dialog.is_none() {
                        self.fade_out_dialog(d, cx);
                        self.focus.focus(w, cx)
                    }
                }
                return;
            }
            Check => {
                self.connect_dialog(true, cx);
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
            Preferences => self.preferences_dialog(cx),
            NewConnection => Dialog::new(Form::Providers, "New Connection", ""),
            Provider(i) => {
                let mut p =
                    Profile::new(i, PROVIDERS[i].0, &[if i == 1 { "postgres" } else { "" }]);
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
                    p.password.clear();
                    p.ssh.password.clear();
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
            NewSchema(t) => {
                let mut d = Dialog::new(Form::Schema(t), "New Schema", "Create Schema");
                d.field("Schema name", "", cx);
                d.fields[0]
                    .1
                    .update(cx, |f, _| f.hint = "Enter schema name".into());
                d
            }
            Database(i) => {
                let p = &self.settings.profiles[i];
                if p.kind == "SQLite" {
                    self.panel_action(Provider(2), w, cx);
                    return;
                }
                let mut d = Dialog::new(Form::Database(i), "New Database", "Create Database");
                d.field("Database Name", "", cx);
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
            Remove(object) => {
                // The connection may already be gone while the confirmation fades out.
                let (context, message) = object.description(self);
                let mut d = Dialog::new(
                    Form::Remove {
                        object: object.clone(),
                        context,
                    },
                    object.title(),
                    object.button(),
                );
                d.info = message;
                d
            }
            DuplicateTable(t, name) => {
                if self.busy.is_some() {
                    self.toast("Wait for the current query", cx);
                    return;
                }
                if !self.sessions.contains_key(&t) {
                    self.toast("Connect first", cx);
                    return;
                }
                let mut d = Dialog::new(
                    Form::DuplicateTable(t.clone(), name.clone(), None),
                    "Duplicate Table",
                    "Duplicate",
                );
                d.field("New table name", &format!("{name}_copy"), cx);
                // Fetch once per dialog. Hover, animation and edits must never query the database.
                let input = d.fields[0].1.clone();
                self.read_session(
                    t,
                    cx,
                    move |db| {
                        Ok(match db {
                            Database::Local(_) => {
                                dialogs::DuplicateSource::Local(db.columns(&name)?.into())
                            }
                            Database::Remote(server) => dialogs::DuplicateSource::Remote(Arc::new(
                                server.column_model(&name)?,
                            )),
                        })
                    },
                    move |s, result, _| {
                        if let Some(d) = &mut s.dialog
                            && let Form::DuplicateTable(_, _, source) = &mut d.kind
                            && d.fields[0].1 == input
                        {
                            match result {
                                Ok(data) => *source = Some(data),
                                Err(err) => d.error = err.to_string(),
                            }
                        }
                    },
                );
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
        for (i, (_, f)) in dialog.fields.iter().enumerate() {
            if matches!(dialog.kind, Form::Schema(_)) {
                cx.subscribe(f, |s, field, _: &input::ValueChanged, _| {
                    if let Some(d) = &mut s.dialog
                        && matches!(d.kind, Form::Schema(_))
                        && d.fields[0].1 == field
                    {
                        d.error.clear();
                    }
                })
                .detach();
            }
            if matches!(dialog.kind, Form::Prefs(_)) {
                cx.subscribe(f, move |s, field, _: &input::ValueChanged, _| {
                    if let Some(d) = &mut s.dialog
                        && let Form::Prefs(models) = &mut d.kind
                        && d.fields[i].1 == field
                    {
                        d.error.clear();
                        if i == ai::ENDPOINT || i == ai::KEY {
                            *models = Default::default();
                        }
                    }
                })
                .detach();
            }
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
        self.closing_dialog = None;
        self.dialog = Some(dialog)
    }
    fn submit(&mut self, d: &Dialog, w: &mut Window, cx: &mut Cx) -> Result<()> {
        let first = d.fields.first().map(|(_, f)| f.read(cx).value.clone());
        let name = first.as_deref().unwrap_or_default().trim();
        let target = self.tab().target.clone();
        if matches!(d.kind, Form::Save | Form::Database(_) | Form::Rename(..)) {
            ensure!(!name.is_empty(), "Enter a name")
        }
        match &d.kind {
            Form::Snippets => self.editor_action(editor::Cmd::EditSnippet(None), w, cx),
            Form::Snippet(_) | Form::DeleteSnippet(_) => self.save_snippet(d, w, cx)?,
            Form::RestoreWorkspace { targets, .. } => self.restore_interrupted(targets, cx),
            Form::BatchValue(_) => self.stage_value(d, cx)?,
            Form::BatchDelete => self.apply_batch(w, cx)?,
            Form::Members(form) => self.save_members(form, name, cx)?,
            Form::Providers => bail!("Choose an engine"),
            Form::Export | Form::Import => self.submit_transfer(d, w, cx)?,
            Form::DuplicateTable(t, old, source) => {
                ensure!(!name.is_empty(), "Enter a table name");
                let sql = self.duplicate_sql(
                    t,
                    old,
                    source.as_ref().context("Waiting for table columns")?,
                    name,
                    d.option,
                )?;
                let session = self.sessions.get_mut(t).context("Connect first")?;
                let db = session.db.as_mut().context("Database busy")?;
                db.write(&sql)?;
                session.schema = db.catalog()?;
                self.action(Table(t.clone(), name.into(), false), w, cx)
            }
            Form::Info(_) | Form::Finder(_) | Form::SoftwareUpdate => {}
            Form::Prefs(_) => self.save_ai(d, cx)?,
            Form::Profile(..) => bail!("Use the connection form"),
            Form::Schema(t) => self.create_schema(t, name, w, cx)?,
            Form::Database(i) => {
                let p = &self.settings.profiles[*i];
                ensure!(
                    !p.databases.iter().any(|n| n == name),
                    "Database already exists"
                );
                let t = p.target(*i, name);
                let mut sql = format!("CREATE DATABASE {}", ident(name));
                for (k, f) in d.fields.iter().skip(1) {
                    let value = f.read(cx).value.trim();
                    if value.is_empty() {
                        continue;
                    }
                    sql += &match k.as_str() {
                        "Owner" => format!(" OWNER {}", ident(value)),
                        "Encoding" => format!(" ENCODING {}", literal(value)),
                        "Collation Order" => format!(" LC_COLLATE {}", literal(value)),
                        "Character Classification" => format!(" LC_CTYPE {}", literal(value)),
                        "Template" => format!(" TEMPLATE {}", ident(value)),
                        "Tablespace" => format!(" TABLESPACE {}", ident(value)),
                        "Character Set" => format!(" CHARACTER SET {}", ident(value)),
                        "Collation" => format!(" COLLATE {}", ident(value)),
                        "Connection Limit" => {
                            let limit = value.parse::<i32>()?;
                            ensure!(
                                limit >= -1,
                                "Use -1 for unlimited connections or enter a nonnegative integer"
                            );
                            format!(" CONNECTION LIMIT {limit}")
                        }
                        _ => String::new(),
                    }
                }
                self.database_command(*i, None, &sql)?;
                self.settings.profiles[*i].databases.push(name.into());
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
                self.selected_node = explorer::Node::Object(target.clone(), "Queries", name.into());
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
            Form::Remove { object, .. } => self.remove_object(object, cx)?,
            Form::Confirm(row, sql) => self.delete_row(*row, sql.clone(), w, cx)?,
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
        let db = session.db.as_mut().context("Database busy")?;
        ensure!(
            !self.tabs.iter().any(|tab| &tab.target == t
                && tab.table.as_deref() == Some(old)
                && tab.designer.as_ref().is_some_and(|d| d.dirty(cx))),
            "Apply or discard the table design before renaming it"
        );
        let start = Instant::now();
        db.write(sql)?;
        session.schema = db.catalog()?;
        session.record_write(sql.into(), start);
        self.invalidate(t, None, cx);
        for tab in &mut self.tabs {
            if &tab.target == t && tab.table.as_deref() == Some(old) {
                tab.designer = None;
                tab.table = Some(name.into());
                tab.title = name.into();
                Arc::make_mut(&mut tab.data).source = select(name);
            }
        }
        self.rename_member(t, old, name, cx);
        self.selected_node = explorer::Node::Object(t.clone(), "Tables", name.into());
        self.toast("Table renamed", cx);
        Ok(())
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
        db.write(sql)?;
        session.schema = db.catalog()?;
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
            .on_scroll(cx.listener(|s, e: &ScrollEvent, w, cx| {
                cx.stop_propagation();
                // A two-finger click can start or end a scroll gesture without scrolling.
                if e.delta.pixel_delta(w.line_height()) != Point::default() {
                    s.menu = None;
                    cx.notify();
                }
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
            let bounds = menu.panel_bounds(false, width, height);
            let left = f32::from(bounds.left());
            let top = f32::from(bounds.top());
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
                anchor: menu::MenuAnchor::Point(point(
                    px(x),
                    px(top
                        + f32::from(menu.scroll.offset().y)
                        + 27.
                        + menu.row_height(false) * menu.index as f32
                        + offset),
                )),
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
            MenuKind::Models => Some("Models"),
            MenuKind::Sort => Some("Sort by"),
            MenuKind::Columns => Some("Visible columns"),
            MenuKind::Plain => menu.title.as_deref(),
        };
        let bounds = menu.panel_bounds(child, width, height);
        let index_keys = menu.index_keys();
        let mut content = col()
            .absolute()
            .debug_selector(|| if child { "submenu-panel" } else { "menu-panel" }.into())
            .left(bounds.left())
            .top(bounds.top())
            .w(bounds.size.width)
            .h(bounds.size.height)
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
            .on_scroll(cx.listener(move |s, e: &ScrollEvent, w, cx| {
                if !child
                    && e.delta.pixel_delta(w.line_height()) != Point::default()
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
                    .h(px(menu.row_height(child)))
                    .pl(px(10.))
                    .gap(px(4.))
                    .child(gap().truncate().child(label.clone()));
                for (j, symbol) in [(i, "arrow-up"), (i + 1, "arrow-down")] {
                    let active = tab.data.page.sort.contains(&(column, j != i));
                    line = line.child(hit(
                        row()
                            .size(px(24.))
                            .rounded(px(5.))
                            .justify_center()
                            .id(("sort-option", j))
                            .tooltip(ui::tip(
                                p,
                                if j == i {
                                    "Sort ascending"
                                } else {
                                    "Sort descending"
                                },
                            ))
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
                .id(("menu-entry", i))
                .flex_none()
                .h(px(menu.row_height(child)))
                .px(px(10.))
                .gap(px(8.))
                .rounded(px(5.))
                .when(i == menu.index && menu.highlighted, |d| d.bg(p.hover));
            let mut disabled =
                matches!(a, Noop) || matches!(a, SortBy(None)) && tab.data.page.sort.is_empty();
            let mut direction = None;
            if let SchemaEdit(design::Cmd::Include(name) | design::Cmd::KeyOrder(name, _)) = a
                && let Some(d) = &tab.designer
            {
                let key = d.index_key(name, cx);
                direction = key.and_then(|(_, desc)| desc);
                item = item.child(
                    row()
                        .size(px(18.))
                        .flex_none()
                        .justify_center()
                        .rounded(px(4.))
                        .border_1()
                        .border_color(p.line)
                        .when_some(key, |r, (index, _)| {
                            r.debug_selector(|| format!("key-position-{index}"))
                                .bg(p.selected)
                                .text_color(p.blue)
                                .text_size(px(11.))
                                .child((index + 1).to_string())
                        }),
                );
            }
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
                        .child(
                            if index_keys
                                && matches!(
                                    a,
                                    SchemaEdit(design::Cmd::Set(_, schema::Prop::Order, _))
                                )
                            {
                                format!("All columns · {label}")
                            } else {
                                label.clone()
                            },
                        ),
                );
            if a.is_refresh() {
                item = item.child(div().text_color(p.dim).child(ui::REFRESH_KEY));
            }
            if menu.kind == MenuKind::Models
                && self.dialog.as_ref().is_some_and(|d| {
                    matches!(d.kind, Form::Prefs(_)) && d.val(ai::MODEL, cx).trim() == label
                })
            {
                item = item.child(icon("check", 14., p.blue));
            }
            if let Some(descending) = direction {
                let mut buttons = row().flex_none().gap(px(2.));
                for (desc, title) in [(false, "ASC"), (true, "DESC")] {
                    let active = desc == descending;
                    buttons = buttons.child(hit(
                        row()
                            .id(("index-direction", 2 * i + usize::from(desc)))
                            .debug_selector(|| format!("index-order-{label}-{title}"))
                            .w(px(44.))
                            .h(px(21.))
                            .justify_center()
                            .rounded(px(4.))
                            .text_size(px(11.))
                            .text_color(if active { p.blue } else { p.dim })
                            .when(active, |r| {
                                r.bg(p.selected).font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(!active, |r| {
                                r.hover(move |r| r.bg(p.head).text_color(p.ink))
                            })
                            .child(title),
                        SchemaEdit(design::Cmd::KeyOrder(label.clone(), Some(desc))),
                        cx,
                    ));
                }
                item = item.child(buttons);
            }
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
                                && (m.index != i || m.highlighted == disabled)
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
                hit(
                    item.hover(move |s| s.bg(if index_keys { p.hover } else { p.selected })),
                    a.clone(),
                    cx,
                )
            });
        }
        content
    }
    pub(super) fn save_file(&mut self, name: &str, bytes: Vec<u8>, cx: &mut Cx) {
        let folder = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let picker = cx.prompt_for_new_path(&folder, Some(name));
        self.dismiss_dialog(cx);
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

impl Workspace {
    pub(super) fn creating_schema(&self) -> bool {
        matches!(
            self.busy.as_ref().map(|b| &b.operation),
            Some(Operation::CreateSchema)
        )
    }

    fn create_schema(
        &mut self,
        target: &Target,
        name: &str,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Result<()> {
        ensure!(
            self.settings.profiles[target.profile].kind == "PostgreSQL",
            "Select a PostgreSQL database"
        );
        ensure!(!name.is_empty(), "Enter a schema name");
        ensure!(
            !name.contains('\0'),
            "Schema names cannot contain a null character"
        );
        ensure!(name.len() <= 63, "Use at most 63 bytes for the schema name");
        ensure!(
            !name.starts_with("pg_"),
            "The pg_ prefix is reserved for PostgreSQL"
        );
        ensure!(
            !self
                .sessions
                .get(target)
                .is_some_and(|s| s.schemas.iter().any(|n| n == name)),
            "Schema already exists"
        );
        ensure!(
            !self.has_transaction(target.profile, Some(&target.db)),
            "Commit or roll back before creating a schema"
        );
        ensure!(
            self.busy.is_none(),
            "Wait for the current operation to finish"
        );

        let parent = target.clone();
        let created = Target {
            schema: name.to_owned(),
            ..target.clone()
        };
        let window = w.window_handle();
        let sql = db::create_schema_sql(name);
        self.with_database(
            parent.clone(),
            Operation::CreateSchema,
            cx,
            move |db, _| {
                let Database::Remote(server) = db else {
                    bail!("PostgreSQL connection required")
                };
                let start = Instant::now();
                server.database_command(&sql)?;
                // A failed catalog refresh must not invite a second CREATE.
                Ok((sql, start, db.catalog()))
            },
            move |s, result, cx| {
                let (sql, start, catalog) = match result {
                    Ok(done) => done,
                    Err(e) => {
                        if let Some(d) = s.dialog.as_mut()
                            && matches!(&d.kind, Form::Schema(t) if t == &parent)
                        {
                            d.error = e.to_string();
                            let focus = d.fields[0].1.read(cx).focus.clone();
                            let _ = window.update(cx, |_, w, cx| focus.focus(w, cx));
                        }
                        return;
                    }
                };
                s.sessions
                    .get_mut(&parent)
                    .unwrap()
                    .record_write(sql, start);
                s.sync_history(&parent, cx);
                s.dismiss_dialog(cx);
                match catalog {
                    Ok(catalog) => s.update_catalog(&parent, catalog),
                    Err(e) => s.toast(
                        format!("Schema created. Could not refresh the catalog. {e}"),
                        cx,
                    ),
                }
                s.reveal_tables(&created, cx);
                s.load_branch(created, cx);
            },
        );
        ensure!(
            self.creating_schema(),
            "Wait for the current query to finish"
        );
        self.focus.focus(w, cx);
        Ok(())
    }

    pub(super) fn database_command(
        &mut self,
        i: usize,
        excluding: Option<&str>,
        sql: &str,
    ) -> Result<()> {
        ensure!(
            self.busy.is_none() && !self.has_transaction(i, None),
            "Finish the current query or transaction first"
        );
        let p = &self.settings.profiles[i];
        #[cfg(test)]
        if p.fixture {
            return Ok(());
        }
        let name = p
            .databases
            .iter()
            .find(|n| Some(n.as_str()) != excluding)
            .context("No maintenance database available")?;
        let t = p.target(i, name);
        self.ensure_db(&t)?;
        let session = self.sessions.get_mut(&t).context("Connect first")?;
        let Some(Database::Remote(c)) = &session.db else {
            bail!("Server connection required")
        };
        let now = Instant::now();
        c.database_command(sql)?;
        session.record_write(sql.into(), now);
        Ok(())
    }
    fn read_profile(
        &self,
        d: &Dialog,
        cx: &App,
        testing: bool,
    ) -> Result<(Option<usize>, Profile)> {
        let Form::Profile(index, kind) = &d.kind else {
            bail!("No profile")
        };
        let vals = d.values(cx);
        check_profile(kind, &vals)?;
        let name = vals[0].trim();
        ensure!(
            testing
                || !self
                    .settings
                    .profiles
                    .iter()
                    .enumerate()
                    .any(|(i, p)| Some(i) != *index && p.name.eq_ignore_ascii_case(name)),
            "Name already in use"
        );
        let file = kind == "SQLite";
        let db = if vals[1].trim().is_empty() {
            vals[3].rsplit(['/', '\\']).next().unwrap_or("main")
        } else {
            vals[1].trim()
        };
        let provider = PROVIDERS
            .iter()
            .position(|p| p.0 == kind)
            .context("Unknown database")?;
        let mut p = Profile::new(provider, name, &[db]);
        p.sidebar_position = index.and_then(|i| self.settings.profiles[i].sidebar_position);
        p.group = vals[2].trim().into();
        if d.fields[2].0 == "New group name" {
            ensure!(
                !p.group.is_empty()
                    && !self
                        .settings
                        .groups
                        .iter()
                        .any(|g| g.eq_ignore_ascii_case(&p.group)),
                "Enter a new group name"
            );
        }
        p.online = d.option;
        if !file {
            p.host = vals[3].trim().into();
            p.port = vals[4].clone();
            p.user = vals[5].trim().into();
            p.password = vals[6].clone();
            p.ssh = tunnel::Ssh {
                enabled: vals[10] == "On",
                host: vals[11].trim().into(),
                port: vals[12].trim().into(),
                user: vals[13].trim().into(),
                identity: vals[14].trim().into(),
                password: vals[15].clone(),
                accept_new: vals[16] == "On",
            };
            p.ssh.validate(&p.host)?;
        }
        for (k, f) in d.fields.iter().take(10).skip(if file { 3 } else { 7 }) {
            p.options.insert(k.clone(), f.read(cx).value.clone());
        }
        Ok((*index, p))
    }
    fn connect_dialog(&mut self, testing: bool, cx: &mut Cx) {
        let Some(d) = self.dialog.as_ref() else {
            return;
        };
        if d.info == "Connecting…" {
            return;
        }
        let prepared = self.read_profile(d, cx, testing);
        let (existing, p) = match prepared {
            Ok(pair) => pair,
            Err(e) => {
                self.dialog.as_mut().unwrap().error = e.to_string();
                return;
            }
        };
        let i = existing.unwrap_or(self.settings.profiles.len());
        let target = p.target(i, &p.databases[0]);
        let token = d.fields[0].1.clone();
        let vals = d.values(cx);
        let enabled = d.option;
        let d = self.dialog.as_mut().unwrap();
        d.info = "Connecting…".into();
        d.error.clear();
        let task = cx.background_executor().spawn(async move {
            let result = if testing || enabled {
                Session::connect(&p, &target, testing).map(Some)
            } else {
                Ok(None)
            };
            (p, target, result)
        });
        cx.spawn(async move |view, cx| {
            let (p, t, result) = task.await;
            let _ = view.update(cx, |s, cx| {
                cx.notify();
                let Some(d) = s
                    .dialog
                    .as_mut()
                    .filter(|d| d.fields.first().is_some_and(|f| f.1 == token))
                else {
                    return;
                };
                d.info = "Connection details are encrypted on this device.".into();
                if vals != d.values(cx) || enabled != d.option {
                    return;
                }
                let session = match result {
                    Err(e) => {
                        d.error = e.to_string();
                        return;
                    }
                    Ok(v) => v,
                };
                if testing {
                    if let Some(session) = session {
                        d.info = format!(
                            "Connected · {} {}{}",
                            p.kind,
                            session.version,
                            if p.ssh.enabled { " · SSH tunnel" } else { "" }
                        );
                    }
                    return;
                }
                let mut next = s.settings.clone();
                if !p.group.is_empty() && !next.groups.contains(&p.group) {
                    next.groups.push(p.group.clone())
                }
                if existing.is_some() {
                    next.profiles[i] = p.clone();
                } else {
                    next.profiles.push(p.clone());
                }
                if existing.is_some()
                    && let Err(e) = s.can_disconnect(i, cx)
                {
                    s.dialog.as_mut().unwrap().error = e.to_string();
                    return;
                }
                if let Err(e) = s.store.save(&next) {
                    s.dialog.as_mut().unwrap().error =
                        format!("Could not save encrypted connection · {e:#}");
                    return;
                }
                if existing.is_some() {
                    let old = &s.settings.profiles[i];
                    let retarget = old.host != p.host
                        || old.ssh != p.ssh
                        || old.user != p.user
                        || old.port != p.port
                        || old.databases.first() != p.databases.first()
                        || old.opt("Schema", "public") != p.opt("Schema", "public")
                        || old.opt("Database file", "") != p.opt("Database file", "");
                    if let Err(e) = s.disconnect(i, cx) {
                        s.dialog.as_mut().unwrap().error = e.to_string();
                        return;
                    }
                    for tab in &mut s.tabs {
                        if tab.target.profile == i && retarget {
                            tab.table = None;
                            tab.structure = false;
                            tab.designer = None;
                            tab.history = false;
                            tab.title = "Query".into();
                            tab.target = t.clone();
                            tab.saved_name = None;
                        }
                    }
                }
                let first = s.settings.profiles.is_empty();
                s.settings = next;
                s.idle.target = t.clone();
                if first {
                    for tab in &mut s.tabs {
                        tab.target = t.clone();
                    }
                }
                s.dismiss_dialog(cx);
                if let Some(session) = session {
                    s.attach(t.clone(), session);
                    s.reveal_tables(&t, cx);
                    if first || existing.is_some() {
                        s.activate(s.active, cx)
                    }
                }
            });
        })
        .detach();
    }
}
