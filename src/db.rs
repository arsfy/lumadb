use anyhow::{Result, bail, ensure};
use rusqlite::{
    Batch, Connection, Statement,
    hooks::{AuthAction, AuthContext, Authorization},
    types::ValueRef,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub const RECENT: &str = include_str!("../assets/recent.sql");

pub fn ident(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}
pub fn literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}
pub fn select(name: &str) -> String {
    format!("SELECT * FROM {};", ident(name))
}

#[derive(Default, Clone)]
pub struct Schema {
    pub tables: Vec<String>,
    pub views: Vec<String>,
    pub indexes: Vec<String>,
    pub ddl: std::collections::HashMap<String, String>,
}

#[derive(Default, Clone, PartialEq, Eq)]
pub struct Page {
    pub index: usize,
    pub size: usize,
    pub sort: Option<(usize, bool)>,
    pub filter: String,
    pub field: Option<usize>,
}

#[derive(Clone, Default)]
pub struct Column {
    pub name: String,
    pub ty: String,
    pub key: bool,
}

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct FieldInfo {
    pub name: String,
    pub key: bool,
    pub automatic: bool,
    pub readonly: bool,
    pub nullable: bool,
    pub has_default: bool,
    pub linked: bool,
}
#[derive(Default, PartialEq, Eq)]
pub struct RowSource {
    pub table: String,
    pub rowid: String,
    pub fields: Vec<FieldInfo>,
    pub ids: Vec<i64>,
    pub linked_ids: Vec<i64>,
    pub insert: bool,
}

// Only plain projections have an unambiguous write target. Keep the backing
// row IDs out of the visible projection, including search, sorting and export.
fn row_source(db: &Connection, base: &str, names: &[String]) -> Option<(RowSource, String)> {
    use regex::Regex;
    use std::sync::LazyLock;
    static SELECT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)^select\s+(.+?)\s+from\s+((?:"(?:[^"]|"")*"|[[:word:]]+))(.*)$"#)
            .unwrap()
    });
    static TAIL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?is)^(?:(?:as\s+)?([[:word:]]+)\s*)?(?:(?:where\b|order\s+by\b|limit\b).*)?$"#,
        )
        .unwrap()
    });
    static FORBIDDEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i);|--|/\*|\b(union|except|intersect|distinct|group|having|window|returning|join|select)\b").unwrap()
    });
    static FIELD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)^(?:([[:word:]]+)\.)?("(?:[^"]|"")*"|[[:word:]]+)(?:\s+as\s+(?:"(?:[^"]|"")*"|[[:word:]]+))?$"#).unwrap()
    });
    let joined = base == RECENT.trim().trim_end_matches(';');
    let statement = base
        .lines()
        .skip_while(|l| l.trim().is_empty() || l.trim_start().starts_with("--"))
        .collect::<Vec<_>>()
        .join("\n");
    let select = SELECT.captures(&statement)?;
    let parse_ident = |s: &str| {
        s.strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(s)
            .replace("\"\"", "\"")
    };
    let requested = parse_ident(&select[2]);
    let tail = select[3].trim();
    let mut alias = requested.clone();
    if joined {
        alias = "o".into();
    } else {
        if FORBIDDEN.is_match(&statement[6..]) {
            return None;
        }
        let rest = TAIL.captures(tail)?;
        if let Some(a) = rest.get(1)
            && !matches!(
                a.as_str().to_ascii_uppercase().as_str(),
                "WHERE" | "ORDER" | "LIMIT"
            )
        {
            alias = a.as_str().into();
        }
    }
    let table: String = db
        .query_row(
            "SELECT name FROM pragma_table_list
         WHERE schema='main' AND type='table' AND wr=0
           AND name=?1 COLLATE NOCASE AND name NOT GLOB 'sqlite_*'
           AND NOT EXISTS (SELECT 1 FROM temp.sqlite_schema WHERE name=?1 COLLATE NOCASE)",
            [requested],
            |r| r.get(0),
        )
        .ok()?;
    let mut fields = db
        .prepare(
            r#"SELECT name,type,pk,hidden,"notnull",dflt_value IS NOT NULL
           FROM pragma_table_xinfo(?1,'main') ORDER BY cid"#,
        )
        .ok()?
        .query_map([&table], |r| {
            let key = r.get::<_, usize>(2)? > 0;
            Ok(FieldInfo {
                name: r.get(0)?,
                key,
                automatic: key && r.get::<_, String>(1)?.eq_ignore_ascii_case("integer"),
                readonly: r.get::<_, usize>(3)? != 0,
                nullable: !key && !r.get::<_, bool>(4)?,
                has_default: r.get(5)?,
                linked: false,
            })
        })
        .ok()?
        .collect::<rusqlite::Result<Vec<_>>>()
        .ok()?;
    let rowid = ["rowid", "_rowid_", "oid"]
        .into_iter()
        .find(|n| fields.iter().all(|f| !f.name.eq_ignore_ascii_case(n)))?;
    let pk_index: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_index_list(?1) WHERE origin='pk')",
            [&table],
            |r| r.get(0),
        )
        .ok()?;
    for f in &mut fields {
        f.automatic &= !pk_index;
    }
    let mut projected = vec![];
    if select[1].trim() == "*" || select[1].trim().eq_ignore_ascii_case(&format!("{alias}.*")) {
        projected = fields.clone();
    } else {
        for item in select[1].split(',') {
            let col = FIELD.captures(item.trim())?;
            if joined && col.get(1)?.as_str() == "c" {
                projected.push(FieldInfo {
                    name: "name".into(),
                    linked: true,
                    ..Default::default()
                });
                continue;
            }
            if col
                .get(1)
                .is_some_and(|a| !a.as_str().eq_ignore_ascii_case(&alias))
            {
                return None;
            }
            let n = parse_ident(&col[2]);
            let f = fields.iter().find(|f| f.name.eq_ignore_ascii_case(&n))?;
            if projected.contains(f) {
                return None;
            }
            projected.push(f.clone());
        }
    }
    if projected.len() != names.len() {
        return None;
    }
    let insert = fields.iter().all(|f| {
        f.nullable
            || f.has_default
            || f.automatic
            || f.readonly
            || projected.contains(f)
            || (joined && f.name == "customer_id")
    });
    let hidden = if joined { ", c.rowid" } else { "" };
    let augmented = format!(
        "SELECT {}, {}.{rowid}{hidden} FROM {}",
        &select[1],
        ident(&alias),
        &statement[select.get(2)?.start()..]
    );
    Some((
        RowSource {
            table,
            rowid: rowid.into(),
            fields: projected,
            insert,
            ..Default::default()
        },
        augmented,
    ))
}

#[derive(Default)]
pub struct Output {
    pub cols: Vec<Column>,
    pub rows: Vec<Vec<Option<String>>>,
    pub total: usize,
    pub page: Page,
    pub source: String,
    pub executed: String,
    pub info: String,
    pub elapsed: f64,
    pub editable: Option<RowSource>,
}

impl Output {
    #[cfg(test)]
    pub fn key(&self) -> Option<usize> {
        self.cols.iter().position(|c| c.key)
    }
    pub fn visible(&self, r: usize, c: usize) -> String {
        let Some(v) = &self.rows[r][c] else {
            return "NULL".into();
        };
        if ["amount", "price", "cost", "total"]
            .iter()
            .any(|k| self.cols[c].name.ends_with(k))
            && let Ok(n) = v.parse::<f64>()
        {
            return format!("{n:.2}");
        }
        v.clone()
    }

    pub fn export(&self, json: bool, cols: &[usize]) -> Result<Vec<u8>> {
        if json {
            let objects: Vec<_> = self
                .rows
                .iter()
                .map(|row| {
                    cols.iter()
                        .map(|&i| {
                            let c = &self.cols[i];
                            let ty = c.ty.split('(').next().unwrap_or_default();
                            let value = match &row[i] {
                                Some(v)
                                    if matches!(
                                        ty,
                                        "INTEGER"
                                            | "REAL"
                                            | "NUMERIC"
                                            | "DECIMAL"
                                            | "INT"
                                            | "FLOAT"
                                            | "DOUBLE"
                                    ) =>
                                {
                                    v.parse::<serde_json::Number>()
                                        .map(serde_json::Value::Number)
                                        .unwrap_or_else(|_| v.clone().into())
                                }
                                Some(v) => v.clone().into(),
                                None => serde_json::Value::Null,
                            };
                            (c.name.clone(), value)
                        })
                        .collect::<std::collections::BTreeMap<_, _>>()
                })
                .collect();
            return Ok(serde_json::to_vec_pretty(&objects)?);
        }
        let mut writer = csv::Writer::from_writer(Vec::new());
        writer.write_record(cols.iter().map(|&i| &self.cols[i].name))?;
        for row in &self.rows {
            writer.write_record(cols.iter().map(|&i| row[i].as_deref().unwrap_or("")))?;
        }
        Ok(writer.into_inner()?)
    }
}

pub fn open(count: usize, analytics: bool) -> Result<Connection> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA temp_store=MEMORY;")?;
    if analytics {
        db.execute_batch(include_str!("../assets/analytics.sql"))?;
    } else if count > 0 {
        let tx = db.unchecked_transaction()?;
        tx.execute_batch(include_str!("../assets/shop.sql"))?;
        tx.execute_batch("UPDATE customers SET email=lower(replace(name,' ','.'))||'@example.com', city=CASE (id-1)%5 WHEN 0 THEN 'London' WHEN 1 THEN 'Tokyo' WHEN 2 THEN 'Berlin' WHEN 3 THEN 'San Francisco' ELSE 'Paris' END;
        INSERT INTO users SELECT id,lower(replace(name,' ','.')),email,CASE WHEN id=1 THEN 'admin' WHEN id<=6 THEN 'editor' ELSE 'member' END FROM customers;
        INSERT INTO reviews SELECT id,1+(id-1)%6,id,5-(id-1)%3,CASE (id-1)%3 WHEN 0 THEN 'Great value' WHEN 1 THEN 'Very useful' ELSE 'As expected' END FROM customers;")?;
        {
            let mut insert=tx.prepare("INSERT INTO orders VALUES (?1,?2,?3,?4,?5,datetime('2025-06-18 14:32:08',?6||' seconds'))")?;
            let mut seconds = 0i64;
            for i in 0..count {
                let amount = [
                    299., 159.9, 1280.5, 459., 899., 239.99, 568., 349.5, 126., 1099.,
                ]
                .get(i)
                .copied()
                .unwrap_or((50 + (i * 719) % 1791) as f64 + [0., 0.5, 0.99][i % 3]);
                let status = [
                    "paid", "pending", "paid", "refunded", "paid", "pending", "paid", "paid",
                    "refunded", "paid", "pending",
                ][i % 11];
                let channel = [
                    "Credit Card",
                    "PayPal",
                    "Alipay",
                    "Credit Card",
                    "WeChat Pay",
                    "Credit Card",
                    "PayPal",
                    "Alipay",
                    "WeChat Pay",
                ][i % 9];
                insert.execute((10086 - i, 1 + i % 30, amount, status, channel, seconds))?;
                seconds -= 655 + ((i * 1107) % 2533) as i64;
            }
        }
        tx.execute("INSERT INTO order_items SELECT ?1-10086+id,id,1+(10086-id)%6,1+(10086-id)%3 FROM orders",[count])?;
        tx.execute("INSERT INTO payments SELECT ?1-10086+id,id,total_amount,payment_method,created_at FROM orders WHERE status!='pending'",[count])?;
        tx.commit()?;
    }
    // A demo profile must never attach or create external databases.
    db.authorizer(Some(|ctx: AuthContext<'_>| match ctx.action {
        AuthAction::Attach { .. } | AuthAction::Detach { .. } => Authorization::Deny,
        _ => Authorization::Allow,
    }));
    db.set_limit(
        rusqlite::limits::Limit::SQLITE_LIMIT_LENGTH,
        16 * 1024 * 1024,
    );
    Ok(db)
}

pub fn catalog(db: &Connection) -> Result<Schema> {
    let mut out = Schema::default();
    let mut stmt=db.prepare("SELECT type,name,sql FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%' AND sql IS NOT NULL ORDER BY name")?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let name: String = r.get(1)?;
        match r.get::<_, String>(0)?.as_str() {
            "table" => out.tables.push(name.clone()),
            "view" => out.views.push(name.clone()),
            "index" => out.indexes.push(name.clone()),
            _ => {}
        }
        out.ddl.insert(name, r.get(2)?);
    }
    Ok(out)
}

fn read(stmt: &mut Statement<'_>, max: usize) -> Result<Output> {
    let mut cols: Vec<_> = stmt
        .columns()
        .iter()
        .map(|c| Column {
            name: c.name().into(),
            ty: c.decl_type().unwrap_or_default().to_uppercase(),
            key: false,
        })
        .collect();
    let mut rows = Vec::new();
    let mut cursor = stmt.query([])?;
    let mut bytes = 0;
    while let Some(row) = cursor.next()? {
        ensure!(
            rows.len() < max,
            "Result too large. Add LIMIT to the query."
        );
        let mut values = Vec::with_capacity(cols.len());
        for (i, col) in cols.iter_mut().enumerate() {
            bytes += std::mem::size_of::<Option<String>>();
            ensure!(
                bytes < 64 * 1024 * 1024,
                "Result exceeds 64 MB. Reduce the page size."
            );
            let (ty, val) = match row.get_ref(i)? {
                ValueRef::Null => {
                    values.push(None);
                    continue;
                }
                ValueRef::Integer(v) => ("INTEGER", v.to_string()),
                ValueRef::Real(v) => ("REAL", v.to_string()),
                ValueRef::Text(v) => ("TEXT", String::from_utf8_lossy(v).into_owned()),
                ValueRef::Blob(v) => ("BLOB", format!("<{} bytes>", v.len())),
            };
            bytes += val.len();
            ensure!(
                bytes < 64 * 1024 * 1024,
                "Result exceeds 64 MB. Reduce the page size."
            );
            if col.ty.is_empty() {
                col.ty = ty.into()
            }
            values.push(Some(val));
        }
        rows.push(values);
    }
    for col in &mut cols {
        if col.ty.is_empty() {
            col.ty = "UNKNOWN".into()
        }
    }
    Ok(Output {
        cols,
        total: rows.len(),
        rows,
        ..Default::default()
    })
}

fn paged(db: &Connection, sql: &str, mut page: Page) -> Result<Output> {
    let base = sql.trim().trim_end_matches(';');
    let from = format!(" FROM (\n{base}\n) AS result");
    let names: Vec<String> = db
        .prepare(&format!("SELECT *{from}"))?
        .column_names()
        .into_iter()
        .map(String::from)
        .collect();
    let plan = row_source(db, base, &names).filter(|(_, stmt)| db.prepare(stmt).is_ok());
    let mut source = plan.as_ref().map_or(from.clone(), |(_, stmt)| {
        format!(" FROM (\n{stmt}\n) AS result")
    });
    let prefix = source.len();
    if !page.filter.is_empty() {
        let tests: Vec<_> = names
            .iter()
            .enumerate()
            .filter(|(i, _)| page.field.is_none_or(|c| *i == c))
            .map(|(_, n)| {
                format!(
                    "instr(lower(CAST({} AS TEXT)),lower({}))>0",
                    ident(n),
                    literal(&page.filter)
                )
            })
            .collect();
        ensure!(!tests.is_empty(), "Field no longer exists");
        source.push_str(&format!(" WHERE {}", tests.join(" OR ")));
    }
    let total: usize = db.query_row(&format!("SELECT COUNT(*){source}"), [], |row| row.get(0))?;
    if let Some((idx, desc)) = page.sort {
        ensure!(idx < names.len(), "Sort field no longer exists");
        source.push_str(&format!(
            " ORDER BY {} {}",
            idx + 1,
            if desc { "DESC" } else { "ASC" }
        ));
    }
    page.size = page.size.max(1);
    page.index = page.index.min(total.saturating_sub(1) / page.size);
    let executed = format!(
        "SELECT *{source} LIMIT {} OFFSET {}",
        page.size,
        page.size * page.index
    );
    let mut out = read(&mut db.prepare(&executed)?, page.size)?;
    if let Some((mut edit, _)) = plan {
        let joined = edit.fields.iter().any(|f| f.linked);
        for row in &mut out.rows {
            let mut pop_id = || -> Result<i64> {
                Ok(row
                    .pop()
                    .flatten()
                    .ok_or_else(|| anyhow::anyhow!("Missing row identity"))?
                    .parse()?)
            };
            if joined {
                edit.linked_ids.push(pop_id()?);
            }
            edit.ids.push(pop_id()?);
        }
        out.cols.truncate(names.len());
        for (col, f) in out.cols.iter_mut().zip(&edit.fields) {
            col.key = f.key;
        }
        out.editable = Some(edit);
    }
    out.source = sql.into();
    out.executed = format!(
        "SELECT *{from}{} LIMIT {} OFFSET {}",
        &source[prefix..],
        page.size,
        page.size * page.index
    );
    out.total = total;
    out.page = page;
    Ok(out)
}

pub fn execute(db: &Connection, sql: &str, page: Page, cancel: Arc<AtomicBool>) -> Result<Output> {
    let start = Instant::now();
    db.progress_handler(
        3000,
        Some(move || cancel.load(Ordering::Relaxed) || start.elapsed() > Duration::from_secs(15)),
    );
    let result = (|| {
        // Explain must never execute the rest of a pasted script.
        if sql
            .split_whitespace()
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case("explain"))
        {
            let mut batch = Batch::new(db, sql);
            batch.next()?;
            ensure!(
                batch.next()?.is_none(),
                "Explain accepts a single SQL statement"
            );
        }
        let mut last = None;
        let mut affected = 0;
        for stmt in Batch::new(db, sql) {
            let mut stmt = stmt?;
            let text = stmt.expanded_sql().unwrap_or_default();
            let head = text
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.starts_with("--"))
                .unwrap_or_default();
            let word = head
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_uppercase();
            let mut out = if stmt.readonly()
                && matches!(word.as_str(), "SELECT" | "WITH" | "VALUES")
                && stmt.column_count() > 0
            {
                paged(db, &text, page.clone())?
            } else {
                let changes = db.total_changes();
                let mut out = read(&mut stmt, 10000)?;
                affected += db.total_changes() - changes;
                out.executed = text;
                out
            };
            out.info = format!(
                "{} rows returned · {affected} rows affected",
                out.rows.len()
            );
            last = Some(out);
        }
        let mut out = last.ok_or_else(|| anyhow::anyhow!("Enter SQL to run"))?;
        out.elapsed = start.elapsed().as_secs_f64() * 1000.;
        Ok(out)
    })();
    db.progress_handler(0, None::<fn() -> bool>);
    result
}

/// Emit tables before their contents, then indexes, views and triggers. Creating
/// triggers last avoids firing them a second time during a restore.
pub fn dump(db: &Connection, table: Option<&str>) -> Result<String> {
    let mut schema=db.prepare("SELECT type,name,sql FROM sqlite_schema
        WHERE sql IS NOT NULL AND name NOT GLOB 'sqlite_*' AND (?1 IS NULL OR tbl_name=?1)
        ORDER BY CASE type WHEN 'table' THEN 0 WHEN 'index' THEN 1 WHEN 'view' THEN 2 ELSE 3 END, name")?;
    let mut rows = schema.query([table])?;
    let mut script = String::from("SAVEPOINT restore;\nPRAGMA defer_foreign_keys=ON;\n");
    while let Some(row) = rows.next()? {
        let kind: String = row.get(0)?;
        let name: String = row.get(1)?;
        let ddl: String = row.get(2)?;
        script.push_str(&format!("{ddl};\n"));
        if kind != "table" {
            continue;
        }
        let names = db
            .prepare("SELECT name FROM pragma_table_xinfo(?) WHERE hidden=0")?
            .query_map([&name], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let columns = names
            .iter()
            .map(|n| ident(n))
            .collect::<Vec<_>>()
            .join(", ");
        let quoted = names
            .iter()
            .map(|n| format!("quote({})", ident(n)))
            .collect::<Vec<_>>()
            .join(", ");
        let table = ident(&name);
        let mut stmt = db.prepare(&format!("SELECT {quoted} FROM {table}"))?;
        let mut records = stmt.query([])?;
        while let Some(record) = records.next()? {
            let values = (0..names.len())
                .map(|i| record.get::<_, String>(i))
                .collect::<rusqlite::Result<Vec<_>>>()?;
            script.push_str(&format!(
                "INSERT INTO {table} ({columns}) VALUES ({});\n",
                values.join(", ")
            ));
            ensure!(script.len() < 64 * 1024 * 1024, "SQL dump exceeds 64 MB");
        }
    }
    script.push_str("RELEASE restore;\n");
    Ok(script)
}

pub fn csv_script(name: &str, bytes: &[u8]) -> Result<String> {
    let mut csv = csv::Reader::from_reader(bytes);
    let header = csv.headers()?.iter().map(ident).collect::<Vec<_>>();
    if header.is_empty() {
        bail!("CSV header missing")
    }
    let mut script = format!(
        "CREATE TABLE {} ({} TEXT);\n",
        ident(name),
        header.join(" TEXT, ")
    );
    for row in csv.records() {
        let values = row?.iter().map(literal).collect::<Vec<_>>();
        script.push_str(&format!(
            "INSERT INTO {} VALUES ({});\n",
            ident(name),
            values.join(", ")
        ));
    }
    Ok(script)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(db: &Connection, sql: &str, index: usize) -> Result<Output> {
        execute(
            db,
            sql,
            Page {
                index,
                size: 1000,
                ..Default::default()
            },
            Default::default(),
        )
    }
    #[test]
    fn editing_metadata_stays_out_of_results_and_exports() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE items(label TEXT, uppercase TEXT AS (upper(label)));
            INSERT INTO items(label) VALUES ('red'), ('blue');
            CREATE VIEW colors AS SELECT * FROM items;
            CREATE TABLE pairs(a INTEGER,b INTEGER, PRIMARY KEY(a,b));
            CREATE TABLE keyed(k TEXT PRIMARY KEY) WITHOUT   ROWID;",
        )?;
        let out = run(
            &db,
            "SELECT i.label AS color FROM items AS i ORDER BY label",
            0,
        )?;
        let edit = out.editable.as_ref().unwrap();
        assert_eq!(edit.fields[0].name, "label");
        assert_eq!(edit.ids, [2, 1]);
        assert_eq!(out.cols.len(), 1);
        assert_eq!(out.rows[0].len(), 1);
        assert!(!out.executed.contains("rowid"));
        assert_eq!(
            String::from_utf8(out.export(false, &[0])?)?,
            "color\nblue\nred\n"
        );
        assert!(run(&db, "SELECT * FROM items", 0)?.editable.unwrap().fields[1].readonly);
        let pairs = run(&db, "SELECT * FROM pairs", 0)?.editable.unwrap();
        assert!(pairs.fields.iter().all(|f| f.key && !f.automatic));
        for query in [
            "SELECT * FROM colors",
            "SELECT * FROM keyed",
            "SELECT DISTINCT label FROM items",
            "SELECT label, count(*) FROM items GROUP BY label",
            "SELECT a.label FROM items a JOIN items b ON a.label=b.label",
            "SELECT label FROM items UNION SELECT label FROM items",
        ] {
            assert!(run(&db, query, 0)?.editable.is_none(), "{query}");
        }
        Ok(())
    }
    #[test]
    fn matches_prototype() -> Result<()> {
        let db = open(2256, false)?;
        let out = run(&db, RECENT, 0)?;
        assert_eq!(out.total, 2193);
        assert_eq!(out.visible(0, 1), "Olivia Martin");
        assert_eq!(out.visible(1, 5), "2025-06-18 14:21:13");
        assert_eq!(out.key(), Some(0));
        assert_eq!(run(&db, &out.source, 2)?.rows.len(), 193);
        Ok(())
    }
    #[test]
    fn restore_and_transfer() -> Result<()> {
        let db = open(256, false)?;
        let script = csv_script("new list", b"title,note\nO'Neil,\"one, two\"\n")?;
        db.execute_batch(&script)?;
        let restored = open(0, false)?;
        restored.execute_batch(&dump(&db, None)?)?;
        assert_eq!(catalog(&restored)?.indexes.len(), 2);
        assert_eq!(
            run(&restored, &select("new list"), 0)?.visible(0, 0),
            "O'Neil"
        );
        let result = run(
            &restored,
            "SELECT id,status FROM orders ORDER BY id DESC LIMIT 1",
            0,
        )?;
        let json: serde_json::Value = serde_json::from_slice(&result.export(true, &[0, 1])?)?;
        assert_eq!(json[0]["id"], 10086);
        assert_eq!(
            String::from_utf8(result.export(false, &[1])?)?,
            "status\npaid\n"
        );
        assert!(run(&db, "EXPLAIN QUERY PLAN SELECT 1; DELETE FROM orders;", 0).is_err());
        assert_eq!(run(&db, "SELECT * FROM orders", 0)?.total, 256);
        Ok(())
    }
    #[test]
    fn scripts_and_rollback() -> Result<()> {
        let db = open(0, false)?;
        let out = run(
            &db,
            "CREATE TABLE t(id INTEGER PRIMARY KEY); BEGIN; INSERT INTO t VALUES (1); SELECT * FROM t;",
            0,
        )?;
        assert_eq!(run(&db, &out.source, 0)?.total, 1);
        run(&db, "ROLLBACK", 0)?;
        assert_eq!(run(&db, "SELECT * FROM t", 0)?.total, 0);
        assert!(run(&db, "ATTACH ':memory:' AS ext", 0).is_err());
        Ok(())
    }
}
