use super::*;
use crate::schema::Prop::Columns;
use crate::schema::{Prop::*, *};
use anyhow::{Context as _, Result, ensure};

const SECTIONS: [(&str, &str, &str); 6] = [
    ("Columns", "Column", "columns-3"),
    ("Indexes", "Index", "layers"),
    ("Foreign Keys", "Foreign Key", "link-horizontal"),
    ("Unique", "Unique", "fingerprint-pattern"),
    ("Triggers", "Trigger", "zap"),
    ("SQL Preview", "SQL", "square-terminal"),
];
const HEADERS: [&[&str]; 5] = [
    &[
        "Name", "Type", "Length", "Decimals", "Not Null", "Key", "Comment",
    ],
    &["Name", "Columns", "Order", "Method"],
    &[
        "Name",
        "Columns",
        "References",
        "Referenced columns",
        "On Update",
        "On Delete",
    ],
    &["Name", "Columns", "Order", "Method"],
    &["Name", "Timing", "Event", "When", "Body"],
];
type Entry = Item<Input>;
#[derive(Clone)]
pub enum Cmd {
    Section(usize),
    PreviewChanges(bool),
    Select(Option<usize>),
    Add,
    Remove,
    Discard,
    Reload,
    Apply,
    Move(isize),
    Reset,
    Primary(usize),
    Required(usize),
    Auto,
    Choose(usize, Prop),
    Set(usize, Prop, String),
    Include(String),
    KeyOrder(String, Option<bool>),
    PairMenu(usize, usize, Prop),
    PairCount(usize, Option<usize>),
}
use Cmd::Remove;
use Cmd::*;
pub struct Designer {
    base: Model,
    name: Input,
    rows: [Vec<Entry>; 5],
    base_positions: HashMap<EntityId, usize>,
    section: usize,
    changes_only: bool,
    selected: Option<usize>,
    widths: HashMap<(usize, usize), f32>,
    error: String,
    scroll: ScrollHandle,
}
fn field(cx: &mut Cx, value: &str, hint: &str) -> Input {
    let f = Field::new(cx, value, hint, false);
    cx.observe(&f, |_, _, cx| cx.notify()).detach();
    f
}
// Track the field identity, including while the user clears a name and retypes it.
fn watch_name(input: &Input, cx: &mut Cx) {
    let mut previous = input.read(cx).value.trim().to_owned();
    cx.observe(input, move |s, input, cx| {
        let next = input.read(cx).value.trim().to_owned();
        if next.is_empty() || next == previous {
            return;
        }
        let Some(d) = s.tab().designer.as_ref() else {
            return;
        };
        let table = d.name == input;
        // A partial name may match another column while typing. Do not retarget its references.
        if !table
            && d.rows[COL]
                .iter()
                .any(|c| c.fields[&Name] != input && value(c, Name, cx).eq_ignore_ascii_case(&next))
        {
            return;
        }
        let old = std::mem::replace(&mut previous, next.clone());
        if old.is_empty() || (!table && !d.rows[COL].iter().any(|c| c.fields[&Name] == input)) {
            return;
        }
        for section in [IDX, UNIQUE, FK] {
            for row in &d.rows[section] {
                if table {
                    if section == FK && value(row, References, cx) == old {
                        set(row, References, &next, cx);
                    }
                    continue;
                }
                for key in [Columns, RefColumns] {
                    if key == RefColumns
                        && (section != FK
                            || value(row, References, cx) != d.name.read(cx).value.trim())
                    {
                        continue;
                    }
                    let list = value(row, key, cx);
                    if list.split(',').any(|n| n.trim() == old) {
                        let updated = list
                            .split(',')
                            .map(|n| {
                                if n.trim() == old {
                                    next.as_str()
                                } else {
                                    n.trim()
                                }
                            })
                            .collect::<Vec<_>>()
                            .join(", ");
                        set(row, key, &updated, cx);
                    }
                }
            }
        }
        cx.notify();
    })
    .detach();
}
fn entry(r: &Record, cx: &mut Cx) -> Entry {
    r.map(|k, v| {
        let f = field(
            cx,
            v,
            match k {
                Name => "Name",
                Comment => "Add comment",
                Condition => "Optional SQL condition",
                Body => "Enter trigger SQL",
                DefaultValue => "Enter a value",
                Expression => "e.g. quantity * price",
                Columns => "Column names",
                RefColumns => "Referenced columns",
                _ => "—",
            },
        );
        if k == Name {
            watch_name(&f, cx);
        }
        if k == Body {
            f.update(cx, |f, _| f.multiline = true);
        }
        f
    })
}
fn value<'a>(e: &'a Entry, k: Prop, cx: &'a App) -> &'a str {
    if k == Order {
        return e.order.label();
    }
    &e.fields[&k].read(cx).value
}
fn set(e: &Entry, k: Prop, v: &str, cx: &mut App) {
    e.fields[&k].update(cx, |f, cx| f.set(v.into(), cx));
}
fn auto_type(dialect: Option<server::Dialect>, ty: &str) -> bool {
    match dialect {
        None => ty == "INTEGER",
        Some(server::Dialect::Postgres) => matches!(ty, "SMALLINT" | "INTEGER" | "BIGINT"),
        Some(server::Dialect::MySql) => matches!(
            ty.split_whitespace().next(),
            Some("TINYINT" | "SMALLINT" | "MEDIUMINT" | "INTEGER" | "INT" | "BIGINT")
        ),
    }
}
impl Designer {
    fn new(base: Model, cx: &mut Cx) -> Self {
        let name = field(cx, &base.name, "Table name");
        watch_name(&name, cx);
        let rows: [Vec<Entry>; 5] =
            std::array::from_fn(|i| base.rows[i].iter().map(|r| entry(r, cx)).collect());
        let base_positions = rows
            .iter()
            .flat_map(|section| {
                section
                    .iter()
                    .enumerate()
                    .map(|(i, r)| (r.fields[&Name].entity_id(), i))
            })
            .collect();
        Self {
            name,
            rows,
            base_positions,
            base,
            section: 0,
            changes_only: false,
            selected: None,
            widths: Default::default(),
            error: String::new(),
            scroll: Default::default(),
        }
    }
    fn snapshot(&self, cx: &App) -> Model {
        Model {
            name: self.name.read(cx).value.trim().into(),
            rows: std::array::from_fn(|i| {
                self.rows[i]
                    .iter()
                    .map(|r| r.map(|_, v| v.read(cx).value.trim().to_string()))
                    .collect()
            }),
            ..self.base.clone()
        }
    }
    pub(super) fn preview_sql(&self, cx: &App) -> Result<String> {
        let draft = self.snapshot(cx);
        if draft.dialect.is_some() {
            return server::preview(&draft, &self.base, self.changes_only);
        }
        if !self.changes_only {
            draft.create_script(&self.base)
        } else if draft == self.base {
            Ok(String::new())
        } else {
            Ok(draft.plan(&self.base)?.join("\n\n"))
        }
    }
    pub fn title(&self, cx: &App) -> String {
        let s = self.name.read(cx).value.trim();
        if s.is_empty() {
            "New Table".into()
        } else {
            s.into()
        }
    }
    // The tab strip checks every open designer on hover. Compare the borrowed
    // values in snapshot order without cloning any fields or building a Model.
    fn section_changed(&self, i: usize, cx: &App) -> bool {
        let entries = &self.rows[i];
        let base = &self.base.rows[i];
        entries.len() != base.len()
            || entries
                .iter()
                .zip(base)
                .any(|(row, old)| Self::changed(row, old, cx))
    }
    fn changed(row: &Entry, old: &Record, cx: &App) -> bool {
        row.key != old.key
            || row.order != old.order
            || row.required != old.required
            || row.auto != old.auto
            || row.original != old.original
            || row.raw != old.raw
            || row.members != old.members
            || !row
                .fields
                .iter()
                .map(|(k, v)| (k, v.read(cx).value.trim()))
                .eq(old.fields.iter().map(|(k, v)| (k, v.as_str())))
    }
    pub(super) fn index_key(&self, name: &str, cx: &App) -> Option<(usize, Option<bool>)> {
        let row = self.rows.get(self.section)?.get(self.selected?)?;
        let position = value(row, Columns, cx)
            .split(',')
            .position(|v| v.trim() == name)?;
        let descending =
            (value(row, Method, cx) == "BTREE").then(|| row.order.descending(position));
        Some((position, descending))
    }
    pub fn dirty(&self, cx: &App) -> bool {
        self.name.read(cx).value.trim() != self.base.name
            || (0..self.rows.len()).any(|i| self.section_changed(i, cx))
    }
    fn creating(&self) -> bool {
        self.base.name.is_empty()
    }
    fn move_to(&mut self, i: usize, j: usize) {
        if self.section == COL && self.base.reason.is_empty() && i != j && j < self.rows[COL].len()
        {
            let item = self.rows[COL].remove(i);
            self.rows[COL].insert(j, item);
            self.selected = Some(j);
        }
    }
    fn normalize_keys(&mut self, cx: &App) {
        let mut keys = self.rows[COL]
            .iter_mut()
            .filter(|e| e.key > 0)
            .collect::<Vec<_>>();
        keys.sort_by_key(|e| e.key);
        let single = keys.len() == 1;
        for (i, e) in keys.into_iter().enumerate() {
            e.key = i + 1;
            e.required = true;
            e.auto &= auto_type(self.base.dialect, value(e, Type, cx))
                && (single || self.base.dialect.is_some());
        }
    }
    fn column_names(&self, cx: &App) -> Vec<String> {
        self.rows[COL]
            .iter()
            .map(|r| value(r, Name, cx).trim())
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect()
    }
    fn choices(&self, k: Prop, s: &Workspace, cx: &App) -> Vec<String> {
        let items: &[_] = match k {
            Type if self.base.dialect == Some(server::Dialect::Postgres) => &[
                "INTEGER",
                "TEXT",
                "REAL",
                "BYTEA",
                "NUMERIC",
                "VARCHAR",
                "CHAR",
                "DECIMAL",
                "BOOLEAN",
                "DATE",
                "TIMESTAMP",
                "TIMESTAMPTZ",
                "TIME",
                "TIMETZ",
                "INTERVAL",
                "BIT",
                "VARBIT",
                "BIGINT",
                "SMALLINT",
                "DOUBLE PRECISION",
                "JSON",
                "JSONB",
                "UUID",
            ],
            Type => &[
                "INTEGER",
                "TEXT",
                "REAL",
                "BLOB",
                "NUMERIC",
                "VARCHAR",
                "CHAR",
                "DECIMAL",
                "BOOLEAN",
                "DATE",
                "DATETIME",
                "TIME",
                "TIMESTAMP",
                "BIGINT",
                "SMALLINT",
                "FLOAT",
                "DOUBLE",
                "JSON",
            ],
            Mode => &["None", "Value", "Expression", "NULL"],
            Collation => &["BINARY", "NOCASE", "RTRIM"],
            Generated if self.base.dialect == Some(server::Dialect::Postgres) => {
                &["None", "Stored"]
            }
            Generated => &["None", "Virtual", "Stored"],
            Order => &["ASC", "DESC"],
            Method => self.base.index_methods(self.section == UNIQUE),
            Columns => return self.column_names(cx),
            Timing => &["BEFORE", "AFTER"],
            Event => &["INSERT", "UPDATE", "DELETE"],
            References => {
                let mut tables = s
                    .session()
                    .map(|sess| sess.schema.tables.clone())
                    .unwrap_or_default();
                let name = self.name.read(cx).value.trim();
                if !name.is_empty() && !tables.iter().any(|n| n == name) {
                    tables.push(name.into());
                }
                return tables;
            }
            OnUpdate | OnDelete if self.base.dialect == Some(server::Dialect::MySql) => {
                &["NO ACTION", "CASCADE", "RESTRICT", "SET NULL"]
            }
            OnUpdate | OnDelete => &[
                "NO ACTION",
                "CASCADE",
                "RESTRICT",
                "SET NULL",
                "SET DEFAULT",
            ],
            _ => &[],
        };
        items.iter().map(|s| s.to_string()).collect()
    }
}
impl Workspace {
    fn design_menu(&mut self, items: menu::Entries, current: &str) {
        self.popup(items);
        if let Some(menu) = &mut self.menu {
            menu.highlighted = false;
            if let Some(i) = menu.entries.iter().position(|(v, _)| v == current) {
                menu.index = i;
                menu.highlighted = true;
                menu.scroll.scroll_to_item(i);
            }
        }
    }
    fn referenced_key(
        &self,
        d: &Designer,
        table: &str,
        position: usize,
        cx: &App,
    ) -> Option<String> {
        if table == d.name.read(cx).value.trim() {
            return d.rows[COL]
                .iter()
                .find(|f| f.key == position + 1)
                .map(|f| value(f, Name, cx).to_owned());
        }
        self.session()?
            .schema
            .primary_keys
            .get(table)?
            .get(position)
            .cloned()
    }
    pub(super) fn new_design(&mut self, w: &mut Window, cx: &mut Cx) {
        self.design_in(self.tab().target.clone(), w, cx)
    }
    pub(super) fn design_in(&mut self, t: Target, w: &mut Window, cx: &mut Cx) {
        self.serial += 1;
        let mut tab = Tab::new(
            self.serial,
            t.clone(),
            "New Table",
            "",
            Some(String::new()),
            cx,
        );
        let mut model = Model::blank();
        model.dialect = match self.settings.profiles[t.profile].kind.as_str() {
            "MySQL" => Some(server::Dialect::MySql),
            "PostgreSQL" => Some(server::Dialect::Postgres),
            _ => None,
        };
        if matches!(
            self.sessions.get(&t).and_then(|s| s.db.as_ref()),
            Some(Database::Local(_))
        ) {
            model.dialect = None;
        }
        let d = Designer::new(model, cx);
        d.name.read(cx).focus.clone().focus(w, cx);
        tab.structure = true;
        tab.designer = Some(d);
        self.tabs.push(tab);
        self.activate(self.tabs.len() - 1, cx);
    }
    pub(super) fn load_design(&mut self, cx: &mut Cx) {
        if !self.tab().structure || self.tab().designer.is_some() || self.active_busy().is_some() {
            return;
        }
        let Some(table) = self.tab().table.clone() else {
            return;
        };
        let id = self.tab().id;
        let target = self.tab().target.clone();
        self.tab_mut().structure_error.clear();
        self.read_session(
            target.clone(),
            cx,
            move |db| db.model(&table),
            move |s, result, cx| {
                if let Some(tab) = s.tabs.iter_mut().find(|t| t.id == id && t.target == target) {
                    match result {
                        Ok(model) => {
                            tab.designer = Some(Designer::new(model, cx));
                        }
                        Err(e) => tab.structure_error = e.to_string(),
                    }
                }
                if s.tab().id != id || !s.tab().structure {
                    s.load_active(cx);
                }
            },
        );
    }
    pub(super) fn drag_design(&mut self, pos: Point<Pixels>) {
        let Some(d) = self.tabs[self.active].designer.as_mut() else {
            return;
        };
        match self.drag {
            Some(Drag::DesignerWidth(i, base, x)) => {
                d.widths.insert(
                    (d.section, i),
                    (base + f32::from(pos.x) - x).clamp(54., 700.),
                );
            }
            Some(Drag::DesignerRow(i, y)) => {
                let row_height = self.settings.design_row_height();
                let by = ((f32::from(pos.y) - y) / row_height).round() as isize;
                let j = i
                    .saturating_add_signed(by)
                    .min(d.rows[COL].len().saturating_sub(1));
                if j != i {
                    d.move_to(i, j);
                    self.drag = Some(Drag::DesignerRow(j, y + (j as f32 - i as f32) * row_height));
                }
            }
            _ => {}
        }
    }
    fn apply_design(&mut self, d: &Designer, cx: &mut Cx) -> Result<()> {
        let m = d.snapshot(cx);
        let target = self.tab().target.clone();
        ensure!(self.profile().online, "Connect first");
        self.ensure_db(&target)?;
        let session = self.sessions.get_mut(&target).unwrap();
        let db = session.db.as_mut().context("Database busy")?;
        let start = Instant::now();
        let sql = db.apply(&m, &d.base)?;
        session.schema = db.catalog()?;
        let saved = if d.creating() {
            None
        } else {
            db.model(&m.name).ok()
        };
        session.record_write(sql, start);
        self.sync_history(&target, cx);
        self.invalidate(&target, Some(self.tab().id), cx);
        self.reveal_tables(&target, cx);
        self.rename_member(&target, &d.base.name, &m.name, cx);
        self.selected_node = explorer::Node::Object(target.clone(), "Tables", m.name.clone());
        let tab = self.tab_mut();
        if let Some(model) = saved {
            let mut loaded = Designer::new(model, cx);
            loaded.section = d.section;
            loaded.changes_only = d.changes_only;
            loaded.widths = d.widths.clone();
            tab.designer = Some(loaded);
        }
        tab.title = m.name.clone();
        tab.table = Some(m.name.clone());
        tab.structure = !d.creating();
        tab.selected = None;
        tab.hidden.clear();
        tab.data = Default::default();
        tab.filter = None;
        self.reload(cx);
        self.toast(
            if d.creating() {
                "Table created"
            } else {
                "Changes applied"
            },
            cx,
        );
        Ok(())
    }
    pub(super) fn schema_edit(&mut self, cmd: Cmd, w: &mut Window, cx: &mut Cx) {
        let Some(mut d) = self.tab_mut().designer.take() else {
            return;
        };
        let section = d.section;
        let writable = d.base.reason.is_empty() && self.active_busy().is_none();
        d.error.clear();
        match cmd {
            PreviewChanges(changes) => {
                d.changes_only = changes;
                self.focus.focus(w, cx);
            }
            Section(i) => {
                d.section = i;
                d.selected = None;
                self.focus.focus(w, cx);
                d.scroll = Default::default();
            }
            Select(i) => {
                d.selected = i;
                if i.is_none() {
                    self.focus.focus(w, cx);
                }
            }
            Reset => d.widths.retain(|(s, _), _| *s != section),
            Reload if writable && !d.dirty(cx) && !d.creating() => {
                Arc::make_mut(&mut self.tab_mut().data).grid_metadata = None;
                self.tab_mut().stale = true;
                self.load_design(cx);
                return;
            }
            Discard => {
                let changes = d.changes_only;
                d = Designer::new(d.base, cx);
                d.changes_only = changes;
                d.section = section;
                self.focus.focus(w, cx);
            }
            Apply if writable && d.dirty(cx) => {
                self.focus.focus(w, cx);
                if !d.creating() && (section != PREVIEW || !d.changes_only) {
                    d.changes_only = true;
                    d.section = PREVIEW;
                    d.selected = None;
                } else {
                    match self.apply_design(&d, cx) {
                        Ok(()) => return,
                        Err(e) => d.error = e.to_string(),
                    }
                }
            }
            _ if !writable || section == PREVIEW => {}
            Add => {
                let table = if d.name.read(cx).value.trim().is_empty() {
                    "new_table"
                } else {
                    d.name.read(cx).value.trim()
                };
                let n = d.rows[section].len() + 1;
                let name = match section {
                    IDX => format!("idx_{table}_{n}"),
                    UNIQUE => format!("uq_{table}_{n}"),
                    TRIGGER => format!("trg_{table}_insert"),
                    FK => format!("fk_{table}_{n}"),
                    _ => String::new(),
                };
                let mut record = Record::new(section, &name);
                if section == TRIGGER && d.base.dialect == Some(server::Dialect::Postgres) {
                    record.put(Body, "");
                }
                let e = entry(&record, cx);
                if record.fields.contains_key(&Body) && record.val(Body).is_empty() {
                    e.fields[&Body].update(cx, |f, _| f.hint = "EXECUTE FUNCTION …".into());
                }
                e.fields[&Name].update(cx, |f, _| f.select_all());
                e.fields[&Name].read(cx).focus.clone().focus(w, cx);
                d.selected = Some(d.rows[section].len());
                d.rows[section].push(e);
                d.scroll.scroll_to_bottom();
            }
            Remove => {
                if let Some(i) = d.selected
                    && (section != COL || d.rows[section].len() > 1)
                {
                    d.rows[section].remove(i);
                    d.selected = None;
                    d.normalize_keys(cx);
                    self.focus.focus(w, cx);
                }
            }
            Move(by) => {
                if let Some(i) = d.selected {
                    d.move_to(i, i.saturating_add_signed(by));
                }
            }
            Required(i) => {
                let e = &mut d.rows[COL][i];
                if e.key == 0 {
                    e.required = !e.required;
                }
                d.selected = Some(i);
            }
            Primary(i) => {
                let e = &mut d.rows[COL][i];
                if value(e, Generated, cx) == "None" {
                    e.key = if e.key == 0 { usize::MAX } else { 0 };
                    e.auto = false;
                    d.normalize_keys(cx);
                }
                d.selected = Some(i);
            }
            Auto => {
                if let Some(i) = d.selected {
                    let e = &mut d.rows[COL][i];
                    e.auto = !e.auto;
                    if e.auto && d.base.dialect.is_some() {
                        set(e, Mode, "None", cx);
                        set(e, DefaultValue, "", cx);
                    }
                }
            }
            Choose(i, k) => {
                d.selected = Some(i);
                let items = d
                    .choices(k, self, cx)
                    .into_iter()
                    .map(|v| {
                        let cmd = if k == Columns {
                            Include(v.clone())
                        } else {
                            Set(i, k, v.clone())
                        };
                        (v, SchemaEdit(cmd))
                    })
                    .collect();
                let row = &d.rows[section][i];
                self.design_menu(items, value(row, k, cx));
                if k == Order
                    && value(row, Columns, cx).contains(',')
                    && let Some(menu) = &mut self.menu
                {
                    menu.breaks.push(menu.entries.len());
                    menu.entries
                        .extend(value(row, Columns, cx).split(',').map(|name| {
                            let name = name.trim().to_string();
                            (name.clone(), SchemaEdit(KeyOrder(name, None)))
                        }));
                }
            }
            Set(i, Order, v) => {
                d.rows[section][i].order.set_uniform(&v);
            }
            Set(i, k, v) => {
                if k == Method && v != "BTREE" {
                    d.rows[section][i].order = IndexOrder::Asc;
                }
                let e = &d.rows[section][i];
                let changing_type = k == Type && value(e, Type, cx) != v;
                let changing_table = k == References && value(e, References, cx) != v;
                set(e, k, &v, cx);
                if changing_table {
                    set(
                        e,
                        RefColumns,
                        &value(e, Columns, cx)
                            .split(',')
                            .enumerate()
                            .map(|(index, _)| {
                                self.referenced_key(&d, &v, index, cx).unwrap_or_default()
                            })
                            .collect::<Vec<_>>()
                            .join(", "),
                        cx,
                    );
                }
                if k == Mode || k == Generated {
                    set(e, DefaultValue, "", cx);
                }
                if k == Generated {
                    set(e, Mode, "None", cx);
                    set(e, Expression, "", cx);
                }
                if changing_type {
                    if d.base.dialect == Some(server::Dialect::MySql) {
                        set(e, Collation, "BINARY", cx);
                    }
                    set(e, Length, "", cx);
                    set(e, Decimals, "", cx);
                    d.normalize_keys(cx);
                }
            }
            PairMenu(i, index, k) => {
                d.selected = Some(i);
                let e = &d.rows[FK][i];
                let table = value(e, References, cx);
                let options = if k == Columns || table == d.name.read(cx).value.trim() {
                    d.column_names(cx)
                } else {
                    self.session()
                        .and_then(|s| s.schema.columns.get(table))
                        .cloned()
                        .unwrap_or_default()
                };
                let mut names = value(e, k, cx)
                    .split(',')
                    .map(str::trim)
                    .map(str::to_owned)
                    .collect::<Vec<_>>();
                names.resize(names.len().max(index + 1), String::new());
                let current = names[index].clone();
                let items = options
                    .into_iter()
                    .map(|name| {
                        names[index].clone_from(&name);
                        (name, SchemaEdit(Set(i, k, names.join(", "))))
                    })
                    .collect();
                self.design_menu(items, &current);
            }
            PairCount(i, remove) => {
                d.selected = Some(i);
                let e = &d.rows[FK][i];
                let count = value(e, Columns, cx).split(',').count();
                let reference = self
                    .referenced_key(&d, value(e, References, cx), count, cx)
                    .unwrap_or_default();
                for (k, default) in [(Columns, String::new()), (RefColumns, reference)] {
                    let mut fields = value(e, k, cx)
                        .split(',')
                        .map(str::trim)
                        .collect::<Vec<_>>();
                    fields.resize(count, "");
                    if let Some(index) = remove {
                        fields.remove(index);
                    } else {
                        fields.push(&default);
                    }
                    set(e, k, &fields.join(", "), cx);
                }
            }
            Include(n) => {
                if let Some(i) = d.selected {
                    let e = &mut d.rows[section][i];
                    let mut cols = value(e, Columns, cx)
                        .split(',')
                        .map(str::trim)
                        .filter(|x| !x.is_empty())
                        .map(str::to_owned)
                        .collect::<Vec<_>>();
                    if let Some(position) = cols.iter().position(|v| v == &n) {
                        cols.remove(position);
                        if let IndexOrder::Mixed(keys) = &mut e.order
                            && position < keys.len()
                        {
                            keys.remove(position);
                            e.order = IndexOrder::from_descending(std::mem::take(keys));
                        }
                    } else {
                        cols.push(n);
                        if let IndexOrder::Mixed(keys) = &mut e.order {
                            keys.push(false);
                        }
                    }
                    set(e, Columns, &cols.join(", "), cx)
                }
            }
            KeyOrder(name, descending) => {
                if let Some(i) = d.selected
                    && let Some((position, Some(current))) = d.index_key(&name, cx)
                {
                    let e = &mut d.rows[section][i];
                    let mut keys = value(e, Columns, cx)
                        .split(',')
                        .enumerate()
                        .map(|(j, _)| e.order.descending(j))
                        .collect::<Vec<_>>();
                    keys[position] = descending.unwrap_or(!current);
                    e.order = IndexOrder::from_descending(keys);
                }
            }
            _ => {}
        }
        self.tab_mut().designer = Some(d);
    }
    pub(super) fn table_toolbar(&self, width: f32) -> Div {
        let p = self.theme;
        row()
            .h(px(ui::ACTION_BAR_HEIGHT))
            .flex_none()
            .bg(p.bar)
            .border_b_1()
            .border_color(p.line)
            .px(px(if width <= 620. {
                5.
            } else if width <= 960. {
                10.
            } else {
                12.
            }))
            .text_size(px(ui::FONT_SIZE))
            .overflow_hidden()
    }
    pub(super) fn view_switch(&self, width: f32, cx: &Cx) -> Div {
        let p = self.theme;
        let compact = width <= 620.;
        let mut switch = row()
            .debug_selector(|| "view-switch".into())
            .h(px(26.))
            .overflow_hidden()
            .flex_none()
            .p(px(2.))
            .mr(px(3.))
            .bg(p.hover)
            .rounded(px(8.));
        for (design, label, symbol, size) in [
            (false, "Data", "table-2", 65.),
            (true, "Structure", "table-properties", 91.),
        ] {
            let active = design == self.tab().structure;
            let color = if active { p.blue } else { p.dim };
            switch = switch.child(hit(
                ui::segment(p, label, active)
                    .debug_selector(|| format!("view-{label}"))
                    .when(compact, |d| d.tooltip(ui::tip(p, label)))
                    .h_full()
                    .w(px(if compact { 26. } else { size }))
                    .gap(px(6.))
                    .child(icon(symbol, 14., color))
                    .when(!compact, |r| r.child(label)),
                Design(design),
                cx,
            ));
        }
        switch
    }

    pub(super) fn structure(&self, width: f32, cx: &Cx) -> Div {
        let p = self.theme;
        let mut root = col().flex_1().bg(p.bg).text_size(px(ui::FONT_SIZE));
        let mut bar = self.table_toolbar(width);
        let Some(d) = self.tab().designer.as_ref() else {
            return root.child(bar.child(self.view_switch(width, cx))).child(
                row()
                    .p(px(22.))
                    .gap(px(8.))
                    .when(self.active_busy().is_some(), |d| d.child(ui::spinner(p)))
                    .child(if self.tab().structure_error.is_empty() {
                        "Loading structure…".to_string()
                    } else {
                        self.tab().structure_error.clone()
                    }),
            );
        };
        let section = d.section;
        let preview = section == PREVIEW;
        let creating = d.creating();
        let name = d.name.read(cx).value.trim();
        let changed: [bool; 5] = std::array::from_fn(|i| d.section_changed(i, cx));
        let changes = changed.iter().filter(|&&v| v).count();
        let unsaved = if p.dark { rgb(0x514420) } else { rgb(0xfff2b3) };
        let dirty = changes != 0 || name != d.base.name;
        let mut keys = d.rows[COL]
            .iter()
            .filter(|r| r.key != 0)
            .collect::<Vec<_>>();
        keys.sort_by_key(|r| r.key);
        let editable = d.base.reason.is_empty() && self.active_busy().is_none();
        let compact = width < 800.;
        let act = |ok, cmd| if ok { SchemaEdit(cmd) } else { Noop };
        let sql = if preview {
            d.preview_sql(cx)
        } else {
            Ok(String::new())
        };
        bar = bar
            .child(if creating {
                row()
                    .w(px(if compact { 165. } else { 243. }))
                    .h(px(26.))
                    .gap(px(8.))
                    .px(px(10.))
                    .bg(if name != d.base.name {
                        unsaved
                    } else {
                        p.input
                    })
                    .rounded(px(7.))
                    .border_1()
                    .border_color(p.line)
                    .child(icon("table-2", 15., p.blue))
                    .child(gap().h_full().child(d.name.clone()))
            } else {
                self.view_switch(width, cx)
            })
            .child(vline(p));
        let one = SECTIONS[section].1;
        if preview {
            bar = bar.child(btn(
                p,
                "copy",
                "Copy SQL",
                sql.as_ref()
                    .ok()
                    .filter(|s| !s.is_empty())
                    .map_or(Noop, |s| Copy(s.clone())),
                cx,
            ));
        } else {
            bar = bar
                .child(btn(
                    p,
                    "plus",
                    &format!("Add {one}"),
                    act(editable, Add),
                    cx,
                ))
                .child(
                    btn(
                        p,
                        "trash",
                        if compact { "" } else { "Remove" },
                        act(
                            editable
                                && d.selected.is_some()
                                && (section != COL || d.rows[COL].len() > 1),
                            Remove,
                        ),
                        cx,
                    )
                    .when(compact, |d| d.tooltip(ui::tip(p, format!("Remove {one}")))),
                )
                .child(
                    ui::icon_btn(
                        p,
                        "move-horizontal",
                        "Reset column widths",
                        SchemaEdit(Reset),
                        cx,
                    )
                    .debug_selector(|| "structure-reset-widths".into()),
                );
        }
        if !creating {
            bar = bar.child(ui::icon_btn(
                p,
                "refresh-cw",
                "Reload table structure",
                act(!dirty && self.active_busy().is_none(), Reload),
                cx,
            ));
        }
        root = root.child(bar.child(gap()).child(self.transaction(compact, cx)));
        let mut tabs = row()
            .id("design-tabs")
            .overflow_x_scroll()
            .h(px(34.))
            .flex_none()
            .px(px(10.))
            .border_b_1()
            .border_color(p.line);
        for (i, (title, _, symbol)) in SECTIONS.iter().enumerate() {
            let current = i == section;
            let c = if current { p.blue } else { p.dim };
            tabs = tabs.child(hit(
                ui::tab(p, ("schema-tab", i), current)
                    .debug_selector(|| format!("schema-tab-{i}"))
                    .font_weight(FontWeight::MEDIUM)
                    .child(icon(symbol, 15., c))
                    .child(*title)
                    .when(i != PREVIEW, |r| {
                        r.child(
                            row()
                                .h(px(16.))
                                .px(px(6.))
                                .rounded(px(5.))
                                .debug_selector(|| format!("design-count-{i}"))
                                .bg(if changed[i] {
                                    unsaved
                                } else if current {
                                    p.selected
                                } else {
                                    p.head
                                })
                                .when(changed[i], |r| r.text_color(p.ink))
                                .text_size(px(11.))
                                .child(d.rows[i].len().to_string()),
                        )
                    }),
                SchemaEdit(Section(i)),
                cx,
            ));
        }
        root = root.child(tabs);
        if preview {
            let mut toggle = row().p(px(2.)).bg(p.hover).rounded(px(8.)).flex_none();
            for (changes, label) in [(false, "Full SQL"), (true, "Changes")] {
                let active = d.changes_only == changes;
                toggle = toggle.child(hit(
                    ui::segment(p, label, active)
                        .debug_selector(|| format!("preview-{label}"))
                        .w(px(97.))
                        .h(px(26.))
                        .text_size(px(12.))
                        .child(label),
                    SchemaEdit(PreviewChanges(changes)),
                    cx,
                ));
            }
            root = root.child(
                row()
                    .px(px(16.))
                    .h(px(40.))
                    .flex_none()
                    .gap(px(12.))
                    .child(toggle)
                    .child(div().truncate().text_color(p.dim).text_size(px(12.)).child(
                        if d.changes_only && !dirty {
                            ""
                        } else if d.changes_only {
                            "Pending changes"
                        } else {
                            "Complete definition"
                        },
                    )),
            );
            let mut code = col()
                .flex_1()
                .id(("sql-preview", usize::from(d.changes_only)))
                .overflow_y_scroll()
                .overflow_x_scroll()
                .p(px(20.))
                .gap(px(12.));
            if let Ok(script) = &sql {
                let removed = d.base.rows[COL]
                    .iter()
                    .filter(|r| !d.rows[COL].iter().any(|c| c.original == r.original))
                    .map(|r| r.val(Name))
                    .collect::<Vec<_>>();
                if d.changes_only && !removed.is_empty() {
                    code = code.child(div().text_color(rgb(0xef6852)).child(format!(
                        "Columns and their data will be removed: {}",
                        removed.join(", ")
                    )));
                }
                code = if script.is_empty() {
                    code.child(
                        row()
                            .flex_1()
                            .justify_center()
                            .gap(px(8.))
                            .debug_selector(|| "no-changes".into())
                            .text_color(p.dim)
                            .child(icon("circle-check", 16., p.dim))
                            .child("No changes"),
                    )
                } else {
                    code.child(ui::sql_code(p, script, self.settings.font))
                };
            }
            root = root.child(code);
        } else {
            let mut grid = col()
                .flex_1()
                .id(("design-grid", section))
                .debug_selector(|| "design-grid".into())
                .overflow_y_scroll()
                .overflow_x_scroll()
                .track_scroll(&d.scroll);
            let mysql = d.base.dialect == Some(server::Dialect::MySql);
            let headers = if section == TRIGGER && mysql {
                &["Name", "Timing", "Event", "Body"][..]
            } else {
                HEADERS[section]
            };
            let available = width.clamp(if section == FK { 920. } else { 800. }, 1160.);
            let mut sizes = match section {
                COL => vec![
                    available * 0.21,
                    available * 0.17,
                    available * 0.10,
                    available * 0.11,
                    76.,
                    60.,
                    available * 0.41 - 136.,
                ],
                FK => [0.18, 0.16, 0.16, 0.22, 0.14, 0.14]
                    .map(|v| available * v)
                    .to_vec(),
                TRIGGER if mysql => [0.24, 0.15, 0.15, 0.46].map(|v| available * v).to_vec(),
                TRIGGER => [0.22, 0.14, 0.14, 0.19, 0.31]
                    .map(|v| available * v)
                    .to_vec(),
                _ => vec![
                    available * 0.25,
                    available * 0.3,
                    available * 0.17,
                    available * 0.28,
                ],
            };
            for (j, v) in sizes.iter_mut().enumerate() {
                if let Some(n) = d.widths.get(&(section, j)) {
                    *v = *n;
                }
            }
            let total = sizes.iter().sum::<f32>();
            let mut header = row()
                .h(px(28.))
                .flex_none()
                .w(px(total))
                .bg(p.head)
                .text_color(p.dim)
                .border_b_1()
                .border_color(p.line)
                .font_weight(FontWeight::MEDIUM);
            for (i, &label) in headers.iter().enumerate() {
                let size = sizes[i];
                header = header.child(
                    row()
                        .relative()
                        .flex_none()
                        .h_full()
                        .w(px(size))
                        .border_r_1()
                        .border_color(p.grid)
                        .when_else(
                            section == COL && matches!(i, 4 | 5),
                            |r| r.justify_center(),
                            |r| r.pl(px(if i == 0 && section == COL { 32. } else { 14. })),
                        )
                        .child(label)
                        .child(
                            div()
                                .absolute()
                                .right_0()
                                .w(px(7.))
                                .h_full()
                                .cursor(CursorStyle::ResizeColumn)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        s.drag = Some(Drag::DesignerWidth(
                                            i,
                                            size,
                                            f32::from(e.position.x),
                                        ));
                                    }),
                                ),
                        ),
                );
            }
            grid = grid.child(header);
            // Compare surviving rows in their original order so a deletion does not
            // make every subsequent row look modified.
            let mut originals = d.rows[section]
                .iter()
                .filter_map(|r| d.base_positions.get(&r.fields[&Name].entity_id()).copied())
                .collect::<Vec<_>>();
            originals.sort_unstable();
            let mut originals = originals.into_iter();
            for (i, r) in d.rows[section].iter().enumerate() {
                let active = d.selected == Some(i);
                let modified = changed[section]
                    && d.base_positions
                        .get(&r.fields[&Name].entity_id())
                        .is_none_or(|&old| {
                            originals.next() != Some(old)
                                || Designer::changed(r, &d.base.rows[section][old], cx)
                        });
                let row_height = self.settings.design_row_height();
                let height = match section {
                    FK => row_height * value(r, Columns, cx).split(',').count() as f32,
                    TRIGGER => row_height * if active { 3. } else { 1. },
                    _ => row_height,
                };
                let mut line = row()
                    .id(("design-row", i))
                    .debug_selector(|| format!("design-row-{i}"))
                    .h(px(height))
                    .w(px(total))
                    .flex_none()
                    .bg(if modified {
                        unsaved
                    } else if active {
                        p.selected
                    } else if i % 2 == 0 {
                        p.bg
                    } else {
                        p.alt
                    })
                    .border_b_1()
                    .border_color(p.grid)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, _, _, cx| {
                            if let Some(d) = s.tab_mut().designer.as_mut() {
                                d.selected = Some(i);
                                cx.notify();
                            }
                        }),
                    );
                for (j, &size) in sizes.iter().enumerate() {
                    let mut cell = row()
                        .w(px(size))
                        .h_full()
                        .flex_none()
                        .overflow_hidden()
                        .border_r_1()
                        .border_color(p.grid);
                    if section == COL && editable {
                        cell = match j {
                            4 => {
                                let hint = if r.key != 0 {
                                    "Primary keys cannot be NULL"
                                } else if r.required {
                                    "Allow NULL"
                                } else {
                                    "Require a value"
                                };
                                line = line.child(hit(
                                    cell.id("required")
                                        .justify_center()
                                        .tooltip(ui::tip(p, hint))
                                        .child(ui::checkbox(p, r.required, r.key != 0)),
                                    SchemaEdit(Required(i)),
                                    cx,
                                ));
                                continue;
                            }
                            5 => {
                                let hint = if value(r, Generated, cx) != "None" {
                                    "Primary key selection unavailable for generated columns"
                                } else if r.key > 0 {
                                    "Remove from primary key"
                                } else {
                                    "Add to primary key"
                                };
                                line = line.child(hit(
                                    cell.id("primary-key")
                                        .justify_center()
                                        .tooltip(ui::tip(p, hint))
                                        .when(r.key > 0, |c| {
                                            c.child(icon("key-round", 15., rgb(0xffb800))).when(
                                                keys.len() > 1,
                                                |c| {
                                                    c.child(
                                                        div()
                                                            .mt(px(10.))
                                                            .text_size(px(10.))
                                                            .child(r.key.to_string()),
                                                    )
                                                },
                                            )
                                        }),
                                    SchemaEdit(Primary(i)),
                                    cx,
                                ));
                                continue;
                            }
                            1 => hit(
                                cell.px(px(14.))
                                    .text_color(p.blue)
                                    .child(value(r, Type, cx).to_owned())
                                    .child(gap())
                                    .child(icon("chevron-down", 12., p.dim)),
                                SchemaEdit(Choose(i, Type)),
                                cx,
                            ),
                            _ => {
                                let prop = match j {
                                    0 => Name,
                                    2 => Length,
                                    3 => Decimals,
                                    _ => Comment,
                                };
                                let enabled = match prop {
                                    Length if d.base.dialect == Some(server::Dialect::Postgres) => {
                                        matches!(
                                            value(r, Type, cx),
                                            "DECIMAL"
                                                | "NUMERIC"
                                                | "VARCHAR"
                                                | "CHAR"
                                                | "BIT"
                                                | "VARBIT"
                                        )
                                    }
                                    Decimals
                                        if d.base.dialect.is_some()
                                            && server::temporal(value(r, Type, cx)) =>
                                    {
                                        true
                                    }
                                    Length => matches!(
                                        value(r, Type, cx),
                                        "DECIMAL"
                                            | "NUMERIC"
                                            | "VARCHAR"
                                            | "CHAR"
                                            | "FLOAT"
                                            | "DOUBLE"
                                    ),
                                    Decimals => matches!(
                                        value(r, Type, cx),
                                        "DECIMAL" | "NUMERIC" | "FLOAT" | "DOUBLE"
                                    ),
                                    _ => true,
                                };
                                if j == 0 {
                                    cell = cell.child(
                                        row()
                                            .w(px(32.))
                                            .h_full()
                                            .justify_center()
                                            .cursor(CursorStyle::OpenHand)
                                            .id("drag-column")
                                            .tooltip(ui::tip(p, "Drag to reorder columns"))
                                            .child(icon("grip-vertical", 13., p.dim))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                                                    s.focus.focus(w, cx);
                                                    s.drag = Some(Drag::DesignerRow(
                                                        i,
                                                        f32::from(e.position.y),
                                                    ));
                                                }),
                                            ),
                                    );
                                } else {
                                    cell = cell.pl(px(14.));
                                }
                                cell.pr(px(8.))
                                    .when(j == 6, |d| d.text_color(p.dim))
                                    .when_else(
                                        enabled,
                                        |c| c.child(gap().h_full().child(r.fields[&prop].clone())),
                                        |c| c.text_color(p.dim).child("—"),
                                    )
                            }
                        };
                    } else if section == COL {
                        let text = match j {
                            4 => {
                                if r.required {
                                    "✓"
                                } else {
                                    ""
                                }
                            }
                            5 => {
                                if r.key > 0 {
                                    "PK"
                                } else {
                                    ""
                                }
                            }
                            _ => value(
                                r,
                                [Name, Type, Length, Decimals, Name, Name, Comment][j],
                                cx,
                            ),
                        };
                        cell = cell
                            .px(px(14.))
                            .child(div().truncate().child(text.to_owned()));
                    } else {
                        let k = match section {
                            IDX | UNIQUE => [Name, Columns, Order, Method][j],
                            FK => [Name, Columns, References, RefColumns, OnUpdate, OnDelete][j],
                            TRIGGER if mysql => [Name, Timing, Event, Body][j],
                            TRIGGER => [Name, Timing, Event, Condition, Body][j],
                            _ => unreachable!(),
                        };
                        cell = cell
                            .debug_selector(|| format!("design-{i}-{k:?}"))
                            .child(d.object_cell(i, k, editable, p, cx));
                    }
                    line = line.child(cell);
                }
                grid = grid.child(line);
            }
            if d.rows[section].is_empty() {
                grid = grid.child(
                    col()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap(px(12.))
                        .text_color(p.dim)
                        .child(icon(SECTIONS[section].2, 28., p.dim))
                        .child(format!("No {}", SECTIONS[section].0.to_lowercase()))
                        .child(
                            btn(p, "plus", &format!("Create {one}"), act(editable, Add), cx)
                                .text_color(p.blue),
                        ),
                );
            } else {
                grid = grid.child(
                    hit(div().flex_1().w_full(), SchemaEdit(Select(None)), cx).cursor_default(),
                );
            }
            root = root.child(
                col()
                    .flex_1()
                    .relative()
                    .child(grid)
                    .children(self.horizontal_scrollbar(&d.scroll, total, width, cx)),
            );
            if let Some(i) = d.selected
                && editable
                && section == COL
            {
                root = root.child(d.column_details(i, p, cx));
            }
        }
        let error = sql
            .as_ref()
            .err()
            .map_or_else(|| d.error.clone(), |e| e.to_string());
        if !error.is_empty() {
            root = root.child(
                row()
                    .flex_none()
                    .p(px(8.))
                    .text_color(rgb(0xe95362))
                    .child(error),
            );
        }
        let count = d.rows[COL].len();
        let status = if creating {
            format!(
                "{count} columns · {}",
                if dirty { "Unsaved table" } else { "New table" }
            )
        } else if !d.base.reason.is_empty() {
            d.base.reason.clone()
        } else if dirty {
            format!(
                "Unsaved changes in {changes} section{}",
                if changes == 1 { "" } else { "s" }
            )
        } else if keys.is_empty() {
            format!("{count} columns · No primary key")
        } else {
            let names = keys
                .iter()
                .map(|r| value(r, Name, cx).trim())
                .collect::<Vec<_>>();
            format!("{count} columns · Primary key · {}", names.join(", "))
        };
        let review = !creating && (!preview || !d.changes_only);
        let enabled = dirty && editable && !name.is_empty() && sql.is_ok();
        let label = if creating {
            "Create Table"
        } else if review {
            "Review Changes"
        } else {
            "Apply Changes"
        };
        root.child(
            row()
                .flex_none()
                .h(px(40.))
                .px(px(16.))
                .gap(px(8.))
                .bg(p.bar)
                .border_t_1()
                .border_color(p.line)
                .text_size(px(12.))
                .child(gap().truncate().text_color(p.dim).child(status))
                .when(d.base.reason.is_empty(), |r| {
                    r.child(btn(p, "undo-2", "Discard", act(dirty, Discard), cx))
                        .child(hit(
                            row()
                                .h(px(26.))
                                .rounded(px(7.))
                                .gap(px(6.))
                                .px(px(15.))
                                .text_color(rgb(0xffffff))
                                .bg(rgb(0x1878ed))
                                .id("apply-design")
                                .when(!enabled, |r| r.opacity(0.45))
                                .hover(|s| if enabled { s.bg(rgb(0x0869d8)) } else { s })
                                .child(icon(
                                    if review { "arrow-right" } else { "check" },
                                    15.,
                                    rgb(0xffffff),
                                ))
                                .child(label),
                            act(enabled, Apply),
                            cx,
                        ))
                }),
        )
    }
}

impl Designer {
    fn column_details(&self, i: usize, p: Theme, cx: &Cx) -> Div {
        let r = &self.rows[self.section][i];
        let v = |k| value(r, k, cx);
        let label = |text: &'static str, body: Div| {
            col()
                .gap(px(6.))
                .flex_1()
                .child(div().text_color(p.dim).text_size(px(12.)).child(text))
                .child(body)
        };
        let input = |k| row().child(field_box(p, &r.fields[&k]));
        let choice = |k| {
            hit(
                row()
                    .bg(p.input)
                    .border_1()
                    .border_color(p.line)
                    .rounded(px(6.))
                    .px(px(9.))
                    .h(px(28.))
                    .gap(px(8.))
                    .child(div().truncate().child(v(k).to_owned()))
                    .child(gap())
                    .child(icon("chevron-down", 13., p.dim)),
                if (k == Generated && r.key > 0) || (k == Mode && v(Generated) != "None") {
                    Noop
                } else {
                    SchemaEdit(Choose(i, k))
                },
                cx,
            )
        };
        let line = || row().gap(px(14.)).w_full();
        let detail =
            col()
                .flex_none()
                .p(px(16.))
                .gap(px(10.))
                .bg(p.alt)
                .border_t_1()
                .border_color(p.line)
                .child(
                    row()
                        .gap(px(8.))
                        .child(icon(SECTIONS[self.section].2, 15., p.blue))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(
                            if v(Name).is_empty() {
                                format!("New {}", SECTIONS[self.section].1)
                            } else {
                                v(Name).into()
                            },
                        ))
                        .child(gap())
                        .child(ui::icon_btn(
                            p,
                            "x",
                            "Close column details",
                            SchemaEdit(Select(None)),
                            cx,
                        )),
                );
        let generated = v(Generated) != "None";
        let auto = r.key == 1
            && auto_type(self.base.dialect, v(Type))
            && self.rows[COL].iter().filter(|c| c.key > 0).count() == 1;
        detail.child(
            line()
                .child(
                    label(
                        "Default value",
                        row()
                            .gap(px(6.))
                            .child(choice(Mode).flex_none())
                            .child(if generated {
                                div().flex_1().text_color(p.dim).child("—")
                            } else if v(Mode) == "NULL" {
                                div().child("NULL")
                            } else {
                                input(DefaultValue).flex_1()
                            }),
                    )
                    .flex_grow(2.)
                    .when(generated, |s| s.opacity(0.4)),
                )
                .when(self.base.dialect.is_none(), |s| {
                    s.child(label("Collation", choice(Collation)))
                })
                .when(self.base.dialect == Some(server::Dialect::MySql), |s| {
                    s.child(label("Collation", input(Collation)))
                })
                .child(
                    label("Generated type", choice(Generated)).when(r.key > 0, |s| s.opacity(0.4)),
                )
                .child(if generated {
                    label("Generation expression", input(Expression))
                } else {
                    hit(
                        row()
                            .mt(px(24.))
                            .gap(px(7.))
                            .when(!auto, |s| s.opacity(0.5))
                            .child(ui::checkbox(p, r.auto, !auto))
                            .child("Auto Increment"),
                        if auto { SchemaEdit(Auto) } else { Noop },
                        cx,
                    )
                }),
        )
    }
}

fn dropdown(text: &str, hint: &str, cmd: Cmd, p: Theme, cx: &Cx) -> Div {
    hit(
        row()
            .h_full()
            .flex_1()
            .min_w_0()
            .px(px(12.))
            .gap(px(5.))
            .child(
                gap()
                    .truncate()
                    .text_color(if text.is_empty() { p.dim } else { p.ink })
                    .child(if text.is_empty() { hint } else { text }.to_owned()),
            )
            .child(icon("chevron-down", 13., p.dim)),
        SchemaEdit(cmd),
        cx,
    )
}

impl Designer {
    fn object_cell(&self, i: usize, k: Prop, editable: bool, p: Theme, cx: &Cx) -> Div {
        let r = &self.rows[self.section][i];
        let text = value(r, k, cx);
        let ordered;
        let text = if k == Columns && matches!(r.order, IndexOrder::Mixed(_)) {
            ordered = text
                .split(',')
                .enumerate()
                .map(|(j, n)| {
                    format!(
                        "{} {}",
                        n.trim(),
                        if r.order.descending(j) { "↓" } else { "↑" }
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            &ordered
        } else {
            text
        };
        let plain = |text: &str| {
            row()
                .size_full()
                .px(px(14.))
                .text_color(p.dim)
                .child(div().truncate().child(text.to_owned()))
        };
        if k == Order && value(r, Method, cx) != "BTREE" {
            return plain("—");
        }
        if !editable || (k == Method && self.base.index_methods(self.section == UNIQUE).len() == 1)
        {
            return plain(text);
        }
        if matches!(k, Name | Condition | Body) {
            return row().size_full().px(px(12.)).child(r.fields[&k].clone());
        }
        if self.section == FK && matches!(k, Columns | RefColumns) {
            let count = value(r, Columns, cx).split(',').count();
            let mut pairs = col().size_full();
            let mut names = text.split(',').map(str::trim);
            for index in 0..count {
                let name = names.next().unwrap_or_default();
                let field = if k == RefColumns && value(r, References, cx).is_empty() {
                    gap().pl(px(12.)).text_color(p.dim).child("—")
                } else {
                    dropdown(name, "Choose column", PairMenu(i, index, k), p, cx)
                };
                let mut pair = row()
                    .flex_1()
                    .min_h_0()
                    .child(field.debug_selector(|| format!("pair-{i}-{k:?}-{index}")));
                if k == RefColumns {
                    let button = |symbol, remove: Option<usize>| {
                        ui::icon_btn(
                            p,
                            symbol,
                            if remove.is_some() {
                                "Remove column pair"
                            } else {
                                "Add column pair"
                            },
                            SchemaEdit(PairCount(i, remove)),
                            cx,
                        )
                        .id((symbol, index))
                        .px(px(4.))
                        .debug_selector(|| format!("pair-{i}-{index}-{symbol}"))
                    };
                    if count > 1 {
                        pair = pair.child(button("x", Some(index)));
                    }
                    if index + 1 == count {
                        pair = pair.child(button("plus", None));
                    }
                }
                pairs = pairs.child(pair);
            }
            return pairs;
        }
        let hint = if k == References {
            "Choose table"
        } else {
            "Choose columns"
        };
        dropdown(text, hint, Choose(i, k), p, cx)
    }
}
