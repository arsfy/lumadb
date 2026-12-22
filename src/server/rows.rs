use super::*;
use crate::db::{FieldInfo, RowSource, WriteTarget};
use regex::Regex;
use sea_orm::{
    DbBackend, Statement,
    sea_query::{Alias, Condition, Expr, Query, SimpleExpr},
};
use sea_query_binder::SqlxValues;
use std::hash::{DefaultHasher, Hash, Hasher};

fn row_id(row: &Row, fields: &[FieldInfo]) -> i64 {
    let mut hasher = DefaultHasher::new();
    for (value, f) in row.iter().zip(fields) {
        if f.key {
            value.hash(&mut hasher);
        }
    }
    hasher.finish() as i64
}
fn unquote(s: &str) -> String {
    if s.starts_with('"') {
        s[1..s.len() - 1].replace("\"\"", "\"")
    } else if s.starts_with('`') {
        s[1..s.len() - 1].replace("``", "`")
    } else {
        s.to_owned()
    }
}
// Only write direct, unambiguous single-table projections with all primary keys.
fn projection(sql: &str) -> Option<(String, Vec<String>)> {
    const ID: &str = r#"(?:"(?:[^"]|"")+"|`(?:[^`]|``)+`|[\p{L}_][\p{L}\d_$]*)"#;
    static QUERY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(r"(?is)^select\s+(.+?)\s+from\s+({ID})(?:\s+(?:as\s+)?{ID})?(?:\s+(?:where|order\s+by|limit|offset)\s+.+)?$")).unwrap()
    });
    static FIELD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(r"(?i)^(?:{ID}\.)?({ID}|\*)(?:\s+as\s+{ID})?$")).unwrap()
    });
    static COMPLEX: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i);|--|/\*|\b(union|intersect|except|join|distinct|group|having|window|returning|select|into|for)\b|[\p{L}_][\p{L}\d_$]*\s*\(|:=").unwrap()
    });
    let c = QUERY.captures(sql)?;
    if COMPLEX.is_match(&sql[6..]) {
        return None;
    }
    let fields = c[1]
        .split(',')
        .map(|v| Some(unquote(&FIELD.captures(v.trim())?[1])))
        .collect::<Option<Vec<_>>>()?;
    Some((unquote(&c[2]), fields))
}
impl Server {
    pub fn execute(&self, sql: &str, mut page: Page, cancel: Arc<AtomicBool>) -> Result<Output> {
        let start = Instant::now();
        let base = db::statement_start(sql).trim_end_matches(';').trim_end();
        ensure!(!base.is_empty(), "Enter SQL to run");
        let head = base.split_whitespace().next().unwrap().to_ascii_uppercase();
        let direct = projection(base);
        let mut executed = sql.to_string();
        let mut total = None;
        page.size = page.size.max(1);
        // Page simple reads on the server. Do not replay a batch or a writable CTE.
        if direct.is_some() {
            self.verify_context()?;
            let mut outer = format!("FROM ({base}\n) AS luma_result");
            if !page.filter.is_empty() {
                let cols = self.describe(base)?;
                let mut conditions = vec![];
                for (i, col) in cols.iter().enumerate() {
                    if page.field.is_some_and(|f| f != i) {
                        continue;
                    }
                    let cast = if self.dialect == MySql {
                        "CHAR"
                    } else {
                        "TEXT"
                    };
                    let val = format!(
                        "lower(coalesce(cast({} as {cast}),'NULL'))",
                        ident(&col.name)
                    );
                    let needle = literal(&page.filter);
                    conditions.push(if self.dialect == MySql {
                        format!("LOCATE(lower({needle}),{val})>0")
                    } else {
                        format!("strpos({val},lower({needle}))>0")
                    });
                }
                ensure!(!conditions.is_empty(), "No matching columns");
                outer.push_str(&format!(" WHERE {}", conditions.join(" OR ")));
            }
            let n: usize = self
                .run(&format!("SELECT count(*) {outer}"), &cancel)?
                .first()?
                .parse()?;
            total = Some(n);
            page.index = page.index.min(n.saturating_sub(1) / page.size);
            if let Some((i, desc)) = page.sort {
                outer.push_str(&format!(
                    " ORDER BY {} {}",
                    i + 1,
                    if desc { "DESC" } else { "ASC" }
                ));
            }
            static LIMITED: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r"(?i)\b(limit|offset|fetch)\b").unwrap());
            let plain = page.filter.is_empty() && page.sort.is_none() && !LIMITED.is_match(base);
            let query = if plain {
                base.into()
            } else {
                format!("SELECT * {outer}")
            };
            executed = format!(
                "{query}\nLIMIT {} OFFSET {};",
                page.size,
                page.index * page.size
            );
        }
        let result = self.run(&executed, &cancel);
        self.track_transaction(base, result.is_ok());
        let mut data = result?;
        if data.cols.is_empty() && matches!(head.as_str(), "SELECT" | "WITH") && !base.contains(';')
        {
            data.cols = self.describe(base).unwrap_or_default();
        }
        if self.dialect == Postgres {
            for (i, oid) in data
                .pg_types
                .iter()
                .enumerate()
                .filter(|(_, oid)| **oid >= 16384)
            {
                let labels = self
                    .raw(&format!(
                        "SELECT enumlabel FROM pg_enum WHERE enumtypid={oid} ORDER BY enumsortorder"
                    ))?
                    .names();
                if !labels.is_empty() {
                    data.cols[i].enum_values = labels;
                }
            }
        }
        let mut out = Output {
            cols: data.cols,
            rows: data.rows,
            executed,
            explain: head == "EXPLAIN",
            ..Default::default()
        };
        if let Some((table, fields)) = direct {
            out.source = sql.to_string();
            out.page = page;
            out.total = total.unwrap_or(out.rows.len());
            if let Ok(model) = self.model(&table) {
                self.attach_fields(&mut out, &model, fields);
            }
        } else {
            out.total = out.rows.len();
            if !out.cols.is_empty() {
                out.refine(page);
            }
        }
        out.info = if out.cols.is_empty() {
            format!("{} rows affected", data.affected)
        } else {
            format!("{} rows returned", out.rows.len())
        };
        out.elapsed = start.elapsed().as_secs_f64() * 1000.;
        Ok(out)
    }
    fn attach_fields(&self, out: &mut Output, model: &Model, mut names: Vec<String>) {
        if names == ["*"] {
            names = model.rows[COL].iter().map(|r| r.val(Name).into()).collect();
        }
        if names.len() != out.cols.len() {
            return;
        }
        let mut fields = Vec::new();
        for (col, name) in out.cols.iter_mut().zip(&names) {
            let Some(f) = model.rows[COL].iter().find(|f| f.val(Name) == name) else {
                return;
            };
            col.key = f.key > 0;
            col.ty = design::type_sql(f);
            col.enum_values = f.members.clone();
            fields.push(FieldInfo {
                name: name.clone(),
                key: col.key,
                automatic: f.auto,
                nullable: !f.required && !col.key,
                has_default: f.val(Mode) != "None",
                readonly: f.val(Generated) != "None"
                    || (self.dialect == Postgres && f.raw == "a")
                    || matches!(
                        f.val(Type),
                        "BIT"
                            | "BLOB"
                            | "BYTEA"
                            | "BINARY"
                            | "VARBINARY"
                            | "LONGBLOB"
                            | "MEDIUMBLOB"
                            | "TINYBLOB"
                    ),
                declared_type: col.ty.clone(),
                linked: false,
            });
        }
        let keys = model.keys();
        if keys.is_empty()
            || fields
                .iter()
                .any(|f| f.key && (mysql_binary(&f.declared_type) || f.declared_type == "BYTEA"))
            || keys.iter().any(|k| !names.iter().any(|n| n == k))
            || names.iter().collect::<HashSet<_>>().len() != fields.len()
        {
            return;
        }
        let insert = model.rows[COL].iter().all(|f| {
            !f.required
                || f.auto
                || f.val(Mode) != "None"
                || f.val(Generated) != "None"
                || fields.iter().any(|c| c.name == f.val(Name) && !c.readonly)
        });
        let ids = out.rows.iter().map(|r| row_id(r, &fields)).collect();
        out.editable = Some(RowSource {
            dialect: Some(self.dialect),
            base: WriteTarget {
                table: model.name.clone(),
                primary: keys.into_iter().map(String::from).collect(),
                ..Default::default()
            },
            fields,
            ids,
            insert,
            ..Default::default()
        });
    }
    // Keep the editor's transaction, row locks and SQL editor on the same
    // physical connection. SeaORM builds the dialect-specific prepared SQL.
    fn bound(&self, stmt: &Statement, returning: bool) -> Result<Data> {
        let mut c = self
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("Connection lost"))?;
        let args = SqlxValues(stmt.values.clone().context("Expected bound parameters")?);
        IO.block_on(async {
            macro_rules! execute {
                ($wire:expr,$bytes:ident) => {{
                    let q = sqlx::query_with(&stmt.sql, args);
                    if returning {
                        let records = q.fetch_all($wire).await?;
                        let rows = records
                            .iter()
                            .map(|row| {
                                (0..row.len())
                                    .map(|i| {
                                        if row.try_get_raw(i)?.is_null() {
                                            Ok(None)
                                        } else {
                                            Ok(Some(display_bytes($bytes(row, i)?)))
                                        }
                                    })
                                    .collect::<Result<Row>>()
                            })
                            .collect::<Result<Vec<_>>>()?;
                        Ok(Data {
                            affected: rows.len() as u64,
                            rows,
                            ..Default::default()
                        })
                    } else {
                        let result = q.execute($wire).await?;
                        Ok(Data {
                            affected: result.rows_affected(),
                            ..Default::default()
                        })
                    }
                }};
            }
            match &mut *c {
                Wire::My(c) => execute!(c, mysql_bytes),
                Wire::Pg(c) => execute!(c, pg_bytes),
            }
        })
    }
    fn lock_row(&self, out: &Output, r: usize) -> Result<Condition> {
        let src = out.editable.as_ref().context("Read-only result")?;
        let predicate = predicate(out, r)?;
        let mut query = Query::select();
        query
            .from(Alias::new(&src.base.table))
            .cond_where(predicate.clone())
            .lock_exclusive();
        for f in &src.fields {
            if self.dialect == MySql && mysql_binary(&f.declared_type) {
                query.expr(Expr::col(Alias::new(&f.name)));
                continue;
            }
            if self.dialect == Postgres && f.declared_type == "BOOLEAN" {
                // Match the text protocol's t/f representation, including NULL.
                query.expr(Expr::cust_with_expr(
                    "left(CAST($1 AS text), 1)",
                    Expr::col(Alias::new(&f.name)),
                ));
                continue;
            }
            query.expr(Expr::col(Alias::new(&f.name)).cast_as(Alias::new(
                if self.dialect == Postgres {
                    "text"
                } else {
                    "CHAR"
                },
            )));
        }
        let current = self.bound(&self.dialect.backend().build(&query), true)?;
        ensure!(
            current.rows.len() == 1 && current.rows.first() == out.rows.get(r),
            "Row changed. Refresh before editing."
        );
        Ok(predicate)
    }
    pub fn remove(&self, out: &Output, r: usize) -> Result<()> {
        self.verify_context()?;
        self.atomic(|| {
            self.lock_row(out, r)?;
            let deleted = self.bound(&delete_statement(out, r)?, false)?;
            ensure!(deleted.affected == 1, "The row could not be deleted");
            Ok(())
        })
    }
    pub fn save(
        &self,
        out: &Output,
        row: Option<usize>,
        changes: Vec<(usize, rusqlite::types::Value)>,
    ) -> Result<(Output, i64, String)> {
        use rusqlite::types::Value;
        let src = out.editable.as_ref().context("Read-only result")?;
        self.verify_context()?;
        self.atomic(|| {
            let table = Alias::new(&src.base.table);
            let mut next = row.map_or_else(|| vec![None; out.cols.len()], |i| out.rows[i].clone());
            let mut columns = vec![];
            let mut values = vec![];
            for (i, v) in changes {
                columns.push(Alias::new(&src.fields[i].name));
                next[i] = match v {
                    Value::Null => None,
                    Value::Integer(n) => Some(n.to_string()),
                    Value::Real(n) => Some(n.to_string()),
                    Value::Text(s) => Some(s),
                    _ => bail!("Binary editing is unsupported"),
                };
                values.push(self.dialect.param(&src.fields[i], next[i].clone()));
            }
            ensure!(!values.is_empty(), "Enter a value first");
            let backend = self.dialect.backend();
            let returning = self.dialect == Postgres && row.is_none();
            let stmt =
                if let Some(r) = row {
                    let condition = self.lock_row(out, r)?;
                    backend.build(
                        Query::update()
                            .table(table)
                            .values(columns.into_iter().zip(values))
                            .cond_where(condition),
                    )
                } else {
                    let mut insert = Query::insert();
                    insert.into_table(table).columns(columns).values(values)?;
                    if returning {
                        insert.returning(Query::returning().exprs(
                            src.fields.iter().map(|f| {
                                Expr::col(Alias::new(&f.name)).cast_as(Alias::new("text"))
                            }),
                        ));
                    }
                    backend.build(&insert)
                };
            let result = self.bound(&stmt, returning)?;
            ensure!(result.affected == 1, "Expected to change exactly one row.");
            if let Some(r) = result.rows.into_iter().next() {
                next = r
            } else if row.is_none()
                && let Some(i) = src.fields.iter().position(|f| f.automatic && f.key)
                && next[i].is_none()
            {
                next[i] = Some(self.raw("SELECT LAST_INSERT_ID()")?.first()?.into());
            }
            let refreshed = self.execute(&out.source, out.page.clone(), Default::default())?;
            Ok((refreshed, row_id(&next, &src.fields), format!("{stmt};")))
        })
    }
}
impl Dialect {
    fn backend(self) -> DbBackend {
        match self {
            MySql => DbBackend::MySql,
            Postgres => DbBackend::Postgres,
        }
    }
    fn param(self, f: &FieldInfo, v: Option<String>) -> SimpleExpr {
        let value = Expr::val(v);
        if self == Postgres {
            // Type names come from pg_catalog.format_type; values stay bound as text.
            value.cast_as(Alias::new(&f.declared_type))
        } else {
            value.into()
        }
    }
}
fn predicate(out: &Output, r: usize) -> Result<Condition> {
    let src = out.editable.as_ref().context("Read-only result")?;
    let row = out.rows.get(r).context("Select a row")?;
    let dialect = src.dialect.context("Missing backend")?;
    let mut keys = Condition::all();
    let mut count = 0;
    for (f, v) in src.fields.iter().zip(row).filter(|(f, _)| f.key) {
        ensure!(v.is_some(), "Missing key");
        keys = keys.add(Expr::col(Alias::new(&f.name)).eq(dialect.param(f, v.clone())));
        count += 1;
    }
    ensure!(
        count == src.base.primary.len() && count > 0,
        "Incomplete primary key"
    );
    Ok(keys)
}
fn delete_statement(out: &Output, r: usize) -> Result<Statement> {
    let src = out.editable.as_ref().context("Read-only result")?;
    Ok(src.dialect.context("Missing backend")?.backend().build(
        Query::delete()
            .from_table(Alias::new(&src.base.table))
            .cond_where(predicate(out, r)?),
    ))
}
pub fn delete_sql(out: &Output, r: usize) -> Result<String> {
    Ok(format!("{};", delete_statement(out, r)?))
}
