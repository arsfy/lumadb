use super::*;
use anyhow::{Context as _, Result, bail, ensure};

impl Dialog {
    fn new(kind: Form, title: &str, button: &str) -> Self {
        Self {
            kind,
            title: title.into(),
            button: button.into(),
            fields: vec![],
            info: String::new(),
            error: String::new(),
            option: false,
        }
    }
    fn field(&mut self, label: &str, value: &str, cx: &mut App) {
        self.fields
            .push((label.into(), Field::new(cx, value, "", false)));
    }
    fn values(&self, cx: &App) -> Vec<String> {
        self.fields
            .iter()
            .map(|(_, f)| f.read(cx).value.clone())
            .collect()
    }
    fn design(&self, cx: &App) -> Result<String> {
        let vals = self.values(cx);
        ensure!(!vals[0].trim().is_empty(), "Enter a name");
        if let Form::Alter(name, change) = &self.kind {
            let table = ident(name);
            let field = ident(vals[0].trim());
            return Ok(match change {
                Change::Add => {
                    ensure!(
                        !vals[1].contains(';') && !vals[1].trim().is_empty(),
                        "Enter one field definition"
                    );
                    format!("ALTER TABLE {table} ADD COLUMN {field} {};", vals[1].trim())
                }
                Change::Rename(old) => format!(
                    "ALTER TABLE {table} RENAME COLUMN {} TO {field};",
                    ident(old)
                ),
                Change::Index => {
                    let cols = vals[1]
                        .split(',')
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                        .map(ident)
                        .collect::<Vec<_>>();
                    ensure!(!cols.is_empty(), "Choose at least one column");
                    let unique = if self.option { "UNIQUE " } else { "" };
                    format!(
                        "CREATE {unique}INDEX {field} ON {table} ({});",
                        cols.join(", ")
                    )
                }
            });
        }
        let mut fields = vec![];
        for pair in vals[1..].as_chunks::<2>().0 {
            ensure!(
                !pair[0].trim().is_empty() && !pair[1].trim().is_empty(),
                "Both field name and type are required"
            );
            ensure!(!pair[1].contains(';'), "Use a query tab for SQL scripts");
            fields.push(format!("{} {}", ident(pair[0].trim()), pair[1].trim()));
        }
        Ok(format!(
            "CREATE TABLE {} (\n    {}\n);",
            ident(vals[0].trim()),
            fields.join(",\n    ")
        ))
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
    d.info = "Demo connection  ·  Local in-memory data only".into();
    d.field("Name", &p.name, cx);
    d.field("Database", &p.databases[0], cx);
    d.field("Connection group", &p.group, cx);
    if p.kind != "SQLite" {
        d.field("Host", &p.host, cx);
        d.field("Port", &p.port, cx);
        d.field("Username", &p.user, cx);
    }
    d.option = p.online;
    d
}
fn check_profile(vals: &[String]) -> Result<()> {
    ensure!(
        !vals[0].trim().is_empty() && !vals[1].trim().is_empty(),
        "Enter a name and database"
    );
    if vals.len() > 3 {
        ensure!(!vals[3].trim().is_empty(), "Enter a host");
        ensure!(
            vals[4].parse::<u16>().is_ok_and(|n| n > 0),
            "Port must be between 1 and 65535"
        );
    }
    Ok(())
}

impl Workspace {
    pub(super) fn panel_action(&mut self, a: Action, w: &mut Window, cx: &mut Cx) {
        let tab = self.tab();
        let out = &tab.data;
        let mut focus = 0;
        let dialog = match a {
            Dump(target, name) => {
                let result = self.ensure_db(&target).and_then(|_| {
                    let db = self.sessions[&target]
                        .db
                        .as_ref()
                        .context("Database busy")?;
                    db::dump(db, name.as_deref())
                });
                match result {
                    Ok(script) => self.save_file("dump.sql", script.into_bytes(), cx),
                    Err(e) => self.toast(e.to_string(), cx),
                }
                return;
            }
            Cancel => {
                self.dialog = None;
                self.focus.focus(w, cx);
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
                    match check_profile(&d.values(cx)) {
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
                    d.option = !d.option
                }
                return;
            }
            Preferences => Dialog::new(Form::Prefs, "Preferences", "Done"),
            NewConnection => Dialog::new(Form::Providers, "New Connection", ""),
            Provider(i) => {
                let mut p = Profile::new(i, PROVIDERS[i].0, &["demo"]);
                p.online = true;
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
                let mut d = Dialog::new(Form::Info, "Connection Info", "Done");
                d.info = format!(
                    "{}  ·  {}  ·  {}\n\nHost     {}   {}\nUser     {}\nDatabases     {}\n\nThis profile uses a private in-memory SQLite database. Data resets when LumaDB closes.",
                    p.name,
                    p.kind,
                    if p.online {
                        "Connected"
                    } else {
                        "Disconnected"
                    },
                    p.host,
                    p.port,
                    p.user,
                    p.databases.join(", ")
                );
                d
            }
            Group | Database(_) => {
                let mut d = if let Database(i) = a {
                    Dialog::new(Form::Database(i), "New Database", "Create Database")
                } else {
                    Dialog::new(Form::Group, "New Group", "Create Group")
                };
                d.field("Name", "", cx);
                d
            }
            Save => {
                if tab.table.is_some() || tab.history {
                    self.toast("Select a query tab to save SQL", cx);
                    return;
                }
                let mut d = Dialog::new(Form::Save, "Save Query", "Save");
                d.field("Name", &tab.title, cx);
                d
            }
            Filter(field) => {
                let mut d = Dialog::new(Form::Filter(field), "Filter Results", "Apply");
                d.field(
                    field.map_or("All columns", |i| out.cols[i].name.as_str()),
                    &out.page.filter,
                    cx,
                );
                d.info = "Show rows containing this text. Leave blank to clear.".into();
                d
            }
            Limit(0) => {
                let mut d = Dialog::new(Form::PageSize, "Rows per page", "Apply");
                d.field("1 – 10,000", &self.settings.limit.to_string(), cx);
                d
            }
            Confirm(title, sql) => {
                let mut d = Dialog::new(Form::Confirm(sql.clone()), &title, "Confirm");
                d.info = sql;
                d
            }
            Rename(t, name) => {
                let mut d = Dialog::new(Form::Rename(t, name.clone()), "Rename Table", "Rename");
                d.field("Name", &name, cx);
                d
            }
            Edit(r, c) => {
                if out.table.is_none() {
                    self.toast("This result is read-only", cx);
                    return;
                }
                let mut d = Dialog::new(
                    Form::Row(r),
                    if r.is_some() {
                        "Edit Row"
                    } else {
                        "Insert Row"
                    },
                    "Apply",
                );
                for (i, col) in out.cols.iter().enumerate() {
                    let value = r.map_or("", |row| out.rows[row][i].as_deref().unwrap_or("NULL"));
                    d.field(&col.name, value, cx);
                }
                d.info =
                    "Type NULL for a null value. Blank fields on new rows use defaults.".into();
                focus = c;
                d
            }
            Delete(r) => match row_sql(out, Some(r), None) {
                Ok(sql) => {
                    let mut d = Dialog::new(Form::Confirm(sql.clone()), "Delete Row", "Delete");
                    d.info = sql;
                    d
                }
                Err(e) => {
                    self.toast(e.to_string(), cx);
                    return;
                }
            },
            Alter(change) => {
                let Some(table) = tab.table.clone() else {
                    return;
                };
                let title = match &change {
                    Change::Add => "Add Column",
                    Change::Rename(_) => "Rename Column",
                    Change::Index => "New Index",
                };
                let mut d = Dialog::new(
                    Form::Alter(table.clone(), change.clone()),
                    title,
                    "Review Changes",
                );
                match change {
                    Change::Add => {
                        d.field("Name", "", cx);
                        d.field("Type / constraints", "TEXT", cx);
                    }
                    Change::Rename(old) => d.field("Name", &old, cx),
                    Change::Index => {
                        d.field("Index name", &format!("idx_{table}"), cx);
                        d.field("Columns", "", cx);
                        d.info = format!(
                            "Separate column names with commas. Available fields include {}",
                            out.cols
                                .iter()
                                .map(|c| c.name.clone())
                                .collect::<Vec<_>>()
                                .join(", ")
                        );
                    }
                }
                d
            }
            NewTable => {
                let mut d = Dialog::new(Form::NewTable, "New Table", "Create Table");
                d.field("Table name", "", cx);
                for (n, ty) in [
                    ("id", "INTEGER PRIMARY KEY AUTOINCREMENT"),
                    ("name", "TEXT"),
                ] {
                    d.field("Name", n, cx);
                    d.field("Type / constraints", ty, cx);
                }
                d
            }
            AddColumn => {
                if let Some(d) = self.dialog.as_mut() {
                    d.field("Name", "", cx);
                    d.field("Type / constraints", "TEXT", cx);
                }
                return;
            }
            DropColumn(i) => {
                if let Some(d) = self.dialog.as_mut()
                    && d.fields.len() > 3
                {
                    d.fields.drain(i..i + 2);
                }
                return;
            }
            Preview => {
                if let Some(d) = self.dialog.as_mut() {
                    match d.design(cx) {
                        Ok(sql) => {
                            d.info = sql;
                            d.error.clear()
                        }
                        Err(e) => d.error = e.to_string(),
                    }
                }
                return;
            }
            Export => {
                if out.cols.is_empty() {
                    self.toast("Run a query before exporting", cx);
                    return;
                }
                let mut d = Dialog::new(Form::Export, "Export Data", "");
                d.info = format!(
                    "{} rows on this page   ·   {} matching rows\n\n{}",
                    out.rows.len(),
                    out.total,
                    out.cols
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| !tab.hidden.contains(i))
                        .map(|(_, c)| c.name.clone())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                d
            }
            _ => return,
        };
        if let Some((_, field)) = dialog.fields.get(focus) {
            field.read(cx).focus.clone().focus(w, cx)
        } else {
            self.focus.focus(w, cx)
        }
        self.dialog = Some(dialog)
    }
    fn submit(&mut self, d: &Dialog, w: &mut Window, cx: &mut Cx) -> Result<()> {
        let vals = d.values(cx);
        let name = vals.first().map_or("", |v| v.trim());
        let target = self.tab().target.clone();
        if matches!(
            d.kind,
            Form::Save | Form::Database(_) | Form::Group | Form::Rename(..)
        ) {
            ensure!(!name.is_empty(), "Enter a name")
        }
        match &d.kind {
            Form::Providers | Form::Export => bail!("Choose an option"),
            Form::Info | Form::Prefs => {}
            Form::Profile(index, kind) => {
                check_profile(&vals)?;
                let i = index.unwrap_or(self.settings.profiles.len());
                ensure!(
                    !self
                        .settings
                        .profiles
                        .iter()
                        .enumerate()
                        .any(|(k, p)| k != i && p.name == name),
                    "Name already in use"
                );
                let db = vals[1].trim().to_string();
                let group = vals[2].trim().to_string();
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
                    host: vals.get(3).cloned().unwrap_or_default(),
                    port: vals.get(4).cloned().unwrap_or_default(),
                    user: vals.get(5).cloned().unwrap_or_default(),
                };
                if index.is_some() {
                    self.settings.profiles[i] = p
                } else {
                    self.settings.profiles.push(p)
                }
                if d.option {
                    let t = Target::new(i, &db);
                    self.ensure_db(&t)?;
                    self.opened
                        .extend([format!("p{i}"), t.key(), format!("{}Tables", t.key())]);
                    if index.is_none() {
                        self.query(t, String::new(), db::RECENT.into(), cx)
                    }
                }
                self.persist(cx)
            }
            Form::Group => {
                ensure!(
                    !self.settings.groups.iter().any(|g| g == name),
                    "Group already exists"
                );
                self.settings.groups.push(name.into());
                self.opened.insert(format!("group:{name}"));
                self.persist(cx)
            }
            Form::Database(i) => {
                let p = &mut self.settings.profiles[*i];
                ensure!(
                    !p.databases.iter().any(|n| n == name),
                    "Database already exists"
                );
                p.databases.push(name.into());
                let t = Target::new(*i, name);
                self.settings.empty.insert(t.key());
                self.action(Use(t), w, cx);
                self.persist(cx);
            }
            Form::Save => {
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
            Form::Filter(field) => {
                let mut page = self.tab().data.page.clone();
                page.index = 0;
                page.filter = vals[0].clone();
                page.field = *field;
                self.repage(page, cx)
            }
            Form::PageSize => {
                let size = name.parse::<usize>()?;
                ensure!((1..=10000).contains(&size), "Choose 1 – 10,000");
                self.action(Limit(size), w, cx)
            }
            Form::Alter(_, _) => {
                let sql = d.design(cx)?;
                self.panel_action(Confirm("Apply Changes".into(), sql), w, cx);
            }
            Form::Confirm(sql) => {
                self.apply_write(sql, cx)?;
                let missing = self.tab().table.as_ref().is_some_and(|name| {
                    self.session()
                        .is_some_and(|session| !session.schema.ddl.contains_key(name))
                });
                if missing {
                    self.action(Close(self.active), w, cx);
                } else if !self.tab().data.source.is_empty() {
                    self.tab_mut().log = true;
                    self.action(Refresh, w, cx)
                } else {
                    self.toast("Changes applied", cx)
                }
            }
            Form::Rename(t, old) => {
                let sql = format!("ALTER TABLE {} RENAME TO {};", ident(old), ident(name));
                self.rename_table(t, old, name, &sql, cx)?;
            }
            Form::NewTable => {
                let sql = d.design(cx)?;
                self.apply_write(&sql, cx)?;
                self.opened.insert(format!("{}Tables", target.key()));
                self.action(Table(target, name.into(), false), w, cx)
            }
            Form::Row(r) => {
                let out = &self.tab().data;
                if r.is_some_and(|i| {
                    out.rows[i]
                        .iter()
                        .zip(&vals)
                        .all(|(v, new)| v.as_deref().unwrap_or("NULL") == new)
                }) {
                    return Ok(());
                }
                let sql = row_sql(out, *r, Some(&vals))?;
                if let Some(i) = *r {
                    let db = self
                        .session()
                        .and_then(|s| s.db.as_ref())
                        .context("Database busy")?;
                    let current =
                        db::execute(db, &out.source, out.page.clone(), Default::default())?;
                    ensure!(
                        current.rows.get(i) == out.rows.get(i),
                        "This row changed. Refresh the results before editing."
                    );
                }
                self.apply_write(&sql, cx)?;
                self.tab_mut().log = true;
                self.action(Refresh, w, cx)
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
        db.execute(sql, [])?;
        session.schema = db::catalog(db)?;
        for tab in &mut self.tabs {
            if &tab.target == t && tab.table.as_deref() == Some(old) {
                tab.table = Some(name.into());
                tab.title = name.into();
                tab.data.source = select(name);
            }
        }
        self.selected_node = format!("{}{name}", t.key());
        self.toast("Table renamed", cx);
        Ok(())
    }
    fn apply_write(&mut self, sql: &str, cx: &mut Cx) -> Result<()> {
        let target = self.tab().target.clone();
        ensure!(self.profile().online, "Connect first");
        ensure!(self.busy.is_none(), "Wait for the query to finish");
        self.ensure_db(&target)?;
        let session = self.sessions.get_mut(&target).unwrap();
        let db = session.db.as_mut().unwrap();
        let tx = db.savepoint()?;
        tx.execute_batch(sql)?;
        tx.commit()?;
        session.schema = db::catalog(db)?;
        session.history.insert(
            0,
            Log {
                sql: sql.into(),
                info: "Applied".into(),
                error: false,
            },
        );
        cx.notify();
        Ok(())
    }

    pub(super) fn menu_view(&self, width: f32, height: f32, cx: &Cx) -> Div {
        let p = self.theme;
        let menu = self.menu.as_ref().unwrap();
        let h = (menu.entries.len() as f32 * 31. + 12.).min(height - 20.);
        let x = f32::from(menu.pos.x).min(width - 242.);
        let y = f32::from(menu.pos.y).min(height - h - 8.);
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
            .rounded(px(9.))
            .p(px(5.))
            .occlude()
            .id("context-menu")
            .overflow_y_scroll();
        for (i, (label, a)) in menu.entries.iter().enumerate() {
            content = content.child(hit(
                row()
                    .flex_none()
                    .h(px(31.))
                    .px(px(10.))
                    .rounded(px(5.))
                    .when(i == menu.index, |d| d.bg(p.hover))
                    .hover(move |s| s.bg(p.selected))
                    .child(div().truncate().child(label.clone())),
                a.clone(),
                cx,
            ));
        }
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
            .child(content)
    }
    pub(super) fn dialog_view(&self, cx: &Cx) -> Div {
        let p = self.theme;
        let d = self.dialog.as_ref().unwrap();
        let mut body = col()
            .gap(px(14.))
            .px(px(22.))
            .py(px(20.))
            .max_h(px(380.))
            .id("dialog-body")
            .overflow_y_scroll();
        let mut footer = row()
            .px(px(20.))
            .py(px(14.))
            .border_t_1()
            .border_color(p.line)
            .gap(px(10.))
            .flex_none();
        let mut option = None;
        match d.kind {
            Form::Alter(_, Change::Index) => option = Some("Unique index"),
            Form::Providers => {
                body = body.child(div().text_color(p.dim).child("Choose a database type"));
                for n in [0, 3] {
                    let mut line = row().gap(px(10.)).flex_none();
                    for (i, (kind, _, _)) in PROVIDERS.iter().enumerate().skip(n).take(3) {
                        let card = col()
                            .flex_1()
                            .h(px(96.))
                            .gap(px(10.))
                            .items_center()
                            .justify_center()
                            .border_1()
                            .border_color(p.line)
                            .rounded(px(9.))
                            .bg(p.input)
                            .hover(move |s| s.bg(p.hover).border_color(p.blue))
                            .child(self.logo(kind, 35., true))
                            .child(*kind);
                        line = line.child(hit(card, Provider(i), cx));
                    }
                    body = body.child(line);
                }
            }
            Form::Prefs => {
                for (name, controls) in [
                    (
                        "Appearance",
                        btn(
                            p,
                            if p.dark { "moon" } else { "sun" },
                            if p.dark { "Dark" } else { "Light" },
                            ToggleTheme,
                            cx,
                        ),
                    ),
                    (
                        "Editor font size",
                        row()
                            .child(btn(p, "minus", "", FontSize(-1), cx))
                            .child(format!(" {} px ", self.settings.font))
                            .child(btn(p, "plus", "", FontSize(1), cx)),
                    ),
                    (
                        "Row height",
                        btn(
                            p,
                            "layers",
                            if self.settings.dense {
                                "Compact"
                            } else {
                                "Default"
                            },
                            Dense,
                            cx,
                        ),
                    ),
                ] {
                    body = body.child(row().child(name).child(gap()).child(controls))
                }
            }
            Form::Profile(_, _) => {
                option = Some("Connect after saving");
                footer = footer.child(btn(p, "circle-check", "Check Settings", Check, cx))
            }
            Form::Export => {
                option = Some("All matching rows");
                body = body.child(
                    row()
                        .gap(px(14.))
                        .child(btn(
                            p,
                            "file-down",
                            "Export CSV",
                            ExportAs(false, d.option),
                            cx,
                        ))
                        .child(btn(
                            p,
                            "file-braces",
                            "Export JSON",
                            ExportAs(true, d.option),
                            cx,
                        )),
                );
            }
            _ => {}
        }
        for (i, (label, field)) in d.fields.iter().enumerate() {
            let mut line = row()
                .h(px(32.))
                .flex_none()
                .gap(px(12.))
                .child(
                    div()
                        .w(px(132.))
                        .text_color(p.dim)
                        .truncate()
                        .child(label.clone()),
                )
                .child(field_box(p, field));
            if matches!(d.kind, Form::NewTable) && i % 2 == 1 {
                line = line.child(btn(p, "minus", "", DropColumn(i), cx))
            }
            body = body.child(line);
        }
        if matches!(d.kind, Form::NewTable) {
            body = body.child(
                row()
                    .gap(px(10.))
                    .child(btn(p, "plus", "Add Column", AddColumn, cx))
                    .child(btn(p, "file-code-corner", "SQL Preview", Preview, cx)),
            )
        }
        if let Some(label) = option {
            body = body.child(btn(
                p,
                if d.option { "square-check" } else { "square" },
                label,
                OptionToggle,
                cx,
            ))
        }
        for (text, color) in [(&d.info, p.dim), (&d.error, rgb(0xed5866))] {
            if !text.is_empty() {
                body = body.child(
                    div()
                        .flex_none()
                        .whitespace_normal()
                        .text_size(px(12.5))
                        .line_height(px(20.))
                        .text_color(color)
                        .child(text.clone()),
                )
            }
        }
        footer = footer.child(gap()).child(btn(p, "", "Cancel", Cancel, cx));
        if !d.button.is_empty() {
            footer = footer.child(primary(&d.button, Submit, cx))
        }
        let dialog = col()
            .w(px(506.))
            .max_h(relative(0.92))
            .rounded(px(14.))
            .shadow_xl()
            .bg(p.bar)
            .border_1()
            .border_color(p.line)
            .occlude()
            .child(
                row()
                    .px(px(18.))
                    .h(px(54.))
                    .border_b_1()
                    .border_color(p.line)
                    .flex_none()
                    .gap(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(15.))
                    .child(icon("database", 18., p.blue))
                    .child(d.title.clone())
                    .child(gap())
                    .child(btn(p, "x", "", Cancel, cx)),
            )
            .child(body)
            .child(footer);
        row()
            .absolute()
            .inset_0()
            .justify_center()
            .bg(rgba(0x0a112356))
            .occlude()
            .child(dialog)
    }
    pub(super) fn import(&mut self, cx: &mut Cx) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open CSV or SQL".into()),
        });
        let target = self.tab().target.clone();
        cx.spawn(async move |view, cx| {
            let result: Result<_> = async {
                let Some(paths) = picker.await?? else {
                    return Ok(None);
                };
                let path = paths.first().context("No file selected")?;
                ensure!(
                    path.metadata()?.len() <= 4 * 1024 * 1024,
                    "Import files up to 4 MB"
                );
                let bytes = std::fs::read(path)?;
                let name = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("import");
                let sql = match path
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_lowercase()
                    .as_str()
                {
                    "sql" => String::from_utf8(bytes)?,
                    "csv" => format!(
                        "SAVEPOINT import_csv;\n{}RELEASE import_csv;",
                        db::csv_script(name, &bytes)?
                    ),
                    _ => bail!("Select a CSV or SQL file"),
                };
                Ok(Some((name.to_owned(), sql)))
            }
            .await;
            let _ = view.update(cx, |s, cx| match result {
                Ok(Some((name, sql))) => {
                    s.query(target, name, sql, cx);
                    s.toast("Review the SQL, then Run to apply", cx)
                }
                Err(e) => s.toast(e.to_string(), cx),
                _ => {}
            });
        })
        .detach();
    }
    pub(super) fn export(&mut self, json: bool, all: bool, cx: &mut Cx) {
        let t = self.tab();
        let out = &t.data;
        let columns: Vec<_> = (0..out.cols.len())
            .filter(|i| !t.hidden.contains(i))
            .collect();
        let bytes = (|| -> Result<_> {
            if all && out.total > out.rows.len() {
                let db = self
                    .session()
                    .and_then(|s| s.db.as_ref())
                    .context("Database busy")?;
                let page = Page {
                    size: out.total,
                    index: 0,
                    ..out.page.clone()
                };
                return db::execute(db, &out.source, page, Default::default())?
                    .export(json, &columns);
            }
            out.export(json, &columns)
        })();
        let bytes = match bytes {
            Ok(b) => b,
            Err(e) => {
                self.toast(e.to_string(), cx);
                return;
            }
        };
        self.save_file(if json { "results.json" } else { "results.csv" }, bytes, cx)
    }
    fn save_file(&mut self, name: &str, bytes: Vec<u8>, cx: &mut Cx) {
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

fn row_sql(out: &Output, row: Option<usize>, vals: Option<&[String]>) -> Result<String> {
    let table = ident(out.table.as_deref().context("Read-only result")?);
    let key = out.key().context("Primary key required")?;
    let condition = if let Some(r) = row {
        let value = out.rows[r][key].as_deref().context("Missing primary key")?;
        format!("{} = {}", ident(&out.cols[key].name), literal(value))
    } else {
        String::new()
    };
    let Some(vals) = vals else {
        ensure!(row.is_some(), "Select a row");
        return Ok(format!("DELETE FROM {table} WHERE {condition};"));
    };
    let mut fields = vec![];
    let join = out.source.trim() == db::RECENT.trim();
    let mut prefix = String::new();
    for (i, (col, value)) in out.cols.iter().zip(vals).enumerate() {
        if let Some(r) = row {
            if out.rows[r][i].as_deref().unwrap_or("NULL") == value {
                continue;
            }
        } else if value.is_empty() {
            continue;
        }
        let val = if value == "NULL" {
            "NULL".into()
        } else {
            literal(value)
        };
        if join && col.name == "customer_name" {
            if row.is_some() {
                prefix = format!(
                    "UPDATE customers SET name={val} WHERE id=(SELECT customer_id FROM orders WHERE {condition});\n"
                );
            } else {
                prefix = format!(
                    "INSERT INTO customers(name) SELECT {val} WHERE NOT EXISTS (SELECT 1 FROM customers WHERE name={val});\n"
                );
                fields.push((
                    "customer_id".into(),
                    format!("(SELECT id FROM customers WHERE name={val} LIMIT 1)"),
                ));
            }
        } else {
            fields.push((ident(&col.name), val))
        }
    }
    if row.is_some() {
        if fields.is_empty() {
            ensure!(!prefix.is_empty(), "No changes");
            return Ok(prefix);
        }
        let set = fields
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(", ");
        Ok(format!(
            "{prefix}UPDATE {table} SET {set} WHERE {condition};"
        ))
    } else if fields.is_empty() {
        Ok(format!("INSERT INTO {table} DEFAULT VALUES;"))
    } else {
        let (names, values): (Vec<_>, Vec<_>) = fields.into_iter().unzip();
        Ok(format!(
            "{prefix}INSERT INTO {table} ({}) VALUES ({});",
            names.join(", "),
            values.join(", ")
        ))
    }
}
