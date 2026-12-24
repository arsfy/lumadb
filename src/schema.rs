use super::*;
use anyhow::{Context as _, Result, ensure};
use regex::Regex;
use rusqlite::Connection;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Ord, PartialOrd, PartialEq, Eq, Debug)]
pub enum Prop {
    Name,
    Type,
    Length,
    Decimals,
    Comment,
    Mode,
    DefaultValue,
    Collation,
    Generated,
    Expression,
    Columns,
    Order,
    Method,
    References,
    RefColumns,
    OnUpdate,
    OnDelete,
    Timing,
    Event,
    Condition,
    Body,
}
use Prop::Columns;
use Prop::*;

// Positions follow Columns so renaming a column keeps its direction.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub enum IndexOrder {
    #[default]
    Asc,
    Desc,
    Mixed(Vec<bool>),
}
impl IndexOrder {
    pub fn set_uniform(&mut self, direction: &str) {
        match direction {
            "ASC" => *self = Self::Asc,
            "DESC" => *self = Self::Desc,
            _ => {}
        }
    }
    pub fn from_descending(keys: Vec<bool>) -> Self {
        if !keys.contains(&true) {
            Self::Asc
        } else if !keys.contains(&false) {
            Self::Desc
        } else {
            Self::Mixed(keys)
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            Self::Asc => "ASC",
            Self::Desc => "DESC",
            Self::Mixed(_) => "Mixed",
        }
    }
    pub fn descending(&self, position: usize) -> bool {
        match self {
            Self::Asc => false,
            Self::Desc => true,
            Self::Mixed(keys) => keys.get(position).copied().unwrap_or(false),
        }
    }
    pub fn sql(&self, position: usize) -> &'static str {
        if self.descending(position) {
            "DESC"
        } else {
            "ASC"
        }
    }
}
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Item<T> {
    pub fields: BTreeMap<Prop, T>,
    pub order: IndexOrder,
    pub original: String,
    pub key: usize,
    pub required: bool,
    pub auto: bool,
    pub raw: String,
    pub members: Vec<String>,
}
pub type Record = Item<String>;
pub const COL: usize = 0;
pub const IDX: usize = 1;
pub const FK: usize = 2;
pub const UNIQUE: usize = 3;
pub const TRIGGER: usize = 4;
pub const PREVIEW: usize = 5;
#[derive(Default, Clone, PartialEq, Eq)]
pub struct Model {
    pub dialect: Option<crate::server::Dialect>,
    pub mysql_engine: String,
    pub primary_name: String,
    pub references: Vec<crate::db::Reference>,
    pub name: String,
    pub rows: [Vec<Record>; 5],
    pub reason: String,
    pub ddl: String,
}
impl<T> Item<T> {
    pub fn map<U>(&self, mut f: impl FnMut(Prop, &T) -> U) -> Item<U> {
        Item {
            fields: self.fields.iter().map(|(&k, v)| (k, f(k, v))).collect(),
            order: self.order.clone(),
            original: self.original.clone(),
            key: self.key,
            required: self.required,
            auto: self.auto,
            raw: self.raw.clone(),
            members: self.members.clone(),
        }
    }
}
impl Record {
    pub fn val(&self, k: Prop) -> &str {
        if k == Order {
            return self.order.label();
        }
        self.fields.get(&k).map_or("", String::as_str)
    }
    pub fn new(section: usize, name: &str) -> Self {
        let mut fields = BTreeMap::from([(Name, name.to_string())]);
        let props: &[_] = match section {
            COL => &[
                (Type, "TEXT"),
                (Length, ""),
                (Decimals, ""),
                (Comment, ""),
                (Mode, "None"),
                (DefaultValue, ""),
                (Collation, "BINARY"),
                (Generated, "None"),
                (Expression, ""),
            ],
            IDX | UNIQUE => &[(Columns, ""), (Method, "BTREE")],
            FK => &[
                (Columns, ""),
                (References, ""),
                (RefColumns, ""),
                (OnUpdate, "NO ACTION"),
                (OnDelete, "NO ACTION"),
            ],
            _ => &[
                (Timing, "AFTER"),
                (Event, "INSERT"),
                (Condition, ""),
                (Body, "SELECT 1;"),
            ],
        };
        fields.extend(props.iter().map(|&(k, v)| (k, v.to_string())));
        Self {
            fields,
            ..Default::default()
        }
    }
    pub fn put(&mut self, k: Prop, v: impl Into<String>) {
        if k == Order {
            self.order.set_uniform(&v.into());
        } else {
            self.fields.insert(k, v.into());
        }
    }
}
fn names(list: &str) -> Vec<&str> {
    list.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}
fn quoted(list: &[&str]) -> String {
    list.iter().map(|n| ident(n)).collect::<Vec<_>>().join(", ")
}
impl Model {
    pub fn index_methods(&self, unique: bool) -> &'static [&'static str] {
        use crate::server::Dialect::*;
        match self.dialect {
            Some(Postgres) if !unique => &["BTREE", "HASH", "GIN", "GIST", "SPGIST", "BRIN"],
            Some(MySql) => match self.mysql_engine.as_str() {
                "MEMORY" | "HEAP" => &["BTREE", "HASH"],
                "NDB" | "NDBCLUSTER" if unique => &["BTREE", "HASH"],
                "" | "INNODB" | "MYISAM" if !unique => &["BTREE", "FULLTEXT", "SPATIAL"],
                _ => &["BTREE"],
            },
            _ => &["BTREE"],
        }
    }

    pub fn blank() -> Self {
        let mut m = Self::default();
        let mut id = Record::new(COL, "id");
        id.put(Type, "INTEGER");
        id.key = 1;
        id.required = true;
        m.rows[COL] = vec![id, Record::new(COL, "name")];
        m
    }
    pub fn read(db: &Connection, name: &str) -> Result<Self> {
        let ddl: String = db.query_row(
            "SELECT sql FROM sqlite_schema WHERE type IN ('view','table') AND name=?1",
            [name],
            |r| r.get(0),
        )?;
        let mut m = Self {
            name: name.into(),
            ddl: ddl.clone(),
            ..Default::default()
        };
        let unsupported = Regex::new(
            r"(?i)\b(CHECK|STRICT|WITHOUT\s+ROWID|CREATE\s+VIEW|CREATE\s+VIRTUAL|ON\s+CONFLICT|DEFERRABLE|UNIQUE|MATCH)\b|PRIMARY\s+KEY\s+DESC",
        )?;
        if unsupported.is_match(&ddl) {
            m.reason = "Read only · Edit complex constraints or views in a query tab".into();
        }
        let parts = definitions(&ddl);
        let ty = Regex::new(r"^([^()]+?)(?:\(\s*(\d+)\s*(?:,\s*(\d+)\s*)?\))?$")?;
        let comment = Regex::new(r"/\* @comment:(.*?) \*/")?;
        let collate = Regex::new(r"(?i)\bCOLLATE\s+(\w+)")?;
        let computed = Regex::new(r"(?i)\bAS\s*\((.*)\)\s+(?:STORED|VIRTUAL)")?;
        let mut stmt = db.prepare(
            "SELECT name,type,\"notnull\",dflt_value,pk,hidden FROM pragma_table_xinfo(?1)",
        )?;
        let mut rows = stmt.query([name])?;
        while let Some(r) = rows.next()? {
            let n: String = r.get(0)?;
            let mut c = Record::new(COL, &n);
            c.original = n;
            let spec = parts.get(m.rows[COL].len()).copied().unwrap_or_default();
            let datatype: String = r.get(1)?;
            if let Some(caps) = ty.captures(&datatype) {
                for (i, k) in [(1, Type), (2, Length), (3, Decimals)] {
                    if let Some(v) = caps.get(i) {
                        c.put(k, v.as_str().to_ascii_uppercase());
                    }
                }
            } else {
                c.put(Type, datatype);
                m.reason = "Read only · Unsupported column type".into();
            }
            c.key = r.get(4)?;
            c.required = c.key > 0 || r.get::<_, bool>(2)?;
            c.auto = c.key > 0 && spec.to_uppercase().contains("AUTOINCREMENT");
            if let Some(v) = comment.captures(spec) {
                c.put(Comment, &v[1]);
            }
            if let Some(v) = collate.captures(spec) {
                c.put(Collation, v[1].to_uppercase());
            }
            if r.get::<_, usize>(5)? > 0 {
                if let Some(v) = computed.captures(spec) {
                    c.put(Expression, &v[1]);
                    c.put(
                        Generated,
                        if r.get::<_, usize>(5)? == 2 {
                            "Virtual"
                        } else {
                            "Stored"
                        },
                    );
                } else {
                    m.reason = "Read only · Unsupported generated expression".into();
                }
            }
            if let Some(v) = r.get::<_, Option<String>>(3)? {
                if v.eq_ignore_ascii_case("null") {
                    c.put(Mode, "NULL");
                } else if v.starts_with('\'') && v.ends_with('\'') && v.len() >= 2 {
                    c.put(Mode, "Value");
                    c.put(DefaultValue, v[1..v.len() - 1].replace("''", "'"));
                } else {
                    c.put(Mode, "Expression");
                    c.put(DefaultValue, v);
                }
            }
            m.rows[COL].push(c);
        }
        let mut stmt=db.prepare("SELECT name,\"unique\",partial FROM pragma_index_list(?1) WHERE origin!='pk' ORDER BY name")?;
        let mut indexes = stmt.query([name])?;
        while let Some(r) = indexes.next()? {
            let n: String = r.get(0)?;
            let section = if r.get::<_, bool>(1)? { UNIQUE } else { IDX };
            let mut c = Record::new(section, &n);
            c.raw = db.query_row(
                "SELECT coalesce(sql,'') FROM sqlite_schema WHERE type='index' AND name=?1",
                [&n],
                |r| r.get(0),
            )?;
            let mut keys = vec![];
            let mut descending = vec![];
            for entry in db
                .prepare("SELECT name,desc FROM pragma_index_xinfo(?1) WHERE key=1 ORDER BY seqno")?
                .query_map([n], |r| {
                    Ok((r.get::<_, Option<String>>(0)?, r.get::<_, bool>(1)?))
                })?
            {
                let (field, desc) = entry?;
                keys.push(field.unwrap_or_default());
                descending.push(desc);
            }
            c.order = IndexOrder::from_descending(descending);
            c.put(Columns, keys.join(", "));
            m.rows[section].push(c);
        }
        let mut stmt=db.prepare("SELECT id,\"table\",group_concat(\"from\",', '),group_concat(\"to\",', '),on_update,on_delete FROM (SELECT * FROM pragma_foreign_key_list(?1) ORDER BY id,seq) GROUP BY id ORDER BY id DESC")?;
        let mut fks = stmt.query([name])?;
        let fk_name = Regex::new(r#"(?i)CONSTRAINT\s+"([^"]+)"\s+FOREIGN"#)?;
        let mut fk_names = fk_name.captures_iter(&ddl);
        while let Some(r) = fks.next()? {
            let mut c = Record::new(
                FK,
                &fk_names
                    .next()
                    .map_or_else(|| format!("fk_{}", m.rows[FK].len() + 1), |v| v[1].into()),
            );
            for (i, k) in [References, Columns, RefColumns, OnUpdate, OnDelete]
                .into_iter()
                .enumerate()
            {
                c.put(k, r.get::<_, Option<String>>(i + 1)?.unwrap_or_default());
            }
            m.rows[FK].push(c);
        }
        let re = Regex::new(
            r"(?is)\s(BEFORE|AFTER)\s+(INSERT|UPDATE|DELETE)\s+ON\s+\S+(?:\s+WHEN\s+(.+?))?\s+BEGIN\s+(.*)\s+END\s*;?$",
        )?;
        for entry in db
            .prepare("SELECT name,sql FROM sqlite_schema WHERE type='trigger' AND tbl_name=?1")?
            .query_map([name], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
        {
            let (n, sql) = entry?;
            let mut c = Record::new(TRIGGER, &n);
            if let Some(v) = re.captures(&sql) {
                c.put(Timing, &v[1]);
                c.put(Event, &v[2]);
                if let Some(when) = v.get(3) {
                    c.put(Condition, when.as_str().trim());
                }
                c.put(Body, v[4].trim());
            } else {
                c.put(Body, &sql);
                m.reason = "Read only · Complex trigger".into();
            }
            c.raw = sql;
            m.rows[TRIGGER].push(c);
        }
        Ok(m)
    }
    pub fn keys(&self) -> Vec<&str> {
        let mut keys: Vec<_> = self.rows[COL].iter().filter(|r| r.key != 0).collect();
        keys.sort_by_key(|r| r.key);
        keys.into_iter().map(|r| r.val(Name)).collect()
    }
    fn column_sql(c: &Record, single_key: bool) -> Result<String> {
        let v = |k| c.val(k);
        ensure!(
            !v(Type).is_empty()
                && v(Type)
                    .chars()
                    .all(|x| x.is_ascii_alphanumeric() || x == ' '),
            "Choose a column type"
        );
        let mut s = format!("{} {}", ident(v(Name)), v(Type));
        if !v(Length).is_empty() {
            let len = v(Length).parse::<usize>().context("Enter a valid length")?;
            ensure!(len > 0, "Length must be positive");
            s.push_str(&format!("({len}"));
            if !v(Decimals).is_empty() {
                let scale = v(Decimals)
                    .parse::<usize>()
                    .context("Enter valid decimals")?;
                ensure!(scale <= len, "Decimals exceed length");
                s.push_str(&format!(",{scale}"));
            }
            s.push(')');
        } else {
            ensure!(v(Decimals).is_empty(), "Enter a length first");
        }
        if c.key != 0 && single_key {
            s.push_str(" PRIMARY KEY");
            if c.auto {
                s.push_str(" AUTOINCREMENT");
            }
        }
        if c.required && !(c.key > 0 && single_key && v(Type) == "INTEGER") {
            s.push_str(" NOT NULL");
        }
        if v(Collation) != "BINARY" {
            s.push_str(&format!(" COLLATE {}", v(Collation)));
        }
        if v(Generated) != "None" {
            ensure!(!v(Expression).is_empty(), "Enter a generation expression");
            s.push_str(&format!(
                " GENERATED ALWAYS AS ({}) {}",
                v(Expression),
                v(Generated).to_uppercase()
            ));
        } else {
            match v(Mode) {
                "NULL" => s.push_str(" DEFAULT NULL"),
                "Expression" => {
                    ensure!(!v(DefaultValue).is_empty(), "Enter a default expression");
                    s.push_str(&format!(" DEFAULT ({})", v(DefaultValue)));
                }
                "Value" => s.push_str(&format!(" DEFAULT {}", literal(v(DefaultValue)))),
                _ if !v(DefaultValue).is_empty() => {
                    s.push_str(&format!(" DEFAULT {}", literal(v(DefaultValue))))
                }
                _ => {}
            }
        }
        if !v(Comment).is_empty() {
            ensure!(!v(Comment).contains("*/"), "Invalid comment");
            s.push_str(&format!(" /* @comment:{} */", v(Comment)));
        }
        Ok(s)
    }
    fn table_sql(&self, table: &str) -> Result<String> {
        let keys = self.keys();
        let mut defs = self.rows[COL]
            .iter()
            .map(|c| Self::column_sql(c, keys.len() == 1))
            .collect::<Result<Vec<_>>>()?;
        if keys.len() > 1 {
            defs.push(format!("PRIMARY KEY ({})", quoted(&keys)));
        }
        for c in &self.rows[FK] {
            let v = |k| c.val(k);
            let local = names(v(Columns));
            let refs = names(v(RefColumns));
            ensure!(
                !local.is_empty()
                    && !v(References).is_empty()
                    && (refs.is_empty() || refs.len() == local.len()),
                "Choose matching foreign key columns"
            );
            let suffix = if refs.is_empty() {
                String::new()
            } else {
                format!(" ({})", quoted(&refs))
            };
            defs.push(format!(
                "CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {}{} ON UPDATE {} ON DELETE {}",
                ident(v(Name)),
                quoted(&local),
                ident(v(References)),
                suffix,
                v(OnUpdate),
                v(OnDelete)
            ));
        }
        Ok(format!(
            "CREATE TABLE {table} (\n    {}\n);",
            defs.join(",\n    ")
        ))
    }

    fn validate(&self) -> Result<()> {
        ensure!(!self.name.is_empty(), "Enter a table name");
        ensure!(
            self.rows[COL].iter().any(|c| c.val(Generated) == "None"),
            "Keep at least one ordinary column"
        );
        for (label, sections) in [
            ("Column", &[COL][..]),
            ("Index", &[IDX, UNIQUE][..]),
            ("Trigger", &[TRIGGER][..]),
            ("Foreign key", &[FK][..]),
        ] {
            let mut seen = HashSet::new();
            for r in sections.iter().flat_map(|&i| &self.rows[i]) {
                ensure!(
                    !r.val(Name).is_empty() && seen.insert(r.val(Name).to_lowercase()),
                    "{label} names must be nonempty and distinct"
                );
            }
        }
        for fk in &self.rows[FK] {
            for k in [Columns, RefColumns] {
                let list = names(fk.val(k));
                let mut seen = HashSet::new();
                for n in list {
                    ensure!(
                        seen.insert(n.to_lowercase()),
                        "Choose distinct columns for {}",
                        fk.val(Name)
                    );
                    if k == Columns || fk.val(References).eq_ignore_ascii_case(&self.name) {
                        ensure!(
                            self.rows[COL]
                                .iter()
                                .any(|c| c.val(Name).eq_ignore_ascii_case(n)),
                            "Unknown column {n} in {}",
                            fk.val(Name)
                        );
                    }
                }
            }
        }
        Ok(())
    }
    pub fn create_script(&self, base: &Self) -> Result<String> {
        if self != base || base.ddl.is_empty() {
            self.validate()?;
        }
        // Preserve native definitions for unchanged objects, including read-only
        // tables whose constraints cannot be represented by the designer.
        let mut script = if !base.ddl.is_empty()
            && self.rows[COL] == base.rows[COL]
            && self.rows[FK] == base.rows[FK]
        {
            vec![format!("{};", base.ddl.trim_end_matches(';'))]
        } else {
            ensure!(!self.name.is_empty(), "Enter a table name");
            vec![self.table_sql(&ident(&self.name))?]
        };
        self.append_objects(base, true, &mut script)?;
        Ok(script.join("\n\n"))
    }
    // SQLite rewrites dependent indexes, foreign keys and views on a column rename.
    // Compare against those automatic changes before scheduling a table rebuild.
    fn renames_only(&self, base: &Self) -> Option<Vec<String>> {
        if base.name.is_empty() || self.rows[COL].len() != base.rows[COL].len() {
            return None;
        }
        let mut renamed = base.clone();
        let mut statements = vec![];
        for (old, new) in renamed.rows[COL].iter_mut().zip(&self.rows[COL]) {
            if old.val(Name) != new.val(Name) {
                statements.push(format!(
                    "ALTER TABLE {} RENAME COLUMN {} TO {};",
                    ident(&self.name),
                    ident(old.val(Name)),
                    ident(new.val(Name))
                ));
                old.put(Name, new.val(Name));
            }
        }
        if statements.is_empty() || renamed.rows[COL] != self.rows[COL] {
            return None;
        }
        for i in [IDX, UNIQUE, FK] {
            for item in &mut renamed.rows[i] {
                for k in [Columns, RefColumns] {
                    if k == RefColumns && (i != FK || item.val(References) != self.name) {
                        continue;
                    }
                    let list = names(item.val(k))
                        .into_iter()
                        .map(|n| {
                            self.rows[COL]
                                .iter()
                                .find(|c| c.original == n)
                                .map_or(n, |c| c.val(Name))
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    item.put(k, list);
                }
            }
        }
        (renamed == *self).then_some(statements)
    }
    pub fn plan(&self, base: &Self) -> Result<Vec<String>> {
        ensure!(!self.name.is_empty(), "Enter a table name");
        ensure!(base.reason.is_empty(), "{}", base.reason);
        self.validate()?;
        if let Some(plan) = self.renames_only(base) {
            return Ok(plan);
        }
        let table = ident(&self.name);
        let creating = base.name.is_empty();
        let existing = base.rows[COL].len();
        let append = !creating
            && self.rows[FK] == base.rows[FK]
            && self.rows[COL].len() > existing
            && self.rows[COL].starts_with(&base.rows[COL])
            && self.rows[COL][existing..].iter().all(|c| {
                c.original.is_empty()
                    && c.key == 0
                    && !c.required
                    && c.val(Generated) == "None"
                    && c.val(Mode) != "Expression"
            });
        let rebuild = !creating
            && !append
            && (self.rows[COL] != base.rows[COL] || self.rows[FK] != base.rows[FK]);
        let mut sql = vec![];
        if creating {
            sql.push(self.table_sql(&table)?);
        } else if append {
            for column in &self.rows[COL][existing..] {
                sql.push(format!(
                    "ALTER TABLE {table} ADD COLUMN {};",
                    Self::column_sql(column, false)?
                ));
            }
        } else if rebuild {
            let tmp = ident(&format!("__luma_new_{}", self.name));

            let keep: Vec<_> = self.rows[COL]
                .iter()
                .filter(|c| !c.original.is_empty() && c.val(Generated) == "None")
                .collect();
            ensure!(
                !keep.is_empty(),
                "Keep at least one existing column to preserve rows"
            );
            // SQLite propagates a rename to dependent views and referencing tables.
            for c in &keep {
                if c.original != c.val(Name) {
                    sql.push(format!(
                        "ALTER TABLE {table} RENAME COLUMN {} TO {};",
                        ident(&c.original),
                        ident(c.val(Name))
                    ));
                }
            }
            sql.push(self.table_sql(&tmp)?);
            let mut columns = keep.iter().map(|c| c.val(Name)).collect::<Vec<_>>();
            let has_alias = |model: &Model| {
                model.keys().len() == 1
                    && model.rows[COL]
                        .iter()
                        .any(|c| c.key != 0 && c.val(Type) == "INTEGER" && c.val(Length).is_empty())
            };
            if !has_alias(self)
                && !has_alias(base)
                && let Some(alias) = ["rowid", "_rowid_", "oid"].into_iter().find(|a| {
                    !base.rows[COL]
                        .iter()
                        .chain(&self.rows[COL])
                        .any(|c| c.val(Name).eq_ignore_ascii_case(a))
                })
            {
                columns.insert(0, alias);
            }
            let columns = quoted(&columns);
            sql.push(format!(
                "INSERT INTO {tmp} ({columns})\n    SELECT {columns} FROM {table};"
            ));
            if self.rows[COL].iter().any(|c| c.auto) && base.rows[COL].iter().any(|c| c.auto) {
                sql.push(format!("UPDATE sqlite_sequence SET seq = MAX(seq, COALESCE((SELECT seq FROM sqlite_sequence WHERE name = {}), 0)) WHERE name = {};",literal(&self.name),literal(&format!("__luma_new_{}",self.name))));
            }
            sql.extend([
                format!("DROP TABLE {table};"),
                format!("ALTER TABLE {tmp} RENAME TO {table};"),
            ]);
        }
        for section in [IDX, UNIQUE, TRIGGER] {
            let kind = if section == TRIGGER {
                "TRIGGER"
            } else {
                "INDEX"
            };
            if !rebuild {
                for old in &base.rows[section] {
                    if !self.rows[section].contains(old) {
                        sql.push(format!("DROP {kind} {};", ident(old.val(Name))));
                    }
                }
            }
        }
        self.append_objects(base, rebuild, &mut sql)?;
        Ok(sql)
    }
    fn append_objects(&self, base: &Self, rebuild: bool, sql: &mut Vec<String>) -> Result<()> {
        let table = ident(&self.name);
        for section in [IDX, UNIQUE, TRIGGER] {
            for item in &self.rows[section] {
                if base.rows[section].contains(item) {
                    if rebuild && !item.raw.is_empty() {
                        sql.push(format!("{};", item.raw.trim_end_matches(';')));
                    }
                    continue;
                }
                let v = |k| item.val(k);
                ensure!(!v(Name).is_empty(), "Enter a name for each object");
                let name = ident(v(Name));
                if section == TRIGGER {
                    ensure!(!v(Body).is_empty(), "Enter a trigger body");
                    let condition = if v(Condition).is_empty() {
                        String::new()
                    } else {
                        format!(" WHEN {}", v(Condition))
                    };
                    sql.push(format!(
                        "CREATE TRIGGER {name} {} {} ON {table}{condition}\nBEGIN\n    {};\nEND;",
                        v(Timing),
                        v(Event),
                        v(Body).trim_end_matches(';')
                    ));
                } else {
                    ensure!(v(Method) == "BTREE", "SQLite requires a B-tree index");
                    let keys = v(Columns).split(',').map(str::trim).collect::<Vec<_>>();
                    ensure!(
                        keys.iter()
                            .all(|n| !n.is_empty()
                                && self.rows[COL].iter().any(|f| f.val(Name) == *n)),
                        "Choose existing columns for {name}"
                    );
                    let keys = keys
                        .into_iter()
                        .enumerate()
                        .map(|(i, n)| format!("{} {}", ident(n), item.order.sql(i)))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let unique = if section == UNIQUE { "UNIQUE " } else { "" };
                    sql.push(format!("CREATE {unique}INDEX {name} ON {table} ({keys});"));
                }
            }
        }
        Ok(())
    }
    pub fn apply(&self, db: &mut Connection, base: &Self) -> Result<String> {
        if !base.name.is_empty() {
            ensure!(
                Self::read(db, &base.name)? == *base,
                "Table changed. Reload its structure before applying changes."
            );
        }
        let statements = self.plan(base)?;
        let rebuild = statements.iter().any(|sql| sql.starts_with("DROP TABLE"));
        let flags = |name: &str| db.pragma_query_value(None, name, |r| r.get::<_, bool>(0));
        let fk = flags("foreign_keys")?;
        let legacy = flags("legacy_alter_table")?;
        if rebuild {
            ensure!(
                db.is_autocommit(),
                "End the active transaction before rebuilding the table"
            );
        }
        let result = (|| -> Result<()> {
            if rebuild {
                db.execute_batch("PRAGMA foreign_keys=OFF; PRAGMA legacy_alter_table=ON;")?;
            }
            let tx = db.savepoint()?;
            for stmt in &statements {
                // Each preview entry must parse as one statement, including trigger bodies.
                let mut batch = rusqlite::Batch::new(&tx, stmt);
                let mut first = batch.next()?.context("Empty change")?;
                ensure!(
                    batch.next()?.is_none(),
                    "Use a query tab for additional statements"
                );
                first.execute([])?;
            }
            if rebuild
                || base.name.is_empty()
                || [IDX, UNIQUE].iter().any(|&i| self.rows[i] != base.rows[i])
            {
                for fk in &self.rows[FK] {
                    let columns = db::writable_columns(&tx, fk.val(References))?;
                    ensure!(
                        !columns.is_empty()
                            && names(fk.val(RefColumns))
                                .iter()
                                .all(|n| columns.iter().any(|col| col.eq_ignore_ascii_case(n))),
                        "Choose an existing table and columns for {}",
                        fk.val(Name)
                    );
                }
                ensure!(
                    !tx.prepare("PRAGMA foreign_key_check")?.exists([])?,
                    "Foreign key violation"
                );
            }
            if rebuild {
                for view in db::catalog(&tx)?.views {
                    tx.prepare(&format!("SELECT * FROM {} LIMIT 0", ident(&view)))?;
                }
            }
            tx.commit()?;
            Ok(())
        })();
        if rebuild {
            db.pragma_update(None, "legacy_alter_table", legacy)?;
            db.pragma_update(None, "foreign_keys", fk)?;
        }
        result?;
        Ok(statements.join("\n\n"))
    }
}
// Split only outer table definitions. Quoted defaults, comments and DECIMAL(p,s) can contain commas.
fn definitions(ddl: &str) -> Vec<&str> {
    let mut out = vec![];
    let mut depth = 0;
    let mut start = 0;
    let mut chars = ddl.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' | '\'' | '\x60' | '[' => {
                let end = if c == '[' { ']' } else { c };
                chars.by_ref().find(|(_, x)| *x == end);
            }
            '/' if chars.peek().is_some_and(|(_, x)| *x == '*') => {
                chars.next();
                while let Some((_, c)) = chars.next() {
                    if c == '*' && chars.peek().is_some_and(|(_, x)| *x == '/') {
                        chars.next();
                        break;
                    }
                }
            }
            '(' => {
                depth += 1;
                if depth == 1 {
                    start = i + 1;
                }
            }
            ',' | ')' if depth == 1 => {
                out.push(&ddl[start..i]);
                start = i + 1;
                if c == ')' {
                    break;
                }
            }
            ')' => depth -= 1,
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{COL, FK, IDX, Model, Prop::*, Record, TRIGGER, UNIQUE};
    use crate::db;
    use anyhow::Result;
    #[test]
    fn mixed_unique_index_preserves_directions_on_rename() -> Result<()> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE t (a INT, b INT, c INT);
                          CREATE UNIQUE INDEX ix ON t (c DESC, b ASC, a DESC);",
        )?;
        let base = Model::read(&db, "t")?;
        assert_eq!(base.rows[UNIQUE][0].val(Order), "Mixed");
        let mut draft = base.clone();
        draft.rows[UNIQUE][0].put(Name, "renamed");
        draft.apply(&mut db, &base)?;
        let saved = Model::read(&db, "t")?;
        assert_eq!(saved.rows[UNIQUE][0].val(Columns), "c, b, a");
        assert_eq!(
            saved.rows[UNIQUE][0].order,
            super::IndexOrder::Mixed(vec![true, false, true])
        );
        let mut uniform = saved.clone();
        uniform.rows[UNIQUE][0].put(Order, "DESC");
        uniform.apply(&mut db, &saved)?;
        assert_eq!(Model::read(&db, "t")?.rows[UNIQUE][0].val(Order), "DESC");
        Ok(())
    }

    #[test]
    fn rebuild_orders_and_rollback_invalid_changes() -> Result<()> {
        let mut db = db::open(20, false)?;
        let base = Model::read(&db, "orders")?;
        assert!(base.reason.is_empty());
        assert_eq!(base.rows[COL][2].val(Decimals), "2");
        assert_eq!(base.rows[COL][3].val(DefaultValue), "pending");
        assert_eq!(base.rows[COL][0].val(Comment), "Order identifier");
        let mut changed = base.clone();
        changed.rows[COL].swap(3, 4);
        changed.rows[COL].push(Record::new(COL, "notes"));
        changed.apply(&mut db, &base)?;
        let saved = Model::read(&db, "orders")?;
        assert_eq!(saved.rows[IDX].len(), 2);
        assert_eq!(saved.rows[COL][3].val(Name), "payment_method");
        assert_eq!(saved.rows[COL][2].val(Comment), "Order total in USD");
        assert_eq!(
            db.query_row("SELECT count(*) FROM orders", [], |r| r.get::<_, usize>(0))?,
            20
        );
        assert!(db.prepare("SELECT * FROM paid_orders")?.exists([])?);
        assert!(db.prepare("SELECT * FROM customer_totals")?.exists([])?);
        assert!(changed.apply(&mut db, &base).is_err());
        let mut invalid = saved.clone();
        invalid.rows[COL].retain(|c| c.val(Name) != "status");
        assert!(invalid.apply(&mut db, &saved).is_err());
        assert!(Model::read(&db, "orders")? == saved);
        assert!(db.pragma_query_value(None, "foreign_keys", |r| r.get::<_, bool>(0))?);
        assert!(!db.pragma_query_value(None, "legacy_alter_table", |r| r.get::<_, bool>(0))?);
        Ok(())
    }
    #[test]
    fn rebuild_preserves_rowid_and_sequence() -> Result<()> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE events (label TEXT); INSERT INTO events(rowid,label) VALUES (87,'old');
            CREATE TABLE objects (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT);
            INSERT INTO objects VALUES (95,'deleted'); DELETE FROM objects;",
        )?;
        for n in ["events", "objects"] {
            let base = Model::read(&db, n)?;
            let mut draft = base.clone();
            draft.rows[COL].push(Record::new(COL, "memo"));
            let plan = draft.plan(&base)?;
            assert_eq!(plan.len(), 1);
            assert!(plan[0].contains(" ADD COLUMN "));
            draft.rows[COL].rotate_right(1);
            assert!(draft.apply(&mut db, &base)?.contains("DROP TABLE"));
        }
        assert_eq!(
            db.query_row("SELECT rowid FROM events", [], |r| r.get::<_, i64>(0))?,
            87
        );
        db.execute("INSERT INTO objects (name) VALUES ('new')", [])?;
        assert_eq!(db.last_insert_rowid(), 96);
        Ok(())
    }
    #[test]
    fn create_composite_and_related_objects() -> Result<()> {
        let mut db = db::open(1, false)?;
        let base = Model::blank();
        let mut draft = base.clone();
        draft.name = "lines".into();
        draft.rows[COL][1].key = 1;
        draft.rows[COL][0].key = 2;
        draft.rows[COL][0].put(Comment, "Reference, order");
        let mut fk = Record::new(FK, "fk_order");
        fk.put(Columns, "id");
        fk.put(References, "orders");
        fk.put(RefColumns, "id");
        fk.put(OnDelete, "CASCADE");
        draft.rows[FK].push(fk);
        let mut uq = Record::new(UNIQUE, "uq_name");
        uq.put(Columns, "name");
        draft.rows[UNIQUE].push(uq);
        draft.rows[TRIGGER].push(Record::new(TRIGGER, "trg_lines"));
        draft.rows[TRIGGER][0].put(Condition, "NEW.id > 0");
        draft.apply(&mut db, &base)?;
        let saved = Model::read(&db, "lines")?;
        assert_eq!(saved.keys(), ["name", "id"]);
        assert_eq!(saved.rows[FK][0].val(OnDelete), "CASCADE");
        assert_eq!(saved.rows[UNIQUE][0].val(Columns), "name");
        assert_eq!(saved.rows[TRIGGER][0].val(Body), "SELECT 1;");
        assert_eq!(saved.rows[TRIGGER][0].val(Condition), "NEW.id > 0");
        assert_eq!(saved.rows[COL][0].val(Comment), "Reference, order");
        let mut edited = saved.clone();
        edited.rows[COL].push(Record::new(COL, "notes"));
        edited.apply(&mut db, &saved)?;
        assert_eq!(Model::read(&db, "lines")?.rows[TRIGGER].len(), 1);
        Ok(())
    }
}
