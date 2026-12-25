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
// A result can outlive its designer (or never have one). Only retain the
// column attributes used to render, order and edit rows, and their links.
pub(crate) struct GridMetadata {
    table: String,
    dialect: Dialect,
    columns: Vec<GridColumn>,
    primary: Vec<String>,
    pub references: Vec<db::Reference>,
}

struct GridColumn {
    info: FieldInfo,
    generated: bool,
    members: Vec<String>,
}

impl GridMetadata {
    fn read(table: &str, dialect: Dialect, fields: Data, links: Option<Data>) -> Result<Self> {
        let pg = dialect == Postgres;
        let mut primary = Vec::new();
        let mut columns = Vec::new();
        for row in fields.rows {
            let v = |i| field(&row, i);
            let name = v(0);
            let key = v(2).parse::<usize>()?;
            if key > 0 {
                primary.push((key, name.to_owned()));
            }
            let mut ty = Record::default();
            ty.put(Type, v(1));
            let members = match (dialect, v(7)) {
                (Postgres, "e") => serde_json::from_str(v(8))?,
                (MySql, "enum") => design::enum_members(v(1)),
                _ => {
                    if !pg || v(7) == "builtin" {
                        design::read_builtin(&mut ty, v(1), pg);
                    }
                    Vec::new()
                }
            };
            let generated = v(6) == "1";
            columns.push(GridColumn {
                info: FieldInfo {
                    name: name.into(),
                    key: key > 0,
                    automatic: !v(5).is_empty(),
                    nullable: key == 0 && v(3) == "1",
                    has_default: v(4) == "1",
                    readonly: generated
                        || (pg && v(5) == "a")
                        || matches!(
                            ty.val(Type),
                            "BIT"
                                | "BLOB"
                                | "BYTEA"
                                | "BINARY"
                                | "VARBINARY"
                                | "LONGBLOB"
                                | "MEDIUMBLOB"
                                | "TINYBLOB"
                        ),
                    declared_type: design::type_sql(&ty),
                    linked: false,
                },
                generated,
                members,
            });
        }
        ensure!(!columns.is_empty(), "Missing table {table}");
        primary.sort_by_key(|(i, _)| *i);
        Ok(Self {
            table: table.into(),
            dialect,
            columns,
            primary: primary.into_iter().map(|(_, name)| name).collect(),
            references: links.map_or_else(Vec::new, |d| design::references(&d.rows)),
        })
    }
}

impl Server {
    fn grid_columns_sql(&self, name: &str) -> String {
        let schema = literal(&self.namespace);
        let table = literal(name);
        match self.dialect {
            Postgres => format!("SELECT a.attname,format_type(a.atttypid,a.atttypmod),
                coalesce(array_position(k.conkey,a.attnum),0),(NOT a.attnotnull)::int,
                a.atthasdef::int,a.attidentity,(a.attgenerated<>'')::int,
                CASE WHEN t.typtype='b' AND t.typnamespace='pg_catalog'::regnamespace
                     THEN 'builtin' ELSE t.typtype::text END,
                CASE WHEN t.typtype='e' THEN (SELECT json_agg(enumlabel ORDER BY enumsortorder)
                     FROM pg_enum WHERE enumtypid=t.oid) END
                FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
                JOIN pg_attribute a ON a.attrelid=c.oid JOIN pg_type t ON t.oid=a.atttypid
                LEFT JOIN pg_constraint k ON k.conrelid=c.oid AND k.contype='p'
                WHERE n.nspname={schema} AND c.relname={table} AND a.attnum>0 AND NOT a.attisdropped
                ORDER BY a.attnum"),
            MySql => format!("SELECT c.column_name,c.column_type,coalesce(k.ordinal_position,0),
                c.is_nullable='YES',c.column_default IS NOT NULL,IF(c.extra LIKE '%auto_increment%', 'auto', ''),
                c.generation_expression<>'',c.data_type
                FROM information_schema.columns c LEFT JOIN information_schema.key_column_usage k
                ON k.table_schema=c.table_schema AND k.table_name=c.table_name
                AND k.column_name=c.column_name AND k.constraint_name='PRIMARY'
                WHERE c.table_schema={schema} AND c.table_name={table} ORDER BY c.ordinal_position"),
        }
    }

    pub fn execute(&self, sql: &str, page: Page, cancel: Arc<AtomicBool>) -> Result<Output> {
        self.execute_page(sql, page, cancel, None)
    }
    pub fn execute_page(
        &self,
        sql: &str,
        mut page: Page,
        cancel: Arc<AtomicBool>,
        cached: Option<Arc<GridMetadata>>,
    ) -> Result<Output> {
        let start = Instant::now();
        let base = db::statement_start(sql).trim_end_matches(';').trim_end();
        ensure!(!base.is_empty(), "Enter SQL to run");
        let head = base.split_whitespace().next().unwrap().to_ascii_uppercase();
        let table = db::selected_table(base);
        let table_view = table.is_some();
        let direct = table
            .map(|name| (name, vec!["*".to_owned()]))
            .or_else(|| projection(base));
        let mut executed = sql.to_string();
        let mut total = None;
        page.size = page.size.max(1);
        // Page simple reads on the server. Do not replay a batch or a writable CTE.
        let mut metadata = None;
        let mut described = None;
        if let Some((table, fields)) = &direct {
            self.verify_context()?;
            metadata = cached.filter(|m| m.table == *table && m.dialect == self.dialect);
            let mut source = if table_view {
                format!("FROM {}", ident(table))
            } else {
                format!("FROM ({base}\n) AS luma_result")
            };
            if !page.filters.is_empty() {
                // A wildcard already has ordered column names from the catalog.
                // Reuse them for both the predicate and the empty-result header.
                let cols = described.insert(
                    if fields == &["*"]
                        && let Some(m) = &metadata
                    {
                        m.columns
                            .iter()
                            .map(|c| Column {
                                name: c.info.name.clone(),
                                ..Default::default()
                            })
                            .collect()
                    } else {
                        self.describe(base)?
                    },
                );
                let expressions = cols.iter().map(|col| ident(&col.name)).collect::<Vec<_>>();
                source.push_str(&page.where_sql(&expressions, Some(self.dialect))?);
            }
            // Batch the small grid descriptors with the count on the first page.
            // Never request indexes, trigger bodies or table DDL on this path.
            let mut count_sql = String::new();
            if metadata.is_none() {
                count_sql.push_str(&self.grid_columns_sql(table));
                count_sql.push_str("; ");
                if table_view {
                    count_sql.push_str(&self.foreign_keys_sql(table, false));
                    count_sql.push_str("; ");
                }
            }
            count_sql.push_str(&format!("SELECT count(*) {source}"));
            let result = self.run(&count_sql, &cancel).map_err(|e| {
                let offset = e.downcast_ref::<WireFailure>().and_then(|f| {
                    sql::diagnostic::remote_offset(&f.cause, &count_sql, sql, f.completed.len())
                });
                sql::diagnostic::located(e, offset)
            })?;
            let n: usize = result.first()?.parse()?;
            let mut parts = result.previous.into_iter();
            if let Some(fields) = parts.next() {
                metadata = GridMetadata::read(table, self.dialect, fields, parts.next())
                    .ok()
                    .map(Arc::new);
            }
            total = Some(n);
            page.index = page.index.min(n.saturating_sub(1) / page.size);
            let mut order = page.order_terms();
            // Give generated table pages a stable order, including ties in a user sort.
            // Never append keys to arbitrary editor SQL with its own ordering.
            if table_view && let Some(m) = &metadata {
                for key in &m.primary {
                    if !page
                        .sort
                        .iter()
                        .any(|(i, _)| m.columns.get(*i).is_some_and(|c| c.info.name == *key))
                    {
                        order.push(ident(key));
                    }
                }
            }
            static LIMITED: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r"(?i)\b(limit|offset|fetch)\b").unwrap());
            let plain = !table_view
                && page.filters.is_empty()
                && page.sort.is_empty()
                && !LIMITED.is_match(base);
            let mut query: String = if plain {
                base.into()
            } else {
                format!("SELECT * {source}")
            };
            if !order.is_empty() {
                query.push_str(" ORDER BY ");
                query.push_str(&order.join(", "));
            }
            executed = format!(
                "{query}\nLIMIT {} OFFSET {};",
                page.size,
                page.index * page.size
            );
        }
        let result = self.run(&executed, &cancel);
        self.track_transaction(base, result.is_ok());
        let dialect = self.editor_dialect();
        let mut data = match result {
            Ok(data) => data,
            Err(error) => {
                return Err(match error.downcast::<WireFailure>() {
                    Ok(failure) => {
                        let offset = sql::diagnostic::remote_offset(
                            &failure.cause,
                            &executed,
                            sql,
                            failure.completed.len(),
                        );
                        let spans = sql::statements(sql, dialect);
                        let outputs =
                            self.completed_results(failure.completed, sql, &spans, &page, false);
                        sql::diagnostic::located(
                            db::batch_error(failure.cause.into(), outputs),
                            offset,
                        )
                    }
                    Err(e) => e,
                });
            }
        };
        if !data.previous.is_empty() {
            let spans = sql::statements(sql, dialect);
            let mut parts = std::mem::take(&mut data.previous);
            parts.push(data);
            let mut results = self.completed_results(parts, sql, &spans, &page, true);
            let mut last = results.pop().unwrap();
            last.previous = results;
            return Ok(last);
        }
        if data.cols.is_empty()
            && matches!(head.as_str(), "SELECT" | "WITH")
            && sql::statements(base, dialect).len() == 1
        {
            data.cols = described.unwrap_or_else(|| self.describe(base).unwrap_or_default());
        }
        let mut out = Output {
            cols: data.cols,
            rows: data.rows,
            executed,
            explain: head == "EXPLAIN",
            ..Default::default()
        };
        if let Some((_, fields)) = direct {
            out.source = sql.to_string();
            out.page = page;
            out.total = total.unwrap_or(out.rows.len());
            // A concurrent schema change can reorder SELECT * without changing its width.
            if let Some(grid) = metadata
                && (fields != ["*"]
                    || grid
                        .columns
                        .iter()
                        .map(|c| c.info.name.as_str())
                        .eq(out.cols.iter().map(|c| c.name.as_str())))
            {
                self.attach_fields(&mut out, &grid, fields);
                out.grid_metadata = Some(grid);
            }
        } else {
            out.total = out.rows.len();
            if !out.cols.is_empty() {
                out.refine(page);
            }
        }
        if self.dialect == Postgres && out.grid_metadata.is_none() {
            self.pg_types(&mut out.cols, &mut HashMap::new())?;
        }
        out.info = if out.cols.is_empty() {
            format!("{} rows affected", data.affected)
        } else {
            format!("{} rows returned", out.rows.len())
        };
        out.elapsed = start.elapsed().as_secs_f64() * 1000.;
        Ok(out)
    }
    fn pg_types(
        &self,
        cols: &mut [Column],
        types: &mut HashMap<u32, (String, Vec<String>)>,
    ) -> Result<()> {
        for col in cols.iter_mut().filter(|c| c.pg_oid >= 16384) {
            let oid = col.pg_oid;
            if let std::collections::hash_map::Entry::Vacant(e) = types.entry(oid) {
                let data = self.raw(&format!("SELECT format_type({oid},NULL), json_agg(enumlabel ORDER BY enumsortorder) FROM pg_enum WHERE enumtypid={oid}"))?;
                let labels: Vec<String> = data.rows[0][1]
                    .as_deref()
                    .map(serde_json::from_str)
                    .transpose()?
                    .unwrap_or_default();
                e.insert((data.first()?.to_owned(), labels));
            }
            (col.ty, col.enum_values) = types[&oid].clone();
        }
        Ok(())
    }
    fn completed_results(
        &self,
        sets: Vec<Data>,
        script: &str,
        spans: &[std::ops::Range<usize>],
        page: &Page,
        describe: bool,
    ) -> Vec<Output> {
        let mut types = HashMap::new();
        sets.into_iter()
            .enumerate()
            .map(|(i, mut data)| {
                let executed = spans.get(i).map_or("", |r| script[r.clone()].trim());
                let head = db::statement_start(executed)
                    .split_whitespace()
                    .next()
                    .unwrap_or_default();
                // Simple protocol reports no row metadata when a SELECT is empty.
                if describe
                    && data.cols.is_empty()
                    && matches!(
                        head.to_ascii_uppercase().as_str(),
                        "SELECT" | "WITH" | "VALUES"
                    )
                {
                    data.cols = self.describe(executed).unwrap_or_default();
                }
                if describe && self.dialect == Postgres {
                    // Later DDL may have removed a type. Keep the rows even if
                    // the server can no longer describe it after the script.
                    let _ = self.pg_types(&mut data.cols, &mut types);
                }
                let total = data.rows.len();
                let info = if data.cols.is_empty() {
                    format!("{} rows affected", data.affected)
                } else {
                    format!("{total} rows returned")
                };
                let mut out = Output {
                    cols: data.cols,
                    rows: data.rows,
                    executed: executed.into(),
                    elapsed: data.elapsed,
                    info,
                    total,
                    ..Default::default()
                };
                if !out.cols.is_empty() {
                    out.refine(page.clone());
                }
                out
            })
            .collect()
    }
    fn attach_fields(&self, out: &mut Output, grid: &GridMetadata, mut names: Vec<String>) {
        if names == ["*"] {
            names = grid.columns.iter().map(|r| r.info.name.clone()).collect();
        }
        if names.len() != out.cols.len() {
            return;
        }
        let mut fields = Vec::new();
        for (col, name) in out.cols.iter_mut().zip(&names) {
            let Some(f) = grid.columns.iter().find(|f| f.info.name == *name) else {
                return;
            };
            col.key = f.info.key;
            col.ty.clone_from(&f.info.declared_type);
            col.enum_values.clone_from(&f.members);
            fields.push(f.info.clone());
        }
        let keys = &grid.primary;
        if keys.is_empty()
            || fields
                .iter()
                .any(|f| f.key && (mysql_binary(&f.declared_type) || f.declared_type == "BYTEA"))
            || keys.iter().any(|k| !names.contains(k))
            || names.iter().collect::<HashSet<_>>().len() != fields.len()
        {
            return;
        }
        let insert = grid.columns.iter().all(|f| {
            f.info.nullable
                || f.info.automatic
                || f.info.has_default
                || f.generated
                || fields.iter().any(|c| c.name == f.info.name && !c.readonly)
        });
        let ids = out.rows.iter().map(|r| row_id(r, &fields)).collect();
        out.editable = Some(RowSource {
            dialect: Some(self.dialect),
            base: WriteTarget {
                table: grid.table.clone(),
                primary: keys.clone(),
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
    pub(crate) fn batch_rows(&self, out: &Output, changes: batch::Changes) -> Result<String> {
        let src = out.editable.as_ref().context("Read-only results")?;
        self.verify_context()?;
        self.atomic(|| {
            let mut log = vec![];
            for (r, change) in changes {
                let condition = self.lock_row(out, r)?;
                let stmt = match change {
                    batch::Change::Delete => delete_statement(out, r)?,
                    batch::Change::Update(fields) => {
                        let values = fields.into_iter().map(|(i, v)| {
                            let field = &src.fields[i];
                            (Alias::new(&field.name), self.dialect.param(field, v))
                        });
                        self.dialect.backend().build(
                            Query::update()
                                .table(Alias::new(&src.base.table))
                                .values(values)
                                .cond_where(condition),
                        )
                    }
                };
                ensure!(
                    self.bound(&stmt, false)?.affected == 1,
                    "Expected to change exactly one row."
                );
                log.push(format!("{stmt};"));
            }
            Ok(log.join("\n"))
        })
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
            let refreshed = self.execute_page(
                &out.source,
                out.page.clone(),
                Default::default(),
                out.grid_metadata.clone(),
            )?;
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
