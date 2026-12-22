use super::*;
use anyhow::{Context as _, Result, ensure};
use rusqlite::{Connection, params_from_iter, types::Value};

pub struct Draft {
    pub row: Option<usize>,
    pub active: usize,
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
    fn validate(
        &self,
        out: &Output,
        db: &Connection,
        cx: &App,
    ) -> std::result::Result<Vec<(usize, Value)>, (usize, String)> {
        let plan = out.editable.as_ref().unwrap();
        let mut changes = vec![];
        for (i, (cell, field)) in self.fields.iter().zip(&plan.fields).enumerate() {
            if !cell.writable || self.row.is_some() && !cell.dirty(cx) {
                continue;
            }
            let val = cell.value(cx);
            if self.row.is_none()
                && plan.customer.is_some()
                && val.is_none_or(|v| v.trim().is_empty())
            {
                if field.linked && field.name == "name" {
                    return Err((i, "Enter a customer name.".into()));
                }
                if !field.linked && field.name == "total_amount" {
                    return Err((i, "Enter an order amount.".into()));
                }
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
            let name = &out.cols[i].name;
            let Some(s) = val else {
                if !field.nullable {
                    return Err((i, format!("{name} is required.")));
                }
                changes.push((i, Value::Null));
                continue;
            };
            if (field.key || (field.linked && field.name == "name")) && s.trim().is_empty() {
                return Err((i, format!("{name} is required.")));
            }
            let ty = &out.cols[i].ty;
            let value = if ty.contains("INT") {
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
                if ty == "DATETIME"
                    && !db
                        .query_row("SELECT datetime(?1, '+0 seconds') IS ?1", [s], |r| {
                            r.get::<_, bool>(0)
                        })
                        .unwrap_or(false)
                {
                    return Err((
                        i,
                        format!(
                            "{name} must be a valid date and time in YYYY-MM-DD HH:mm:ss format."
                        ),
                    ));
                }
                Value::Text(s.to_owned())
            };
            changes.push((i, value));
        }
        Ok(changes)
    }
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
pub(super) fn check_row(db: &Connection, out: &Output, row: usize) -> Result<()> {
    let source = out.editable.as_ref().context("Read-only results")?;
    let current = db::execute(db, &out.source, out.page.clone(), Default::default())?;
    let now = current
        .editable
        .as_ref()
        .context("Table structure changed. Refresh the results.")?;
    ensure!(
        source.base == now.base
            && source.customer == now.customer
            && now.fields == source.fields
            && source.ids.get(row) == now.ids.get(row)
            && source.linked_ids.get(row) == now.linked_ids.get(row)
            && current.rows.get(row) == out.rows.get(row),
        "This row changed. Refresh the results before editing."
    );
    Ok(())
}
pub fn delete_sql(out: &Output, row: usize) -> Result<String> {
    let source = out.editable.as_ref().context("Read-only result")?;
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
            .chain(source.customer.as_ref().map(|t| (true, t)))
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
        let mut customer = None;
        for (i, value) in changes {
            let field = &source.fields[i];
            if field.linked {
                if field.name == "name"
                    && let Value::Text(name) = value
                {
                    customer = Some(name.trim().to_owned());
                }
            } else {
                names.push(ident(&field.name));
                args.push(value);
            }
        }
        if source.customer.is_some() {
            let name = customer
                .filter(|s| !s.is_empty())
                .context("Enter a customer name.")?;
            let mut stmt =
                tx.prepare("SELECT id FROM main.customers WHERE name = ? COLLATE NOCASE LIMIT 2")?;
            let ids = stmt
                .query_map([&name], |r| r.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            ensure!(
                ids.len() < 2,
                "Multiple customers have this name. Set customer_id in the orders table."
            );
            let key = if let Some(&id) = ids.first() {
                id
            } else {
                write(
                    &tx,
                    "INSERT INTO main.customers(name) VALUES (?);",
                    &[Value::Text(name)],
                    &mut log,
                )?;
                tx.last_insert_rowid()
            };
            names.push(ident("customer_id"));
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

impl Workspace {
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
        let now = self.session().and_then(|s| s.db.as_ref()).and_then(|db| {
            db.query_row("SELECT datetime('now','localtime')", [], |r| {
                r.get::<_, String>(0)
            })
            .ok()
        });
        let mut fields = vec![];
        for (i, f) in source.fields.iter().enumerate() {
            let initial = if let Some(r) = row {
                out.rows[r][i].as_ref().map(|raw| {
                    let visible = out.visible(r, i);
                    if visible != *raw && visible.parse::<f64>().ok() == raw.parse::<f64>().ok() {
                        visible
                    } else {
                        raw.clone()
                    }
                })
            } else if source.base.table == "orders" && !f.linked {
                match f.name.as_str() {
                    "status" => Some("pending".into()),
                    "created_at" => now.clone(),
                    _ => None,
                }
            } else {
                None
            };
            let writable = !t.hidden.contains(&i)
                && !(row.is_none() && f.linked && f.key)
                && !f.readonly
                && out.cols[i].ty != "BLOB";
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
                field.multiline = field.value.contains('\n');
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
    pub(super) fn cell_choices(&mut self, w: &Window) {
        let Some(edit) = self.edit.as_ref() else {
            return;
        };
        let source = self.tab().data.editable.as_ref().unwrap();
        let field = &source.fields[edit.active];
        let mut entries: Vec<_> = match field.name.as_str() {
            "status" => vec!["paid", "pending", "refunded", "cancelled"],
            "payment_method" => vec!["Credit Card", "PayPal", "Alipay", "WeChat Pay"],
            _ => vec![],
        }
        .into_iter()
        .map(|v| (v.to_owned(), CellValue(Some(v.to_owned()))))
        .collect();
        if field.linked
            && field.name == "name"
            && let Some(db) = self.session().and_then(|s| s.db.as_ref())
            && let Ok(mut stmt) =
                db.prepare("SELECT DISTINCT name FROM main.customers ORDER BY name LIMIT 1000")
            && let Ok(names) = stmt.query_map([], |r| r.get::<_, String>(0))
        {
            entries.extend(
                names
                    .flatten()
                    .map(|name| (name.clone(), CellValue(Some(name)))),
            );
        }
        self.popup(w, entries);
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
        let Some(mut edit) = self.edit.take() else {
            return true;
        };
        cx.notify();
        if !commit || edit.changes(cx) == 0 {
            self.focus.focus(w, cx);
            return true;
        }
        let t = &self.tabs[self.active];
        let result = (|| {
            let err = |s: &str| (edit.active, s.to_string());
            if !self.settings.profiles[t.target.profile].online {
                return Err(err("Connect first"));
            }
            let session = self
                .sessions
                .get_mut(&t.target)
                .ok_or_else(|| err("Connect first"))?;
            let db = session.db.as_mut().ok_or_else(|| err("Database busy"))?;
            let start = Instant::now();
            let changes = edit.validate(&t.data, db, cx)?;
            let (data, id, sql) =
                save(db, &t.data, edit.row, changes).map_err(|e| err(&e.to_string()))?;
            session.record_write(sql, start);
            Ok((data, id))
        })();
        match result {
            Err((index, message)) => {
                edit.error = Some(CellError {
                    column: index,
                    message,
                    value: edit.fields[index].value(cx).map(str::to_owned),
                });
                self.edit = Some(edit);
                self.focus_cell(index, w, cx);
                false
            }
            Ok((data, id)) => {
                let pos = data
                    .editable
                    .as_ref()
                    .and_then(|source| source.ids.iter().position(|k| *k == id));
                let target = self.tab().target.clone();
                self.invalidate(&target, Some(self.tab().id), cx);
                let tab = self.tab_mut();
                tab.log = true;
                tab.selected = pos.map(|r| (r, edit.active));
                tab.data = data;
                if let Some(r) = pos {
                    self.reveal_cell(r, edit.active);
                } else {
                    self.toast(
                        "Changes saved. This row is outside the current results.",
                        cx,
                    );
                }
                self.focus.focus(w, cx);
                true
            }
        }
    }
    // A click can target a different row just as the previous edit changes
    // the sort order. Resolve that click by the original database identity.
    pub(super) fn before_grid_action(
        &mut self,
        action: &mut Action,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        let Some(edit) = &self.edit else {
            return true;
        };
        let row = match *action {
            Submit | Cancel => {
                self.finish_edit(matches!(action, Submit), w, cx);
                return false;
            }
            CellValue(_) | CellChoices | Noop => return true,
            Inline(r, c) | PickCell(r, c) | Edit(Some(r), c) if edit.row == Some(r) => {
                if c != edit.active {
                    self.focus_cell(c, w, cx);
                }
                return false;
            }
            Inline(r, _) | PickCell(r, _) | Edit(Some(r), _) | Delete(r) => Some(r),
            _ => None,
        };
        let id = row.and_then(|r| self.tab().data.editable.as_ref()?.ids.get(r).copied());
        if !self.finish_edit(true, w, cx) {
            return false;
        }
        if let Some(id) = id {
            let Some(index) = self
                .tab()
                .data
                .editable
                .as_ref()
                .and_then(|s| s.ids.iter().position(|n| *n == id))
            else {
                return false;
            };
            match action {
                Inline(r, _) | PickCell(r, _) | Edit(Some(r), _) | Delete(r) => *r = index,
                _ => {}
            }
        }
        true
    }
}
