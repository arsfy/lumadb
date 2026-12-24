use super::*;
use anyhow::{Context as _, Result, ensure};
use rusqlite::{Connection, params_from_iter, types::Value};

pub struct Draft {
    pub row: Option<usize>,
    pub active: usize,
    pub month: Option<chrono::NaiveDate>,
    pub fields: Vec<Cell>,
    pub error: Option<CellError>,
}
pub struct CellError {
    pub column: usize,
    pub message: String,
    value: Option<String>,
}
pub struct Cell {
    pub input: Input,
    pub temporal: Option<temporal::Kind>,
    initial: Option<String>,
    null: bool,
    pub writable: bool,
}
impl Cell {
    pub fn value<'a>(&'a self, cx: &'a App) -> Option<&'a str> {
        let s = self.input.read(cx).value.as_str();
        if self.null && s.is_empty() {
            None
        } else {
            Some(s)
        }
    }
    pub fn dirty(&self, cx: &App) -> bool {
        self.initial.as_deref() != self.value(cx)
    }
}
impl Draft {
    pub fn changes(&self, cx: &App) -> usize {
        self.fields.iter().filter(|f| f.dirty(cx)).count()
    }
    pub fn move_focus(&self, reverse: bool) -> usize {
        let n = self.fields.len();
        (1..=n)
            .map(|step| (self.active + if reverse { n - step } else { step }) % n)
            .find(|&i| self.fields[i].writable)
            .unwrap_or(self.active)
    }
    fn reject(&mut self, column: usize, message: String, cx: &App) {
        self.error = Some(CellError {
            column,
            message,
            value: self.fields[column].value(cx).map(str::to_owned),
        });
        self.active = column;
    }
    fn validate(
        &self,
        out: &Output,
        db: &Database,
        cx: &App,
    ) -> std::result::Result<Vec<(usize, Value)>, (usize, String)> {
        let plan = out.editable.as_ref().unwrap();
        let mut changes = vec![];
        for (i, (cell, field)) in self.fields.iter().zip(&plan.fields).enumerate() {
            if !cell.writable || self.row.is_some() && !cell.dirty(cx) {
                continue;
            }
            let val = cell.value(cx);
            if self.row.is_none() && field.linked && val.is_none() {
                return Err((
                    i,
                    format!(
                        "{} is required to resolve the linked row.",
                        out.cols[i].name
                    ),
                ));
            }
            if self.row.is_none() && field.automatic && val.is_none_or(|v| v.trim().is_empty()) {
                continue;
            }
            if self.row.is_none()
                && val.is_none()
                && !cell.dirty(cx)
                && (field.nullable || field.has_default)
            {
                continue;
            }
            let value = parse_value(out, i, val, matches!(db, Database::Remote(_)))?;
            changes.push((i, value));
        }
        Ok(changes)
    }
}
pub(super) fn parse_value(
    out: &Output,
    i: usize,
    val: Option<&str>,
    remote: bool,
) -> std::result::Result<Value, (usize, String)> {
    let field = &out.editable.as_ref().unwrap().fields[i];
    let name = &out.cols[i].name;
    let Some(s) = val else {
        if !field.nullable {
            return Err((i, format!("{name} is required.")));
        }
        return Ok(Value::Null);
    };
    if field.key && s.trim().is_empty() {
        return Err((i, format!("{name} is required.")));
    }
    let ty = &out.cols[i].ty;
    let members = &out.cols[i].enum_values;
    let value = if !members.is_empty() {
        if !members.iter().any(|v| v == s) {
            return Err((i, format!("Choose a value from the {name} enum.")));
        }
        Value::Text(s.to_owned())
    } else if let Some(kind) = temporal::Kind::for_column(&out.cols[i]) {
        if !remote && !kind.valid(s) {
            return Err((i, format!("{name} must be a valid {} value.", kind.hint())));
        }
        Value::Text(s.into())
    } else if remote {
        Value::Text(s.into())
    } else if ty.contains("INT") {
        Value::Integer(
            s.trim()
                .parse()
                .map_err(|_| (i, format!("{name} must be an integer.")))?,
        )
    } else if ["REAL", "FLOAT", "DOUBLE", "DECIMAL", "NUMERIC"]
        .iter()
        .any(|v| ty.contains(v))
    {
        Value::Real(
            s.trim()
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .ok_or_else(|| (i, format!("{name} must be a valid number.")))?,
        )
    } else {
        Value::Text(s.to_owned())
    };

    Ok(value)
}

fn write(db: &Connection, sql: &str, values: &[Value], log: &mut Vec<String>) -> Result<()> {
    let mut stmt = db.prepare(sql)?;
    ensure!(
        stmt.execute(params_from_iter(values))? == 1,
        "The row changed. Refresh the results before editing."
    );
    log.push(stmt.expanded_sql().unwrap_or_else(|| sql.to_owned()));
    Ok(())
}
fn check_row(db: &Connection, out: &Output, row: usize) -> Result<()> {
    check_rows(db, out, [row])
}
fn check_rows(db: &Connection, out: &Output, rows: impl IntoIterator<Item = usize>) -> Result<()> {
    let source = out.editable.as_ref().context("Read-only results")?;
    let current = db::execute(db, &out.source, out.page.clone(), Default::default())?;
    let now = current
        .editable
        .as_ref()
        .context("Table structure changed. Refresh the results.")?;
    ensure!(
        source.base == now.base
            && source.join == now.join
            && now.fields == source.fields
            && rows
                .into_iter()
                .all(|row| source.ids.get(row) == now.ids.get(row)
                    && source.linked_ids.get(row) == now.linked_ids.get(row)
                    && current.rows.get(row) == out.rows.get(row)),
        "This row changed. Refresh the results before editing."
    );
    Ok(())
}
pub fn delete_sql(out: &Output, row: usize) -> Result<String> {
    let source = out.editable.as_ref().context("Read-only result")?;
    if source.base.rowid.is_empty() {
        return server::delete_sql(out, row);
    }
    let id = source.ids.get(row).context("Select a row")?;
    Ok(format!(
        "DELETE FROM main.{} WHERE {} = {id};",
        ident(&source.base.table),
        source.base.rowid
    ))
}

// Re-read the same projection within the savepoint so sorting, filters, and
// derived values reflect SQLite's actual write before restoring selection.
fn save(
    db: &mut Connection,
    out: &Output,
    row: Option<usize>,
    changes: Vec<(usize, Value)>,
) -> Result<(Output, i64, String)> {
    let source = out.editable.as_ref().context("Read-only results")?;
    let tx = db.savepoint()?;
    let mut log = vec![];
    let id = if let Some(r) = row {
        check_row(&tx, out, r)?;
        let mut id = source.ids[r];
        for (linked, table) in std::iter::once((false, &source.base))
            .chain(source.join.as_ref().map(|j| (true, &j.target)))
        {
            let mut assignments = vec![];
            let mut values = vec![];
            for (i, value) in &changes {
                let f = &source.fields[*i];
                if f.linked == linked {
                    assignments.push(format!("{} = ?", ident(&f.name)));
                    values.push(value.clone());
                }
            }
            if assignments.is_empty() {
                continue;
            }
            let original = if linked { source.linked_ids[r] } else { id };
            let target = ident(&table.table);
            // Use the complete original primary key when it is visible. Fetch
            // its SQLite types instead of reconstructing keys from display text.
            let keys = table.primary.iter().map(|k| ident(k)).collect::<Vec<_>>();
            let primary = if !keys.is_empty()
                && table.primary.iter().all(|key| {
                    source
                        .fields
                        .iter()
                        .any(|f| f.linked == linked && &f.name == key)
                }) {
                tx.query_row(
                    &format!(
                        "SELECT {} FROM main.{target} WHERE {}=?",
                        keys.join(", "),
                        table.rowid
                    ),
                    [original],
                    |row| {
                        (0..keys.len())
                            .map(|i| row.get::<_, Value>(i))
                            .collect::<rusqlite::Result<Vec<_>>>()
                    },
                )?
            } else {
                vec![]
            };
            let predicate = if primary.is_empty() || primary.contains(&Value::Null) {
                values.push(Value::Integer(original));
                format!("{} = ?", table.rowid)
            } else {
                values.extend(primary);
                keys.iter()
                    .map(|k| format!("{k} = ?"))
                    .collect::<Vec<_>>()
                    .join(" AND ")
            };
            let sql = format!(
                "UPDATE main.{target} SET {} WHERE {predicate} RETURNING {};",
                assignments.join(", "),
                table.rowid
            );
            let mut stmt = tx.prepare(&sql)?;
            let updated = stmt.query_row(params_from_iter(&values), |row| row.get::<_, i64>(0))?;
            ensure!(
                tx.changes() == 1,
                "The row changed. Refresh the results before editing."
            );
            log.push(
                stmt.expanded_sql()
                    .context("Could not record the updated values")?,
            );
            if !linked {
                id = updated;
            }
        }
        id
    } else {
        let mut names = vec![];
        let mut args = vec![];
        let mut related = None;
        for (i, value) in changes {
            let field = &source.fields[i];
            if field.linked {
                related = Some((ident(&field.name), value));
            } else {
                names.push(ident(&field.name));
                args.push(value);
            }
        }
        if let Some(join) = &source.join {
            let (column, value) = related.context("Enter the linked value.")?;
            let table = ident(&join.target.table);
            let sql = format!(
                "SELECT {} FROM main.{table} WHERE {column} = ? LIMIT 2",
                join.target.rowid
            );
            let mut stmt = tx.prepare(&sql)?;
            let ids = stmt
                .query_map([&value], |r| r.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            ensure!(
                ids.len() < 2,
                "Multiple rows in {table} match {column}. Set {} in {} directly.",
                ident(&join.foreign_key),
                ident(&source.base.table)
            );
            let key = if let Some(&id) = ids.first() {
                id
            } else {
                write(
                    &tx,
                    &format!("INSERT INTO main.{table} ({column}) VALUES (?);"),
                    &[value],
                    &mut log,
                )?;
                tx.last_insert_rowid()
            };
            names.push(ident(&join.foreign_key));
            args.push(Value::Integer(key));
        }
        ensure!(!names.is_empty(), "Enter a value before adding a row.");
        let marks = vec!["?"; names.len()].join(", ");
        write(
            &tx,
            &format!(
                "INSERT INTO main.{} ({}) VALUES ({marks});",
                ident(&source.base.table),
                names.join(", ")
            ),
            &args,
            &mut log,
        )?;
        tx.last_insert_rowid()
    };
    let refreshed = db::execute(&tx, &out.source, out.page.clone(), Default::default())?;
    tx.commit()?;
    Ok((refreshed, id, log.join("\n")))
}

enum AfterSave {
    Action(Action, Option<i64>),
    Dropdown(Action, Bounds<Pixels>),
}

struct WriteResult {
    sql: String,
    refreshed: Option<(Output, i64)>,
}

pub(super) fn batch_write(
    db: &mut Database,
    out: &Output,
    changes: batch::Changes,
) -> Result<String> {
    use batch::Change;
    let source = out.editable.as_ref().context("Read-only results")?;
    ensure!(
        source.join.is_none() && !changes.is_empty(),
        "Select changes in a single table"
    );
    if let Database::Remote(c) = db {
        return c.batch_rows(out, changes);
    }
    let Database::Local(c) = db else {
        unreachable!()
    };
    let tx = c.savepoint()?;
    check_rows(&tx, out, changes.keys().copied())?;
    let mut log = vec![];
    for (r, change) in changes {
        match change {
            Change::Delete => write(&tx, &delete_sql(out, r)?, &[], &mut log)?,
            Change::Update(fields) => {
                let mut names = vec![];
                let mut values = vec![];
                for (i, val) in fields {
                    names.push(format!("{} = ?", ident(&source.fields[i].name)));
                    values.push(
                        parse_value(out, i, val.as_deref(), false)
                            .map_err(|(_, e)| anyhow::anyhow!(e))?,
                    );
                }
                values.push(Value::Integer(source.ids[r]));
                let sql = format!(
                    "UPDATE main.{} SET {} WHERE {} = ?;",
                    ident(&source.base.table),
                    names.join(", "),
                    source.base.rowid
                );
                write(&tx, &sql, &values, &mut log)?;
            }
        }
    }
    tx.commit()?;
    Ok(log.join("\n"))
}

enum RowWrite {
    Batch(batch::Changes),
    Save(Option<usize>, Vec<(usize, Value)>),
    Delete(usize, String),
}

impl RowWrite {
    fn label(&self) -> &'static str {
        match self {
            Self::Save(Some(_), _) => "Saving changes…",
            Self::Save(None, _) => "Adding row…",
            Self::Delete(..) => "Deleting row…",
            Self::Batch(_) => "Applying changes…",
        }
    }

    fn execute(self, db: &mut Database, out: &Output) -> Result<WriteResult> {
        match self {
            Self::Save(row, changes) => {
                let (data, id, sql) = match db {
                    Database::Local(c) => save(c, out, row, changes),
                    Database::Remote(c) => c.save(out, row, changes),
                }?;
                Ok(WriteResult {
                    sql,
                    refreshed: Some((data, id)),
                })
            }
            Self::Batch(changes) => Ok(WriteResult {
                sql: batch_write(db, out, changes)?,
                refreshed: None,
            }),
            Self::Delete(row, sql) => {
                match db {
                    Database::Local(c) => {
                        let tx = c.savepoint()?;
                        check_row(&tx, out, row)?;
                        ensure!(tx.execute(&sql, [])? == 1, "The row could not be deleted");
                        tx.commit()?;
                    }
                    Database::Remote(c) => c.remove(out, row)?,
                }
                Ok(WriteResult {
                    sql,
                    refreshed: None,
                })
            }
        }
    }
}

impl Workspace {
    pub(super) fn row_write(&self) -> Option<(usize, &'static str)> {
        match self.busy.as_ref()?.operation {
            Operation::Write { tab_id, label } => Some((tab_id, label)),
            _ => None,
        }
    }

    pub(super) fn begin_edit(
        &mut self,
        row: Option<usize>,
        column: usize,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let t = self.tab();
        let out = &t.data;
        let Some(source) = &out.editable else {
            self.toast("Read-only results. Edit the source table instead.", cx);
            return;
        };
        if row.is_none() && !source.insert {
            self.toast("Add a row in the source table.", cx);
            return;
        }
        let mut fields = vec![];
        for (i, f) in source.fields.iter().enumerate() {
            let initial = row.and_then(|r| out.rows[r][i].clone());
            let writable = !t.hidden.contains(&i)
                && !(row.is_none() && f.linked && f.key)
                && !f.readonly
                && out.cols[i].ty != "BLOB";
            let temporal = temporal::Kind::for_column(&out.cols[i]);
            let hint = if row.is_some() {
                "NULL"
            } else if f.automatic {
                "Auto"
            } else if f.has_default {
                "Default"
            } else {
                &out.cols[i].name
            };
            let input = Field::new(cx, initial.as_deref().unwrap_or_default(), hint, false);
            input.update(cx, |field, _| {
                field.multiline = temporal.is_none() && out.cols[i].enum_values.is_empty();
                field.grid_cell = true;
            });
            cx.observe(&input, move |s, input, cx| {
                // Refocusing the invalid field also notifies us. Keep the error
                // visible until the user actually changes the rejected value.
                if let Some(edit) = &mut s.edit
                    && let Some(error) = &edit.error
                    && error.column == i
                    && edit.fields[i].input == input
                    && edit.fields[i].value(cx) != error.value.as_deref()
                {
                    edit.error = None;
                }
                cx.notify();
            })
            .detach();
            fields.push(Cell {
                temporal,
                null: initial.is_none(),
                input,
                initial,
                writable,
            });
        }
        let Some(first) = fields.iter().position(|f| f.writable) else {
            self.toast("No editable columns are visible.", cx);
            return;
        };
        let active = if row.is_none() {
            fields
                .iter()
                .enumerate()
                .position(|(i, f)| f.writable && !source.fields[i].automatic)
                .unwrap_or(first)
        } else if fields.get(column).is_some_and(|f| f.writable) {
            column
        } else {
            first
        };
        self.edit = Some(Draft {
            month: None,
            row,
            active,
            fields,
            error: None,
        });
        self.focus_cell(active, w, cx);
    }
    pub(super) fn focus_cell(&mut self, column: usize, w: &mut Window, cx: &mut Cx) {
        let Some(d) = &mut self.edit else { return };
        if !d.fields[column].writable {
            return;
        }
        d.active = column;
        d.month = None;
        let row = d.row;
        d.fields[column].input.update(cx, |f, cx| {
            f.select_all();
            f.focus.focus(w, cx);
            cx.notify();
        });
        self.tab_mut().selected = row.map(|r| (r, column));
        self.reveal_cell(row.unwrap_or(0), column);
        cx.notify();
    }
    pub(super) fn cell_choices(&mut self) {
        let Some(edit) = self.edit.as_ref() else {
            return;
        };
        let values = &self.tab().data.cols[edit.active].enum_values;
        if values.is_empty() {
            return;
        }
        let entries = values
            .iter()
            .map(|v| (v.clone(), CellValue(Some(v.clone()))))
            .collect();
        self.popup(entries);
    }
    pub(super) fn set_cell(&mut self, val: Option<String>, w: &mut Window, cx: &mut Cx) {
        let Some(edit) = self.edit.as_mut() else {
            return;
        };
        let i = edit.active;
        let cell = &mut edit.fields[i];
        let val = if val.is_none() && cell.value(cx).is_none() {
            Some(cell.initial.clone().unwrap_or_default())
        } else {
            val
        };
        cell.null = val.is_none();
        cell.input
            .update(cx, |f, cx| f.set(val.unwrap_or_default(), cx));
        self.focus_cell(i, w, cx)
    }
    pub(super) fn finish_edit(&mut self, commit: bool, w: &mut Window, cx: &mut Cx) -> bool {
        self.commit_before(commit, None, w, cx)
    }

    fn commit_before(
        &mut self,
        commit: bool,
        after: Option<AfterSave>,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        let Some(mut edit) = self.edit.take() else {
            return true;
        };
        cx.notify();
        if !commit || edit.changes(cx) == 0 {
            self.focus.focus(w, cx);
            return true;
        }
        let changes = match self
            .tab()
            .private_db
            .as_ref()
            .or_else(|| self.session().and_then(|s| s.db.as_ref()))
        {
            Some(db) => edit.validate(&self.tab().data, db, cx),
            None => Err((edit.active, "Database unavailable".to_owned())),
        };
        let result = changes.and_then(|changes| {
            self.write_row(RowWrite::Save(edit.row, changes), after, w, cx)
                .map_err(|e| (edit.active, e.to_string()))
        });
        match result {
            Err((index, message)) => {
                edit.reject(index, message, cx);
                self.edit = Some(edit);
                self.focus_cell(index, w, cx);
            }
            Ok(()) => {
                if edit.fields[edit.active].input.read(cx).focus.is_focused(w) {
                    self.focus.focus(w, cx);
                }
                edit.error = None;
                self.tab_mut().row_draft = Some(edit);
            }
        }
        // The navigation that triggered a save must wait for the refreshed rows.
        false
    }

    // Keep rejected input with its original results until the user returns.
    pub(super) fn restore_row_draft(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.dialog.is_none()
            && let Some(draft) = &self.tab().row_draft
            && draft.error.is_some()
        {
            let column = draft.active;
            self.edit = self.tab_mut().row_draft.take();
            self.tab_mut().structure = false;
            self.focus_cell(column, w, cx);
        }
    }

    pub(super) fn delete_row(
        &mut self,
        row: usize,
        sql: String,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Result<()> {
        self.write_row(RowWrite::Delete(row, sql), None, w, cx)
    }

    pub(super) fn apply_batch(&mut self, w: &mut Window, cx: &mut Cx) -> Result<()> {
        let changes = self
            .tab()
            .batch
            .as_ref()
            .context("No pending batch")?
            .pending
            .clone();
        self.write_row(RowWrite::Batch(changes), None, w, cx)
    }

    fn write_row(
        &mut self,
        write: RowWrite,
        after: Option<AfterSave>,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Result<()> {
        ensure!(
            self.active_busy().is_none(),
            "Wait for the current operation"
        );
        ensure!(self.profile().online, "Connect first");
        ensure!(
            self.tab().private_db.is_some()
                || !self
                    .session()
                    .is_some_and(|s| s.transaction && !self.tab_in_transaction(self.tab())),
            "Finish the other tab's transaction first"
        );
        let tab = self.tab();
        let tab_id = tab.id;
        let target = tab.target.clone();
        let data = tab.data.clone();
        let batch = matches!(write, RowWrite::Batch(_));
        let deleted_row = match write {
            RowWrite::Delete(row, _) => Some(row),
            _ => None,
        };
        // A write must use the existing connection, including its open transaction.
        let private = self.tab().private_db.is_some();
        let mut db = self
            .tab_mut()
            .private_db
            .take()
            .or_else(|| self.sessions.get_mut(&target).and_then(|s| s.db.take()))
            .context("Database unavailable")?;
        self.start_operation(Operation::Write {
            tab_id,
            label: write.label(),
        });
        let task = cx.background_executor().spawn(async move {
            let start = Instant::now();
            let result = write.execute(&mut db, &data);
            (db, result, start)
        });
        cx.spawn_in(w, async move |view, cx| {
            let (db, result, start) = task.await;
            let _ = view.update_in(cx, |s, w, cx| {
                s.busy = None;
                cx.notify();
                let active = s.tab().id == tab_id;
                let Some(session) = s.sessions.get_mut(&target) else {
                    return;
                };
                if private {
                    if let Some(t) = s.tabs.iter_mut().find(|t| t.id == tab_id) {
                        t.private_db = Some(db)
                    }
                } else {
                    session.db = Some(db);
                }
                let result = match result {
                    Ok(done) => done,
                    Err(e) => {
                        s.check_connections(Some(&target), cx);
                        s.row_write_failed(tab_id, deleted_row, e.to_string(), w, cx);
                        return;
                    }
                };
                session.record_write(result.sql, start);
                s.sync_history(&target, cx);
                s.invalidate(&target, Some(tab_id), cx);
                let Some(tab) = s
                    .tabs
                    .iter_mut()
                    .find(|t| t.id == tab_id && t.target == target)
                else {
                    s.load_active(cx);
                    return;
                };
                tab.log = true;
                if batch {
                    tab.batch = None;
                    tab.selected = None;
                }
                if let Some((data, id)) = result.refreshed {
                    let column = tab.row_draft.take().expect("pending save draft").active;
                    let pos = data
                        .editable
                        .as_ref()
                        .and_then(|src| src.ids.iter().position(|k| *k == id));
                    tab.selected = pos.map(|row| (row, column));
                    tab.data = Arc::new(data);
                    if active {
                        if let Some(row) = pos {
                            s.reveal_cell(row, column);
                        } else {
                            s.toast(
                                "Changes saved. This row is outside the current results.",
                                cx,
                            );
                        }
                    }
                } else {
                    tab.stale = true;
                }
                if !active || s.tab().stale || s.tab().structure {
                    s.load_active(cx);
                } else if let Some(action) = after
                    && s.dialog.is_none()
                {
                    s.resume_after_save(action, w, cx);
                }
            });
        })
        .detach();
        cx.notify();
        Ok(())
    }

    fn row_write_failed(
        &mut self,
        tab_id: usize,
        deleted_row: Option<usize>,
        message: String,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let active = self.tab().id == tab_id;
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id)
            && let Some(edit) = &mut tab.row_draft
        {
            edit.reject(edit.active, message.clone(), cx);
            if active && self.dialog.is_none() {
                self.restore_row_draft(w, cx);
                return;
            }
        } else if active
            && self.dialog.is_none()
            && let Some(row) = deleted_row
        {
            self.panel_action(Delete(row), w, cx);
            if let Some(d) = &mut self.dialog {
                d.error = message;
                return;
            }
        }
        self.toast(message, cx);
        if !active {
            self.load_active(cx);
        }
    }

    pub(super) fn open_dropdown(
        &mut self,
        action: Action,
        bounds: Bounds<Pixels>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.edit.is_some()
            && !matches!(action, CellChoices)
            && !self.commit_before(
                true,
                Some(AfterSave::Dropdown(action.clone(), bounds)),
                w,
                cx,
            )
        {
            return;
        }
        self.action(action, w, cx);
        if let Some(menu) = &mut self.menu {
            menu.anchor = menu::MenuAnchor::Control(bounds);
        }
    }

    fn resume_after_save(&mut self, after: AfterSave, w: &mut Window, cx: &mut Cx) {
        let (mut action, clicked) = match after {
            AfterSave::Dropdown(action, bounds) => {
                return self.open_dropdown(action, bounds, w, cx);
            }
            AfterSave::Action(action, clicked) => (action, clicked),
        };
        if let Some(id) = clicked {
            let Some(index) = self
                .tab()
                .data
                .editable
                .as_ref()
                .and_then(|src| src.ids.iter().position(|n| *n == id))
            else {
                return;
            };
            match &mut action {
                Inline(r, _) | PickCell(r, _) | Edit(Some(r), _) | Delete(r) => *r = index,
                _ => {}
            }
        }
        self.action(action, w, cx);
    }

    pub(super) fn before_grid_action(
        &mut self,
        action: &Action,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        let Some(edit) = &self.edit else {
            return true;
        };
        match *action {
            Submit | Cancel => {
                self.finish_edit(matches!(action, Submit), w, cx);
                false
            }
            CellValue(_) | CellChoices | Noop => true,
            // Switching tabs does not depend on the refreshed page.
            Switch(_) => self.finish_edit(true, w, cx) || self.row_write().is_some(),
            Inline(r, c) | PickCell(r, c) | Edit(Some(r), c) if edit.row == Some(r) => {
                if c != edit.active {
                    self.focus_cell(c, w, cx);
                }
                false
            }
            _ => {
                // Sorting can move the clicked row while its predecessor is saved.
                let clicked = match *action {
                    Inline(r, _) | PickCell(r, _) | Edit(Some(r), _) | Delete(r) => self
                        .tab()
                        .data
                        .editable
                        .as_ref()
                        .and_then(|src| src.ids.get(r))
                        .copied(),
                    _ => None,
                };
                self.commit_before(
                    true,
                    Some(AfterSave::Action(action.clone(), clicked)),
                    w,
                    cx,
                )
            }
        }
    }
}
