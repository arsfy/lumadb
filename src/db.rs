use anyhow::{Result, bail, ensure};
use rusqlite::{Batch, Connection, Statement, types::ValueRef};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub fn ident(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}
pub fn literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}
pub fn select(name: &str) -> String {
    format!("SELECT * FROM {};", ident(name))
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Reference {
    pub namespace: String,
    pub table: String,
    pub columns: Vec<(String, String)>,
}
impl Reference {
    pub fn lookup(&self, out: &Output, row: usize, column: usize) -> Option<String> {
        let values = out.rows.get(row)?;
        let mut relevant = false;
        let mut terms = Vec::new();
        for (local, parent) in &self.columns {
            let i = out.cols.iter().position(|c| c.name == *local)?;
            relevant |= i == column;
            // A partially NULL composite key does not identify a parent.
            let value = values.get(i)?.as_deref()?;
            if value.contains('\0')
                || parent.is_empty()
                || matches!(
                    out.cols[i].ty.split('(').next(),
                    Some(
                        "BLOB"
                            | "BINARY"
                            | "VARBINARY"
                            | "BIT"
                            | "LONGBLOB"
                            | "MEDIUMBLOB"
                            | "TINYBLOB"
                    )
                )
            {
                return None;
            }
            terms.push(format!("{} = {}", ident(parent), literal(value)));
        }
        relevant.then(|| {
            format!(
                "SELECT * FROM {}.{} WHERE {} LIMIT 1;",
                ident(&self.namespace),
                ident(&self.table),
                terms.join(" AND ")
            )
        })
    }
}
#[derive(Default, Clone)]
pub struct Schema {
    pub namespaces: std::collections::BTreeMap<String, Arc<crate::server::Namespace>>,
    pub columns: std::collections::HashMap<String, Vec<String>>,
    pub primary_keys: std::collections::HashMap<String, Vec<String>>,
    pub references: std::collections::HashMap<String, Vec<Reference>>,
    pub tables: Vec<String>,
    pub views: Vec<String>,
    pub indexes: Vec<String>,
    pub mysql_indexes: std::collections::HashMap<String, (String, String)>,
    pub ddl: std::collections::HashMap<String, String>,
}

#[derive(Default, Clone, PartialEq, Eq)]
pub struct Page {
    pub index: usize,
    pub size: usize,
    pub sort: Vec<(usize, bool)>,
    pub filters: Vec<crate::Predicate>,
}

#[derive(Clone, Default)]
pub struct Column {
    pub name: String,
    pub ty: String,
    pub pg_oid: u32,
    // Ordered members supplied by a native enum type in the driver catalog.
    // SQLite has no native enum, even if a declared type is named "ENUM".
    pub enum_values: Vec<String>,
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
    pub declared_type: String,
    pub linked: bool,
}
#[derive(Clone, Default, PartialEq, Eq)]
pub struct WriteTarget {
    pub table: String,
    pub rowid: String,
    pub primary: Vec<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Join {
    pub target: WriteTarget,
    pub foreign_key: String,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct RowSource {
    pub dialect: Option<crate::server::Dialect>,
    pub base: WriteTarget,
    pub join: Option<Join>,
    pub fields: Vec<FieldInfo>,
    pub ids: Vec<i64>,
    pub linked_ids: Vec<i64>,
    pub insert: bool,
}

fn write_target(
    db: &Connection,
    requested: &str,
    linked: bool,
) -> Option<(WriteTarget, Vec<FieldInfo>)> {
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
                declared_type: r.get(1)?,
                linked,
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
    let primary = fields
        .iter()
        .filter(|f| f.key)
        .map(|f| f.name.clone())
        .collect();
    Some((
        WriteTarget {
            table,
            rowid: rowid.into(),
            primary,
        },
        fields,
    ))
}

// Only direct projections can be mapped back to rows. For a two-table
// inner join require an equality to a unique INTEGER PRIMARY KEY.
fn row_source(db: &Connection, base: &str, names: &[String]) -> Option<(RowSource, String)> {
    use regex::Regex;
    use std::sync::LazyLock;
    const ID: &str = r#"(?:"(?:[^"]|"")*"|`[^`]+`|[\p{L}_][\p{L}\d_$]*)"#;
    static SELECT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(r"(?is)^select\s+(.+?)\s+from\s+({ID})(.*)$")).unwrap()
    });
    static TAIL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r"(?is)^(?:(?:as\s+)?({ID})\s*)?(?:(?:where\b|order\s+by\b|limit\b).*)?$"
        ))
        .unwrap()
    });
    static JOIN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(r"(?is)^(?:(?:as\s+)?({ID})\s+)?(?:inner\s+)?join\s+({ID})(?:\s+(?:as\s+)?({ID}))?\s+on\s+({ID})\s*\.\s*({ID})\s*=\s*({ID})\s*\.\s*({ID})(.*)$")).unwrap()
    });
    static CLAUSE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?is)^(?:where\b|order\s+by\b|limit\b|$)").unwrap());
    static FORBIDDEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i);|--|/\*|\b(union|except|intersect|distinct|group|having|window|returning|select)\b").unwrap()
    });
    static FIELD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r"(?i)^(?:({ID})\s*\.\s*)?({ID}|\*)(?:\s+as\s+{ID})?$"
        ))
        .unwrap()
    });
    let statement = statement_start(base);
    let select = SELECT.captures(statement)?;
    if FORBIDDEN.is_match(&statement[6..]) {
        return None;
    }
    let decode = |s: &str| {
        s.strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or_else(|| s.trim_matches('`'))
            .replace("\"\"", "\"")
    };
    let requested = decode(&select[2]);
    let tail = select[3].trim();
    let (target, mut fields) = write_target(db, &requested, false)?;
    let mut join = None;
    let mut linked_alias = String::new();
    let alias = if let Some(on) = JOIN.captures(tail) {
        if !CLAUSE.is_match(on[8].trim()) {
            return None;
        }
        let alias = on.get(1).map_or(requested, |a| decode(a.as_str()));
        let other = decode(&on[2]);
        linked_alias = on
            .get(3)
            .map_or_else(|| other.clone(), |a| decode(a.as_str()));
        let (linked, columns) = write_target(db, &other, true)?;
        if target.table == linked.table || alias.eq_ignore_ascii_case(&linked_alias) {
            return None;
        }
        let (left, right) = (decode(&on[4]), decode(&on[6]));
        let (fk, pk) = if left.eq_ignore_ascii_case(&alias)
            && right.eq_ignore_ascii_case(&linked_alias)
        {
            (decode(&on[5]), decode(&on[7]))
        } else if right.eq_ignore_ascii_case(&alias) && left.eq_ignore_ascii_case(&linked_alias) {
            (decode(&on[7]), decode(&on[5]))
        } else {
            return None;
        };
        let key = fields.iter().find(|f| f.name.eq_ignore_ascii_case(&fk))?;
        if !columns
            .iter()
            .any(|f| f.name.eq_ignore_ascii_case(&pk) && f.automatic)
        {
            return None;
        }
        join = Some(Join {
            target: linked,
            foreign_key: key.name.clone(),
        });
        fields.extend(columns);
        alias
    } else if CLAUSE.is_match(tail) {
        requested
    } else {
        decode(TAIL.captures(tail)?.get(1)?.as_str())
    };
    let mut projected = vec![];
    for item in select[1].split(',') {
        let col = FIELD.captures(item.trim())?;
        let prefix = col.get(1).map(|a| decode(a.as_str()));
        let name = decode(&col[2]);
        let all = &col[2] == "*";
        let mut matches = fields.iter().filter(|f| {
            prefix.as_ref().is_none_or(|a| {
                a.eq_ignore_ascii_case(if f.linked { &linked_alias } else { &alias })
            }) && (all || f.name.eq_ignore_ascii_case(&name))
        });
        let first = matches.next()?;
        if !all && matches.next().is_some() {
            return None;
        }
        for f in std::iter::once(first).chain(matches) {
            if projected.contains(f) {
                return None;
            }
            projected.push(f.clone());
        }
    }
    if projected.len() != names.len() {
        return None;
    }
    let required_present = fields.iter().all(|f| {
        f.nullable
            || f.has_default
            || f.automatic
            || f.readonly
            || projected.contains(f)
            || (!f.linked && join.as_ref().is_some_and(|j| f.name == j.foreign_key))
    });
    let insert = required_present
        && if let Some(j) = &join {
            // Only resolve a related row when a single writable text field is
            // projected and the base join key can be filled unambiguously.
            let related = projected
                .iter()
                .filter(|f| f.linked && !f.key)
                .collect::<Vec<_>>();
            matches!(related.as_slice(), [f] if !f.readonly && ["TEXT","CHAR","CLOB"].iter().any(|ty|f.declared_type.to_ascii_uppercase().contains(ty)))
                && fields.iter().any(|f| {
                    !f.linked
                        && f.name == j.foreign_key
                        && !f.readonly
                        && !f.key
                        && f.declared_type.to_ascii_uppercase().contains("INT")
                        && !projected.contains(f)
                })
        } else {
            projected.iter().any(|f| !f.readonly)
        };
    let hidden = join.as_ref().map_or_else(String::new, |j| {
        format!(", {}.{}", ident(&linked_alias), j.target.rowid)
    });
    let rowid = &target.rowid;
    let augmented = format!(
        "SELECT {}, {}.{rowid}{hidden} FROM {}",
        &select[1],
        ident(&alias),
        &statement[select.get(2)?.start()..]
    );
    Some((
        RowSource {
            base: target,
            join,
            fields: projected,
            insert,
            ..Default::default()
        },
        augmented,
    ))
}

pub fn statement_start(mut text: &str) -> &str {
    loop {
        text = text.trim();
        if let Some(rest) = text.strip_prefix("--") {
            text = rest.split_once('\n').map_or("", |(_, tail)| tail);
        } else if let Some(rest) = text.strip_prefix("/*") {
            text = rest.split_once("*/").map_or("", |(_, tail)| tail);
        } else {
            return text;
        }
    }
}
pub type Row = Vec<Option<String>>;
pub struct BatchFailure {
    pub completed: Vec<Output>,
    cause: anyhow::Error,
}
impl std::fmt::Display for BatchFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.cause)
    }
}
impl std::fmt::Debug for BatchFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}
impl std::error::Error for BatchFailure {}
pub fn batch_error(cause: anyhow::Error, completed: Vec<Output>) -> anyhow::Error {
    if completed.is_empty() {
        cause
    } else {
        BatchFailure { completed, cause }.into()
    }
}
#[derive(Clone, Default)]
pub struct Output {
    pub previous: Vec<Output>,
    // Only row editing and paging metadata. The designer owns the table definition.
    pub grid_metadata: Option<Arc<crate::server::GridMetadata>>,
    // Statements with RETURNING can write data. Refine their results without replaying SQL.
    pub local_rows: Option<Vec<Row>>,
    pub explain: bool,
    pub cols: Vec<Column>,
    pub rows: Vec<Row>,
    pub total: usize,
    pub page: Page,
    pub source: String,
    pub executed: String,
    pub info: String,
    pub elapsed: f64,
    pub editable: Option<RowSource>,
}

// A numeric alias carries no scale. Only a declared fixed-point type does.
fn decimal_scale(ty: &str) -> Option<usize> {
    let (base, args) = ty.trim().strip_suffix(')')?.split_once('(')?;
    if !matches!(
        base.trim().to_ascii_uppercase().as_str(),
        "DECIMAL" | "NUMERIC"
    ) {
        return None;
    }
    let (precision, scale) = args.split_once(',')?;
    let precision = precision.trim().parse::<usize>().ok()?;
    let scale = scale.trim().parse::<usize>().ok()?;
    (scale > 0 && scale <= precision.min(100)).then_some(scale)
}

impl Output {
    #[cfg(test)]
    pub fn key(&self) -> Option<usize> {
        self.cols.iter().position(|c| c.key)
    }
    pub fn visible(&self, r: usize, c: usize) -> String {
        self.display_value(&self.rows[r], c)
    }
    fn display_value(&self, row: &Row, c: usize) -> String {
        let Some(v) = &row[c] else {
            return "NULL".into();
        };
        if self.cols[c].pg_oid == 16 {
            match v.as_str() {
                "t" => return "true".into(),
                "f" => return "false".into(),
                _ => {}
            }
        }
        if let Some(scale) = decimal_scale(&self.cols[c].ty)
            && let Ok(n) = v.parse::<f64>()
            && n.is_finite()
        {
            // SQLite doesn't enforce scale. Keep extra digits instead of rounding them away.
            let digits = v.split_once('.').map_or(0, |(_, frac)| frac.len());
            if digits < scale && !v.contains(['e', 'E']) {
                return format!(
                    "{v}{}{}",
                    if digits == 0 { "." } else { "" },
                    "0".repeat(scale - digits)
                );
            }
        }
        v.clone()
    }

    pub fn refine(&mut self, page: Page) {
        if self.cols.is_empty() || !self.source.is_empty() {
            return;
        }
        if self.local_rows.is_none() {
            self.local_rows = Some(std::mem::take(&mut self.rows));
        }
        let source = self.local_rows.as_ref().unwrap();
        let mut chosen = source
            .iter()
            .filter(|row| {
                page.filters.is_empty()
                    || page.filter_groups().any(|group| {
                        group.iter().all(|f| {
                            (0..self.cols.len()).any(|j| {
                                f.field.is_none_or(|i| i == j)
                                    && f.matches(
                                        row[j]
                                            .as_ref()
                                            .map(|_| self.display_value(row, j))
                                            .as_deref(),
                                    )
                            })
                        })
                    })
            })
            .collect::<Vec<_>>();
        // Stable sorts, least significant key first.
        for &(i, desc) in page.sort.iter().rev() {
            let ty = self.cols[i].ty.split('(').next().unwrap_or_default();
            let integer = matches!(ty, "SMALLINT" | "INTEGER" | "INT" | "BIGINT");
            let numeric = integer
                || matches!(
                    ty,
                    "REAL" | "NUMERIC" | "DECIMAL" | "FLOAT" | "DOUBLE" | "DOUBLE PRECISION"
                );
            chosen.sort_by(|a, b| {
                if integer
                    && let (Some(l), Some(r)) = (&a[i], &b[i])
                    && let (Ok(l), Ok(r)) = (l.parse::<i128>(), r.parse::<i128>())
                {
                    return if desc { r.cmp(&l) } else { l.cmp(&r) };
                }
                let value =
                    |v: &Option<String>| numeric.then(|| v.as_ref()?.parse::<f64>().ok()).flatten();
                let cmp = match (value(&a[i]), value(&b[i])) {
                    (Some(l), Some(r)) => l.total_cmp(&r),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    _ => a[i].cmp(&b[i]),
                };
                if desc { cmp.reverse() } else { cmp }
            });
        }
        self.total = chosen.len();
        let mut page = page;
        page.size = page.size.max(1);
        page.index = page.index.min(self.total.saturating_sub(1) / page.size);
        self.rows = chosen
            .into_iter()
            .skip(page.index * page.size)
            .take(page.size)
            .cloned()
            .collect();
        self.page = page;
    }
    fn json_object(
        &self,
        r: usize,
        cols: impl Iterator<Item = usize>,
    ) -> serde_json::Map<String, serde_json::Value> {
        let mut object = serde_json::Map::new();
        for i in cols {
            let col = &self.cols[i];
            let ty = col.ty.split('(').next().unwrap_or_default();
            let value = match &self.rows[r][i] {
                Some(v)
                    if matches!(
                        ty,
                        "INTEGER" | "REAL" | "NUMERIC" | "DECIMAL" | "INT" | "FLOAT" | "DOUBLE"
                    ) =>
                {
                    v.parse::<serde_json::Number>()
                        .map(serde_json::Value::Number)
                        .unwrap_or_else(|_| v.clone().into())
                }
                Some(v) => v.clone().into(),
                None => serde_json::Value::Null,
            };
            let mut key = col.name.clone();
            let mut suffix = 2;
            while object.contains_key(&key) {
                key = format!("{}_{suffix}", col.name);
                suffix += 1;
            }
            object.insert(key, value);
        }
        object
    }
    pub fn row_json(&self, r: usize) -> String {
        serde_json::to_string_pretty(&self.json_object(r, 0..self.cols.len()))
            .expect("JSON values are serializable")
    }
    pub fn export(&self, json: bool, cols: &[usize]) -> Result<Vec<u8>> {
        if json {
            let objects = (0..self.rows.len())
                .map(|r| self.json_object(r, cols.iter().copied()))
                .collect::<Vec<_>>();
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

#[cfg(test)]
pub fn open(count: usize, analytics: bool) -> Result<Connection> {
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    let db = Connection::open_in_memory()?;
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA temp_store=MEMORY;")?;
    if count > 0 {
        crate::fixtures::populate(&db, count, analytics)?;
    }
    // Keep test SQL isolated from the host filesystem.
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
    // Broken views must not prevent the rest of the database from opening.
    let mut columns =
        db.prepare("SELECT name,pk FROM pragma_table_xinfo(?1,?2) WHERE hidden<>1 ORDER BY cid")?;
    for name in out.tables.iter().chain(&out.views) {
        if let Ok(rows) = columns.query_map([name.as_str(), "main"], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, usize>(1)?))
        }) {
            let mut keys = Vec::new();
            let fields = rows
                .flatten()
                .map(|(field, pos)| {
                    if pos > 0 {
                        keys.push((pos, field.clone()));
                    }
                    field
                })
                .collect();
            if !keys.is_empty() {
                keys.sort_by_key(|(pos, _)| *pos);
                out.primary_keys
                    .insert(name.clone(), keys.into_iter().map(|(_, n)| n).collect());
            }
            out.columns.insert(name.clone(), fields);
        }
    }
    // Attached databases share the connection. Read their metadata as part
    // of catalog refresh, never from the input event handler.
    let mut databases = db.prepare("SELECT name FROM pragma_database_list WHERE name!='main'")?;
    for name in databases.query_map([], |r| r.get::<_, String>(0))? {
        let ns = name?;
        let mut schema = Schema::default();
        let mut objects=db.prepare(&format!("SELECT name,type FROM {}.sqlite_schema WHERE type IN ('table','view') AND name NOT GLOB 'sqlite_*' ORDER BY name",ident(&ns)))?;
        for object in
            objects.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        {
            let (table, kind) = object?;
            if let Ok(rows) = columns.query_map([&table, &ns], |r| r.get(0)) {
                schema
                    .columns
                    .insert(table.clone(), rows.flatten().collect());
            }
            if kind == "view" {
                schema.views.push(table)
            } else {
                schema.tables.push(table)
            }
        }
        out.namespaces
            .insert(ns, Arc::new(crate::server::Namespace::ready(schema)));
    }
    // Load SQLite links once per catalog. An omitted target column denotes
    // the corresponding primary-key column in the parent table.
    let mut links = db.prepare(
        r#"SELECT m.name,f.id,f."table",f."from",
        coalesce(f."to",(SELECT name FROM pragma_table_info(f."table") WHERE pk=f.seq+1),'')
        FROM sqlite_schema m JOIN pragma_foreign_key_list(m.name) f
        WHERE m.type='table' ORDER BY m.name,f.id,f.seq"#,
    )?;
    let mut rows = links.query([])?;
    let mut previous = None;
    while let Some(r) = rows.next()? {
        let key = (r.get::<_, String>(0)?, r.get::<_, i64>(1)?);
        let refs = out.references.entry(key.0.clone()).or_default();
        if previous.as_ref() != Some(&key) {
            refs.push(Reference {
                namespace: "main".into(),
                table: r.get(2)?,
                columns: vec![],
            });
            previous = Some(key);
        }
        refs.last_mut()
            .unwrap()
            .columns
            .push((r.get(3)?, r.get(4)?));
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
            ..Default::default()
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
    let labels = db
        .prepare(base)?
        .column_names()
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>();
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
    if !page.filters.is_empty() {
        let stmt = db.prepare(base)?;
        let columns = stmt.columns();
        let expressions: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let id = ident(n);
                if let Some(scale) = columns[i].decl_type().and_then(decimal_scale) {
                    let formatted = format!("printf('%.{scale}f',{id})");
                    format!("CASE WHEN typeof({id}) IN ('integer','real') AND CAST({formatted} AS NUMERIC)={id} THEN {formatted} ELSE {id} END")
                } else {
                    id
                }
            }).collect();
        source.push_str(&page.where_sql(&expressions, None)?);
    }
    let total: usize = db.query_row(&format!("SELECT COUNT(*){source}"), [], |row| row.get(0))?;
    if !page.sort.is_empty() {
        ensure!(
            page.sort.iter().all(|(i, _)| *i < names.len()),
            "Sort field no longer exists"
        );
        source.push_str(&format!(" ORDER BY {}", page.order_terms().join(", ")));
    }
    page.size = page.size.max(1);
    page.index = page.index.min(total.saturating_sub(1) / page.size);
    // Preserve the original projection unless paging requires a subquery.
    // SQLite itself determines whether an outer LIMIT is already present.
    let suffix = format!("LIMIT {} OFFSET {};", page.size, page.size * page.index);
    let direct = |s: &str| format!("{s}{}{suffix}", if s.contains("--") { "\n" } else { " " });
    let plain =
        page.filters.is_empty() && page.sort.is_empty() && db.prepare(&direct(base)).is_ok();
    let executed = if plain {
        direct(plan.as_ref().map_or(base, |(_, stmt)| stmt))
    } else {
        format!("SELECT *{source} {suffix}")
    };
    let mut out = read(&mut db.prepare(&executed)?, page.size)?;
    if let Some((mut edit, _)) = plan {
        let joined = edit.join.is_some();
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
    // SQLite disambiguates duplicate labels in nested queries. Those names
    // are needed for predicates only, never for display or export.
    for (col, label) in out.cols.iter_mut().zip(labels) {
        col.name = label;
    }
    out.executed = if plain {
        direct(base)
    } else {
        format!("SELECT *{from}{} {suffix}", &source[prefix..])
    };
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
    let mut outputs = vec![];
    let result = (|| {
        // Explain must never execute the rest of a pasted script.
        if statement_start(sql)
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
        // Snapshot intermediate SELECTs before later statements can change the
        // table. The final projection keeps normal paging and editable keys.
        let statements = crate::sql::statements(sql, crate::sql::Dialect::Lite).len();
        let mut bytes = 0usize;
        for (index, stmt) in Batch::new(db, sql).enumerate() {
            let batch = index + 1 < statements;
            let statement_start_time = Instant::now();
            let mut affected = 0;
            let mut stmt = stmt?;
            let text = stmt.expanded_sql().unwrap_or_default();
            let head = statement_start(&text);
            let word = head
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_uppercase();
            let mut out = if !batch
                && stmt.readonly()
                && matches!(word.as_str(), "SELECT" | "WITH" | "VALUES")
                && stmt.column_count() > 0
            {
                paged(db, &text, page.clone())?
            } else {
                let changes = db.total_changes();
                let mut out = read(&mut stmt, if batch { 100_000 } else { 10000 })?;
                out.page = page.clone();
                if page.size > 0 && out.rows.len() > page.size {
                    out.refine(page.clone());
                }
                affected = db.total_changes() - changes;
                out.explain = word == "EXPLAIN";
                out.executed = text;
                out
            };
            out.info = format!(
                "{} rows returned · {affected} rows affected",
                out.rows.len()
            );
            out.elapsed = statement_start_time.elapsed().as_secs_f64() * 1000.;
            bytes += out
                .local_rows
                .as_ref()
                .unwrap_or(&out.rows)
                .iter()
                .flatten()
                .map(|v| std::mem::size_of::<Option<String>>() + v.as_ref().map_or(0, String::len))
                .sum::<usize>();
            ensure!(
                bytes <= 64 * 1024 * 1024,
                "Combined results exceed 64 MB. Reduce the page size."
            );
            outputs.push(out);
        }
        let mut out = outputs
            .pop()
            .ok_or_else(|| anyhow::anyhow!("Enter SQL to run"))?;
        out.previous = std::mem::take(&mut outputs);
        Ok(out)
    })();
    db.progress_handler(0, None::<fn() -> bool>);
    result.map_err(|e| batch_error(e, outputs))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DumpMode {
    Full,
    Schema,
    Data,
}
/// Restore table contents before triggers so inserts do not fire them twice.
pub fn dump_tables(db: &Connection, tables: Option<&[String]>, mode: DumpMode) -> Result<String> {
    let mut schema=db.prepare("SELECT type,name,sql,tbl_name FROM sqlite_schema
        WHERE sql IS NOT NULL AND name NOT GLOB 'sqlite_*'
        ORDER BY CASE type WHEN 'table' THEN 0 WHEN 'index' THEN 1 WHEN 'view' THEN 2 ELSE 3 END, name")?;
    let mut rows = schema.query([])?;
    let mut script = String::from("SAVEPOINT restore;\nPRAGMA defer_foreign_keys=ON;\n");
    while let Some(row) = rows.next()? {
        let kind: String = row.get(0)?;
        let name: String = row.get(1)?;
        let ddl: String = row.get(2)?;
        let owner: String = row.get(3)?;
        if tables.is_some_and(|names| !names.contains(&owner)) {
            continue;
        }
        if mode != DumpMode::Data {
            script.push_str(&format!("{ddl};\n"));
        }
        if kind != "table" || mode == DumpMode::Schema {
            continue;
        }
        let names = writable_columns(db, &name)?;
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

pub fn all_rows(db: &Connection, name: &str) -> Result<Output> {
    execute(
        db,
        &select(name),
        Page {
            size: i64::MAX as usize,
            ..Default::default()
        },
        Default::default(),
    )
}
pub fn writable_columns(db: &Connection, name: &str) -> Result<Vec<String>> {
    Ok(db
        .prepare("SELECT name FROM pragma_table_xinfo(?) WHERE hidden=0")?
        .query_map([name], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}
pub fn csv_script(name: &str, bytes: &[u8]) -> Result<String> {
    import_csv(name, bytes, None)
}
pub fn import_csv(name: &str, bytes: &[u8], append: Option<&[String]>) -> Result<String> {
    let mut csv = csv::Reader::from_reader(bytes);
    let header = csv.headers()?.iter().map(ident).collect::<Vec<_>>();
    if header.is_empty() {
        bail!("CSV header missing")
    }
    let mut script = if let Some(columns) = append {
        for field in csv.headers()? {
            ensure!(
                columns.iter().any(|c| c.eq_ignore_ascii_case(field)),
                "Unknown target column: {field}"
            );
        }
        String::new()
    } else {
        format!(
            "CREATE TABLE {} ({} TEXT);\n",
            ident(name),
            header.join(" TEXT, ")
        )
    };
    for row in csv.records() {
        let values = row?.iter().map(literal).collect::<Vec<_>>();
        script.push_str(&format!(
            "INSERT INTO {} ({}) VALUES ({});\n",
            ident(name),
            header.join(", "),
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
    fn leading_sql_comments_preserve_paging_and_explain_guard() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch("CREATE TABLE t(n INTEGER); INSERT INTO t VALUES (1),(2);")?;
        let out = run(&db, "/* 备注 */\n-- test\nSELECT * FROM t;", 0)?;
        assert!(!out.source.is_empty());
        assert!(out.editable.is_some());
        assert!(run(&db, "/* comment */ EXPLAIN SELECT 1; DELETE FROM t;", 0).is_err());
        assert_eq!(run(&db, "SELECT * FROM t;", 0)?.total, 2);
        Ok(())
    }
    #[test]
    fn decimal_scale_follows_the_declaration_not_the_label() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE samples (a DECIMAL(10,3), b VARCHAR(20), c NUMERIC(8,2));
        INSERT INTO samples VALUES (2.5,'001.20',3.14159);",
        )?;
        let sql =
            "SELECT a AS reading, b AS price, c AS total, 4.5 AS cost, 12 AS amount FROM samples";
        let out = run(&db, sql, 0)?;
        assert_eq!(
            (0..5).map(|i| out.visible(0, i)).collect::<Vec<_>>(),
            ["2.500", "001.20", "3.14159", "4.5", "12"]
        );
        for (i, term) in [(0, "2.500"), (1, "001.20"), (2, "3.14159")] {
            let filtered = execute(
                &db,
                sql,
                Page {
                    filters: vec![crate::Predicate::new(Some(i), crate::Op::Contains, term)],
                    size: 10,
                    ..Default::default()
                },
                Default::default(),
            )?;
            assert_eq!(filtered.rows, out.rows);
        }
        Ok(())
    }
    #[test]
    fn filter_uses_display_values_and_preserves_duplicate_labels() -> Result<()> {
        let db = Connection::open_in_memory()?;
        let query = "SELECT 12.5 AS amount, NULL AS amount UNION ALL SELECT 11.1, 22.2;";
        for (field, filter) in [(0, "12.5"), (1, "NULL")] {
            let out = execute(
                &db,
                query,
                Page {
                    size: 10,
                    filters: vec![crate::Predicate::new(
                        Some(field),
                        crate::Op::Contains,
                        filter,
                    )],
                    ..Default::default()
                },
                Default::default(),
            )?;
            assert_eq!(out.total, 1);
            assert_eq!(out.visible(0, field), filter);
            assert_eq!(out.cols[0].name, out.cols[1].name);
            assert_eq!(run(&db, &out.executed, 0)?.rows, out.rows);
        }
        Ok(())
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
        let out = run(&db, crate::fixtures::RECENT, 0)?;
        assert_eq!(out.total, 2193);
        assert_eq!(out.visible(0, 1), "Olivia Martin");
        assert_eq!(out.visible(1, 5), "2025-06-18 14:21:13");
        assert_eq!(out.key(), Some(0));
        assert_eq!(run(&db, &out.source, 2)?.rows.len(), 193);
        Ok(())
    }
    #[test]
    fn split_dump_restores_only_selected_tables() -> Result<()> {
        let db = open(4, false)?;
        let names = ["orders".into(), "customers".into()];
        let schema = dump_tables(&db, Some(&names), DumpMode::Schema)?;
        let data = dump_tables(&db, Some(&names), DumpMode::Data)?;
        assert!(!schema.contains("INSERT INTO") && !data.contains("CREATE TABLE"));
        let restored = Connection::open_in_memory()?;
        restored.execute_batch(&schema)?;
        assert_eq!(catalog(&restored)?.tables, ["customers", "orders"]);
        assert_eq!(all_rows(&restored, "orders")?.total, 0);
        restored.execute_batch(&data)?;
        assert_eq!(all_rows(&restored, "orders")?.total, 4);
        Ok(())
    }
    #[test]
    fn restore_and_transfer() -> Result<()> {
        let db = open(256, false)?;
        let script = csv_script("new list", b"title,note\nO'Neil,\"one, two\"\n")?;
        db.execute_batch(&script)?;
        let restored = open(0, false)?;
        restored.execute_batch(&dump_tables(&db, None, DumpMode::Full)?)?;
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
    fn batch_intermediate_pages_survive_later_changes() -> Result<()> {
        let db = open(0, false)?;
        let mut results = execute(
            &db,
            "CREATE TABLE x(n INTEGER); INSERT INTO x VALUES(1),(2); SELECT n FROM x ORDER BY n; DELETE FROM x; SELECT n FROM x",
            Page {
                size: 1,
                ..Default::default()
            },
            Arc::default(),
        )?;
        assert_eq!(results.total, 0);
        let first = &mut results.previous[2];
        assert!(first.source.is_empty());
        first.refine(Page {
            size: 1,
            index: 1,
            ..Default::default()
        });
        assert_eq!(first.visible(0, 0), "2");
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
