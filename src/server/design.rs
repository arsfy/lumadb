use super::*;
use crate::schema::Prop::Columns;
use std::collections::BTreeMap;

pub(super) fn enum_members(decl: &str) -> Vec<String> {
    let mut chars = decl.chars().skip_while(|c| *c != '(').skip(1).peekable();
    let mut result = vec![];
    while let Some(c) = chars.next() {
        if c != '\'' {
            continue;
        }
        let mut s = String::new();
        while let Some(c) = chars.next() {
            match c {
                '\'' if chars.peek() == Some(&'\'') => {
                    chars.next();
                    s.push('\'');
                }
                '\'' => break,
                '\\' => {
                    if let Some(c) = chars.next() {
                        s.push(c)
                    }
                }
                _ => s.push(c),
            }
        }
        result.push(s);
    }
    result
}
// Both queries return the same leading columns, ordered by constraint and position.
pub(super) fn references(rows: &[Row]) -> Vec<db::Reference> {
    let mut links = BTreeMap::new();
    for row in rows {
        links
            .entry(field(row, 0))
            .or_insert_with(|| db::Reference {
                namespace: field(row, 4).into(),
                table: field(row, 2).into(),
                columns: vec![],
            })
            .columns
            .push((field(row, 1).into(), field(row, 3).into()));
    }
    links.into_values().collect()
}

impl Server {
    pub fn catalog(&self) -> Result<Schema> {
        let schema = literal(&self.namespace);
        let mut s = Schema::default();
        // Collect completion metadata as part of the catalog request, never per keypress.
        let aggregate = if self.dialect == Postgres {
            "json_agg(json_build_array(column_name,data_type) ORDER BY ordinal_position)"
        } else {
            "JSON_ARRAYAGG(JSON_ARRAY(column_name,data_type))"
        };
        let visible = if self.dialect == Postgres {
            "AND schema_name NOT LIKE 'pg_toast%' AND schema_name NOT LIKE 'pg_temp_%' AND has_schema_privilege(schema_name,'USAGE')"
        } else {
            ""
        };
        let objects = self.raw(&format!(
            "SELECT t.table_name,t.table_type,c.names
          FROM information_schema.tables t LEFT JOIN (
            SELECT table_schema,table_name,{aggregate} AS names FROM information_schema.columns
            WHERE table_schema={schema} GROUP BY table_schema,table_name
          ) c ON c.table_schema=t.table_schema AND c.table_name=t.table_name
          WHERE t.table_schema={schema}
          UNION ALL SELECT schema_name,'NAMESPACE',NULL FROM information_schema.schemata
           WHERE schema_name<>{schema} {visible}
          ORDER BY 1"
        ))?;
        let options = Arc::new(self.options.clone());
        for r in objects.rows {
            let name = field(&r, 0).to_owned();
            if field(&r, 1) == "NAMESPACE" {
                s.namespaces.insert(
                    name,
                    Arc::new(Namespace::lazy(options.clone(), self.timeout)),
                );
                continue;
            }
            if let Ok(fields) = serde_json::from_str::<Vec<(String, String)>>(field(&r, 2)) {
                let (names, types) = fields.into_iter().unzip();
                s.columns.insert(name.clone(), names);
                s.column_types.insert(name.clone(), types);
            }
            if field(&r, 1) == "VIEW" {
                s.views.push(name)
            } else {
                s.tables.push(name)
            }
        }
        // Fetch ordered primary keys with the index list. Foreign key pickers
        // can then suggest referenced columns without a round trip on click.
        let sql = match self.dialect {
            MySql => format!(
                "SELECT DISTINCT table_name,index_name,
                    IF(index_name='PRIMARY', column_name, NULL),
                    IF(index_name='PRIMARY', seq_in_index, 0)
                 FROM information_schema.statistics WHERE table_schema={schema} ORDER BY 1,2,4"
            ),
            Postgres => format!(
                "SELECT tablename,indexname,indexdef,0 FROM pg_indexes WHERE schemaname={schema}
                 UNION ALL SELECT c.relname, k.conname, a.attname, pos
                 FROM pg_constraint k JOIN pg_class c ON c.oid=k.conrelid
                 JOIN pg_namespace n ON c.relnamespace=n.oid
                 CROSS JOIN LATERAL generate_subscripts(k.conkey,1) pos
                 JOIN pg_attribute a ON a.attrelid=c.oid AND a.attnum=k.conkey[pos]
                 WHERE n.nspname={schema} AND k.contype='p' ORDER BY 1,2,4"
            ),
        };
        for r in self.raw(&sql)?.rows {
            if field(&r, 3) != "0" {
                s.primary_keys
                    .entry(field(&r, 0).into())
                    .or_default()
                    .push(field(&r, 2).into());
                continue;
            }
            let index = if self.dialect == MySql {
                let label = format!("{}.{}", field(&r, 0), field(&r, 1));
                s.mysql_indexes
                    .insert(label.clone(), (field(&r, 0).into(), field(&r, 1).into()));
                label
            } else {
                field(&r, 1).into()
            };
            s.ddl.insert(index.clone(), field(&r, 2).into());
            s.indexes.push(index);
        }
        if s.views.is_empty() {
            return Ok(s);
        }
        for r in self.raw(&format!("SELECT table_name,view_definition FROM information_schema.views WHERE table_schema={schema}"))?.rows{
            s.ddl.insert(field(&r,0).into(),format!("CREATE VIEW {} AS {};",ident(field(&r,0)),field(&r,1).trim_end_matches(';')));
        }
        Ok(s)
    }
    pub(crate) fn column_model(&self, name: &str) -> Result<Model> {
        let pg = self.dialect == Postgres;
        let schema = literal(&self.namespace);
        let table = literal(name);
        let mut model = Model {
            name: name.into(),
            dialect: Some(self.dialect),
            ..Default::default()
        };
        let query = if pg {
            format!("SELECT a.attname,format_type(a.atttypid,a.atttypmod),a.attnotnull::int,
                    pg_get_expr(d.adbin,d.adrelid),a.attidentity,a.attgenerated,col_description(c.oid,a.attnum),
                    a.atttypid,coalesce(array_position(k.conkey,a.attnum),0),k.conname,t.typtype,
                    (t.typnamespace='pg_catalog'::regnamespace)::int,
                    CASE WHEN t.typtype='e' THEN
                      (SELECT json_agg(enumlabel ORDER BY enumsortorder) FROM pg_enum WHERE enumtypid=t.oid)
                    END,
                    CASE WHEN pg_get_expr(d.adbin,d.adrelid) LIKE 'nextval(%' THEN
                      pg_get_serial_sequence(format('%I.%I', n.nspname, c.relname), a.attname) IS NOT NULL
                    END
                    FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace JOIN pg_attribute a ON a.attrelid=c.oid
                    JOIN pg_type t ON t.oid=a.atttypid
                    LEFT JOIN pg_attrdef d ON d.adrelid=c.oid AND d.adnum=a.attnum
                    LEFT JOIN pg_constraint k ON k.conrelid=c.oid AND k.contype='p'
                    WHERE n.nspname={schema} AND c.relname={table} AND a.attnum>0 AND NOT a.attisdropped ORDER BY a.attnum")
        } else {
            format!("SELECT c.column_name,c.column_type,c.is_nullable='NO',c.column_default,c.extra,c.generation_expression,c.column_comment,c.data_type,coalesce(k.ordinal_position,0),'PRIMARY',c.data_type,c.collation_name,t.engine
            FROM information_schema.columns c JOIN information_schema.tables t ON t.table_schema=c.table_schema AND t.table_name=c.table_name
            LEFT JOIN information_schema.key_column_usage k ON k.table_schema=c.table_schema AND k.table_name=c.table_name AND k.column_name=c.column_name AND k.constraint_name='PRIMARY'
            WHERE c.table_schema={schema} AND c.table_name={table} ORDER BY c.ordinal_position")
        };
        for r in self.raw(&query)?.rows {
            if !pg && model.rows[COL].is_empty() {
                model.mysql_engine = field(&r, 12).to_ascii_uppercase();
            }
            let mut col = Record::new(COL, field(&r, 0));
            col.original = field(&r, 0).into();
            let ty = field(&r, 1);
            col.put(Type, ty);
            if pg && field(&r, 10) == "e" {
                if let Some(labels) = r[12].as_deref() {
                    col.members = serde_json::from_str(labels)?;
                }
            } else if !pg && field(&r, 10) == "enum" {
                col.members = enum_members(ty);
            } else if !pg || (field(&r, 10) == "b" && field(&r, 11) == "1") {
                read_builtin(&mut col, ty, pg);
            }
            col.key = field(&r, 8).parse()?;
            col.required = field(&r, 2) == "1";
            model.primary_name = field(&r, 9).into();
            col.put(Comment, field(&r, 6));
            if !pg && !field(&r, 11).is_empty() {
                col.put(Collation, field(&r, 11));
            }
            let extra = field(&r, 4);
            col.auto = if pg {
                !extra.is_empty()
            } else {
                extra.contains("auto_increment")
            };
            col.raw = extra.to_owned();
            if pg && field(&r, 13) == "t" {
                col.raw = "serial".into();
            }
            if !field(&r, 5).is_empty() {
                col.put(
                    Generated,
                    if extra.contains("VIRTUAL") {
                        "Virtual"
                    } else {
                        "Stored"
                    },
                );
                col.put(Expression, if pg { field(&r, 3) } else { field(&r, 5) });
            } else if let Some(default) = r[3].as_deref() {
                col.put(
                    Mode,
                    if pg || extra.contains("DEFAULT_GENERATED") {
                        "Expression"
                    } else {
                        "Value"
                    },
                );
                col.put(DefaultValue, default);
            }
            model.rows[COL].push(col);
        }
        ensure!(!model.rows[COL].is_empty(), "Missing table {name}");
        Ok(model)
    }
    pub(super) fn foreign_keys_sql(&self, name: &str, actions: bool) -> String {
        let schema = literal(&self.namespace);
        let table = literal(name);
        if self.dialect == Postgres {
            let rules = if actions {
                ",k.confupdtype,k.confdeltype"
            } else {
                ""
            };
            format!("SELECT k.conname,a.attname,r.relname,b.attname,rn.nspname{rules}
          FROM pg_constraint k JOIN pg_class c ON c.oid=k.conrelid JOIN pg_namespace n ON n.oid=c.relnamespace JOIN pg_class r ON r.oid=k.confrelid JOIN pg_namespace rn ON rn.oid=r.relnamespace
          CROSS JOIN LATERAL generate_subscripts(k.conkey,1) pos
          JOIN pg_attribute a ON a.attrelid=c.oid AND a.attnum=k.conkey[pos]
          JOIN pg_attribute b ON b.attrelid=r.oid AND b.attnum=k.confkey[pos]
          WHERE n.nspname={schema} AND c.relname={table} AND k.contype='f' ORDER BY k.conname,pos")
        } else {
            let (rules, join) = if actions {
                (
                    ",r.update_rule,r.delete_rule",
                    "JOIN information_schema.referential_constraints r ON r.constraint_schema=k.table_schema AND r.table_name=k.table_name AND r.constraint_name=k.constraint_name",
                )
            } else {
                ("", "")
            };
            format!("SELECT k.constraint_name,k.column_name,k.referenced_table_name,k.referenced_column_name,k.referenced_table_schema{rules}
          FROM information_schema.key_column_usage k {join}
          WHERE k.table_schema={schema} AND k.table_name={table} AND k.referenced_table_name IS NOT NULL ORDER BY k.constraint_name,k.ordinal_position")
        }
    }
    pub fn model(&self, name: &str) -> Result<Model> {
        let mut model = self.column_model(name)?;
        let pg = self.dialect == Postgres;
        let schema = literal(&self.namespace);
        let table = literal(name);
        let indexes = if pg {
            format!("SELECT i.relname,x.indisunique::int,string_agg(pg_get_indexdef(i.oid,s.i,true),', ' ORDER BY s.i),pg_get_indexdef(i.oid),coalesce(k.conname,''),am.amname,
             string_agg(CASE WHEN pg_index_column_has_property(i.oid,s.i,'desc') THEN 'D' ELSE 'A' END,'' ORDER BY s.i)
             FROM pg_index x JOIN pg_class c ON c.oid=x.indrelid JOIN pg_namespace n ON c.relnamespace=n.oid JOIN pg_class i ON i.oid=x.indexrelid
             JOIN pg_am am ON am.oid=i.relam
             CROSS JOIN LATERAL generate_series(1,x.indnkeyatts) s(i)
             LEFT JOIN pg_constraint k ON k.conindid=i.oid AND k.contype='u'
             WHERE n.nspname={schema} AND c.relname={table} AND NOT x.indisprimary GROUP BY i.oid,x.indisunique,k.conname,am.amname ORDER BY 1")
        } else {
            format!("SELECT index_name,1-non_unique,group_concat(coalesce(column_name,'') ORDER BY seq_in_index SEPARATOR ', '),'','',index_type,
            group_concat(IF(collation='D','D','A') ORDER BY seq_in_index SEPARATOR '')
            FROM information_schema.statistics
            WHERE table_schema={schema} AND table_name={table} AND index_name<>'PRIMARY' GROUP BY index_name,non_unique,index_type ORDER BY 1")
        };
        for r in self.raw(&indexes)?.rows {
            let section = if field(&r, 1) == "1" { UNIQUE } else { IDX };
            let mut item = Record::new(section, field(&r, 0));
            item.original = field(&r, 4).into();
            item.raw = field(&r, 3).into();
            let method = field(&r, 5).to_ascii_uppercase();
            item.put(
                Method,
                if !pg && method == "RTREE" {
                    "SPATIAL".into()
                } else {
                    method
                },
            );
            item.order = crate::schema::IndexOrder::from_descending(
                field(&r, 6).bytes().map(|b| b == b'D').collect(),
            );
            item.put(Columns, field(&r, 2).replace('"', ""));
            model.rows[section].push(item);
        }
        let fk = self.foreign_keys_sql(name, true);
        let mut relations = BTreeMap::new();
        let keys = self.raw(&fk)?;
        model.references = references(&keys.rows);
        for r in keys.rows {
            let key = field(&r, 0);
            let item = relations
                .entry(key.to_owned())
                .or_insert_with(|| Record::new(FK, key));
            item.put(References, field(&r, 2));
            for (k, i) in [(Columns, 1), (RefColumns, 3)] {
                let mut fields = item.val(k).to_string();
                if !fields.is_empty() {
                    fields.push_str(", ")
                }
                fields.push_str(field(&r, i));
                item.put(k, fields);
            }
            for (k, i) in [(OnUpdate, 5), (OnDelete, 6)] {
                item.put(
                    k,
                    match field(&r, i) {
                        "a" => "NO ACTION",
                        "r" => "RESTRICT",
                        "c" => "CASCADE",
                        "n" => "SET NULL",
                        "d" => "SET DEFAULT",
                        s => s,
                    },
                );
            }
        }
        model.rows[FK] = relations.into_values().collect();
        let triggers = self.raw(&format!(
            "SELECT trigger_name, action_timing, event_manipulation, action_statement, action_condition
             FROM information_schema.triggers
             WHERE event_object_schema={schema} AND event_object_table={table}
             ORDER BY trigger_name"
        ))?;
        for r in triggers.rows {
            let mut trigger = Record::new(TRIGGER, field(&r, 0));
            trigger.put(Timing, field(&r, 1));
            trigger.put(Event, field(&r, 2));
            trigger.put(Body, field(&r, 3));
            trigger.put(Condition, field(&r, 4));
            model.rows[TRIGGER].push(trigger);
        }
        if !pg {
            let create = self.raw(&format!("SHOW CREATE TABLE {}", ident(name)))?;
            model.ddl = field(&create.rows[0], 1).into();
        }
        Ok(model)
    }
    pub fn apply(&self, draft: &Model, base: &Model) -> Result<String> {
        if !base.name.is_empty() {
            let mut current = self.model(&base.name)?;
            current.ddl.clone_from(&base.ddl);
            ensure!(
                current == *base,
                "The server definition changed. Reload before applying."
            );
        }
        let sql = preview(draft, base, true)?;
        ensure!(!sql.is_empty(), "No changes");
        self.batch(&sql)?;
        Ok(sql)
    }
    pub fn dump(&self, names: Option<&[String]>, mode: DumpMode) -> Result<String> {
        self.verify_context()?;
        let pg = self.dialect == Postgres;
        let mut sql = String::new();
        let mut enums = std::collections::HashSet::new();
        let mut views = String::new();
        let tables = if let Some(v) = names {
            v.to_vec()
        } else {
            let catalog = self.catalog()?;
            if mode != DumpMode::Data {
                for view in catalog.views {
                    if let Some(ddl) = catalog.ddl.get(&view) {
                        views.push_str(ddl);
                        views.push('\n');
                    }
                }
            }
            catalog.tables
        };
        // A child may sort alphabetically before its parent. Emit the parent
        // first so both the schema and the inserts work with FK checks enabled.
        let mut pending = tables
            .into_iter()
            .map(|name| Ok((name.clone(), self.model(&name)?)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        while !pending.is_empty() {
            let name = pending
                .iter()
                .find(|(name, m)| {
                    m.rows[FK].iter().all(|key| {
                        let parent = key.val(References);
                        parent == name.as_str() || !pending.contains_key(parent)
                    })
                })
                .map(|(name, _)| name.clone())
                .context("Circular foreign keys require a native database dump")?;
            let mut m = pending.remove(&name).unwrap();
            if mode != DumpMode::Data {
                if pg {
                    for col in &mut m.rows[COL] {
                        let ty = col.val(Type);
                        if !col.members.is_empty() && enums.insert(ty.to_owned()) {
                            let labels = col
                                .members
                                .iter()
                                .map(|v| literal(v))
                                .collect::<Vec<_>>()
                                .join(", ");
                            let body = format!(
                                "BEGIN CREATE TYPE {ty} AS ENUM ({labels}); EXCEPTION WHEN duplicate_object THEN NULL; END;"
                            );
                            sql.push_str(&format!("DO {};\n", literal(&body)));
                        }
                        // SERIAL defaults reference an owned sequence absent in a new database.
                        if serial(col) {
                            col.auto = true;
                            col.put(Mode, "None");
                        }
                    }
                }
                sql.push_str(&preview(&m, &m, false)?);
                sql.push('\n');
            }
            if mode != DumpMode::Schema {
                let fields = m.rows[COL]
                    .iter()
                    .filter(|f| f.val(Generated) == "None")
                    .collect::<Vec<_>>();
                let columns = fields
                    .iter()
                    .map(|f| ident(f.val(Name)))
                    .collect::<Vec<_>>()
                    .join(", ");
                let binary = |c: &Record| !pg && mysql_binary(c.val(Type));
                let select = fields
                    .iter()
                    .map(|c| {
                        let n = ident(c.val(Name));
                        if binary(c) { format!("HEX({n})") } else { n }
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let table = ident(&name);
                let data = self.raw(&format!("SELECT {select} FROM {table}"))?;
                let override_id = if pg && fields.iter().any(|c| c.auto) {
                    " OVERRIDING SYSTEM VALUE"
                } else {
                    ""
                };
                for row in data.rows {
                    let values = row
                        .iter()
                        .zip(&fields)
                        .map(|(v, c)| match v {
                            None => "NULL".to_string(),
                            Some(hex) if binary(c) => format!("X'{hex}'"),
                            Some(v) => literal(v),
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    sql.push_str(&format!(
                        "INSERT INTO {table} ({columns}){override_id} VALUES ({values});\n"
                    ));
                    ensure!(sql.len() < 64 * 1024 * 1024, "Dump exceeds 64 MB");
                }
                if pg {
                    sql.push_str(&reset_sequences(&table, &m));
                }
            }
        }
        sql.push_str(&views);
        Ok(sql)
    }
    #[cfg(test)]
    pub fn duplicate(&self, old: &str, name: &str, rows: bool) -> Result<String> {
        Ok(Self::duplicate_sql(&self.column_model(old)?, name, rows))
    }

    pub(crate) fn duplicate_sql(model: &Model, name: &str, rows: bool) -> String {
        let from = ident(&model.name);
        let to = ident(name);
        let pg = model.dialect == Some(Postgres);
        let mut sql = if pg {
            format!("CREATE TABLE {to} (LIKE {from} INCLUDING ALL);")
        } else {
            format!("CREATE TABLE {to} LIKE {from};")
        };
        if pg {
            for c in model.rows[COL].iter().filter(|c| serial(c)) {
                let n = ident(c.val(Name));
                sql.push_str(&format!("\nALTER TABLE {to} ALTER COLUMN {n} DROP DEFAULT, ALTER COLUMN {n} ADD GENERATED BY DEFAULT AS IDENTITY;"));
            }
        }
        if rows {
            let cols = model.rows[COL]
                .iter()
                .filter(|c| c.val(Generated) == "None")
                .map(|c| ident(c.val(Name)))
                .collect::<Vec<_>>()
                .join(", ");
            let override_id = if pg { " OVERRIDING SYSTEM VALUE" } else { "" };
            sql.push_str(&format!(
                "\nINSERT INTO {to} ({cols}){override_id} SELECT {cols} FROM {from};"
            ));
            if pg {
                sql.push_str(&reset_sequences(&to, model));
            }
        }
        sql
    }
}
fn serial(c: &Record) -> bool {
    c.val(Mode) == "Expression" && c.val(DefaultValue).starts_with("nextval(") && c.raw == "serial"
}
fn reset_sequences(table: &str, m: &Model) -> String {
    let mut sql = String::new();
    for c in m.rows[COL].iter().filter(|c| c.auto || serial(c)) {
        let n = ident(c.val(Name));
        sql.push_str(&format!("\nSELECT setval(pg_get_serial_sequence({}, {}), MAX({n}), true) FROM {table} HAVING MAX({n}) IS NOT NULL;\n",literal(table),literal(c.val(Name))));
    }
    sql
}
// format_type places the precision before the zone qualifier. Convert SQL
// aliases before separating modifiers, leaving quoted and custom names intact.
pub(super) fn read_builtin(col: &mut Record, decl: &str, pg: bool) {
    if decl.contains(['"', '\'']) {
        return;
    }
    let (base, zoned) = if pg && decl.starts_with("time") {
        if let Some(base) = decl.strip_suffix(" with time zone") {
            (base, true)
        } else {
            (
                decl.strip_suffix(" without time zone").unwrap_or(decl),
                false,
            )
        }
    } else {
        (decl, false)
    };
    let (name, args) = base
        .strip_suffix(')')
        .and_then(|s| s.split_once('('))
        .filter(|(_, a)| a.split(',').all(|v| v.parse::<i32>().is_ok()))
        .unwrap_or((base, ""));
    let ty = match (pg, name, zoned) {
        (true, "character varying", _) => "VARCHAR".into(),
        (true, "character", _) => "CHAR".into(),
        (true, "bit varying", _) => "VARBIT".into(),
        (true, "time", true) => "TIMETZ".into(),
        (true, "timestamp", true) => "TIMESTAMPTZ".into(),
        _ => name.to_ascii_uppercase(),
    };
    if temporal(&ty) {
        col.put(Decimals, args);
    } else if !args.is_empty() {
        let (length, scale) = args.split_once(',').unwrap_or((args, ""));
        col.put(Length, length);
        col.put(Decimals, scale);
    }
    col.put(Type, ty);
}
pub(crate) fn temporal(ty: &str) -> bool {
    matches!(
        ty,
        "TIME" | "TIMESTAMP" | "TIMETZ" | "TIMESTAMPTZ" | "DATETIME" | "INTERVAL"
    )
}
fn validate_modifiers(c: &Record, pg: bool) -> Result<()> {
    let (ty, len, scale) = (c.val(Type), c.val(Length), c.val(Decimals));
    ensure!(
        len.is_empty() || len.parse::<u32>().is_ok_and(|n| n > 0),
        "Length must be a positive integer"
    );
    if temporal(ty) {
        ensure!(
            len.is_empty() && (scale.is_empty() || scale.parse::<u8>().is_ok_and(|n| n <= 6)),
            "Fractional seconds precision must be between 0 and 6"
        );
    } else if !scale.is_empty() {
        ensure!(
            !len.is_empty(),
            "Enter the precision in Length before setting Decimals"
        );
        if pg && matches!(ty, "NUMERIC" | "DECIMAL") {
            ensure!(
                scale
                    .parse::<i32>()
                    .is_ok_and(|n| (-1000..=1000).contains(&n)),
                "Invalid numeric scale"
            );
        } else {
            ensure!(scale.parse::<u32>().is_ok(), "Invalid scale");
        }
    }
    Ok(())
}
pub(super) fn type_sql(c: &Record) -> String {
    let mut ty = c.val(Type).to_owned();
    if temporal(&ty) && !c.val(Decimals).is_empty() {
        return format!("{ty}({})", c.val(Decimals));
    }
    if !c.val(Length).is_empty() {
        ty.push('(');
        ty.push_str(c.val(Length));
        if !c.val(Decimals).is_empty() {
            ty.push(',');
            ty.push_str(c.val(Decimals));
        }
        ty.push(')');
    }
    ty
}
fn column(c: &Record, pg: bool) -> Result<String> {
    ensure!(
        !c.val(Name).is_empty() && !c.val(Type).is_empty(),
        "Enter a column name and type"
    );
    let mut sql = format!("{} {}", ident(c.val(Name)), type_sql(c));
    if !pg && !matches!(c.val(Collation), "" | "BINARY") {
        sql += &format!(" COLLATE {}", ident(c.val(Collation)));
    }
    if c.auto {
        ensure!(
            default_sql(c).is_none(),
            "Auto-increment columns cannot have another default"
        );
        sql += if pg {
            if c.raw == "a" {
                " GENERATED ALWAYS AS IDENTITY"
            } else {
                " GENERATED BY DEFAULT AS IDENTITY"
            }
        } else {
            " AUTO_INCREMENT"
        };
    }
    if c.val(Generated) != "None" {
        sql += &format!(
            " GENERATED ALWAYS AS ({}) {}",
            c.val(Expression),
            c.val(Generated).to_uppercase()
        );
    }
    if c.required || c.key != 0 {
        sql += " NOT NULL";
    }
    if let Some(d) = default_sql(c) {
        sql += &format!(" DEFAULT {d}");
    }
    if !pg && !c.val(Comment).is_empty() {
        sql += &format!(" COMMENT {}", literal(c.val(Comment)));
    }
    Ok(sql)
}
fn default_sql(c: &Record) -> Option<String> {
    match c.val(Mode) {
        "Value" => Some(literal(c.val(DefaultValue))),
        "Expression" => Some(c.val(DefaultValue).to_string()),
        "NULL" => Some("NULL".into()),
        _ => None,
    }
}
fn cols(s: &str) -> String {
    s.split(',')
        .map(|v| ident(v.trim()))
        .collect::<Vec<_>>()
        .join(", ")
}
fn fk(c: &Record) -> Result<String> {
    let local = c.val(Columns).split(',');
    let foreign = c.val(RefColumns).split(',');
    ensure!(
        !c.val(References).is_empty()
            && local.clone().count() == foreign.clone().count()
            && local.chain(foreign).all(|n| !n.trim().is_empty()),
        "Choose matching foreign key columns"
    );
    Ok(format!(
        "CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {} ({}) ON UPDATE {} ON DELETE {}",
        ident(c.val(Name)),
        cols(c.val(Columns)),
        ident(c.val(References)),
        cols(c.val(RefColumns)),
        c.val(OnUpdate),
        c.val(OnDelete)
    ))
}
fn index_sql(m: &Model, c: &Record, unique: bool) -> Result<String> {
    let method = c.val(Method);
    let pg = m.dialect == Some(Postgres);
    ensure!(
        m.index_methods(unique).contains(&method),
        "Unsupported index method: {method}"
    );
    let mut names = HashSet::new();
    let mut columns = vec![];
    for (i, name) in c.val(Columns).split(',').map(str::trim).enumerate() {
        ensure!(
            !name.is_empty() && names.insert(name),
            "Choose distinct columns for {}",
            c.val(Name)
        );
        let field = m.rows[COL]
            .iter()
            .find(|col| col.val(Name) == name)
            .with_context(|| format!("Unknown column {name} in {}", c.val(Name)))?;
        match method {
            "FULLTEXT" => ensure!(
                matches!(
                    field.val(Type),
                    "CHAR" | "VARCHAR" | "TEXT" | "TINYTEXT" | "MEDIUMTEXT" | "LONGTEXT"
                ),
                "FULLTEXT requires a text column instead of {name}"
            ),
            "SPATIAL" => ensure!(
                (field.required || field.key != 0)
                    && matches!(
                        field.val(Type),
                        "GEOMETRY"
                            | "POINT"
                            | "LINESTRING"
                            | "POLYGON"
                            | "MULTIPOINT"
                            | "MULTILINESTRING"
                            | "MULTIPOLYGON"
                            | "GEOMETRYCOLLECTION"
                    ),
                "SPATIAL requires a NOT NULL spatial column"
            ),
            _ => {}
        }
        let mut column = ident(name);
        if method == "BTREE" {
            column.push(' ');
            column.push_str(c.order.sql(i));
        }
        columns.push(column);
    }
    if (pg && matches!(method, "HASH" | "SPGIST")) || method == "SPATIAL" {
        ensure!(columns.len() == 1, "{method} requires a single column");
    }
    let kind = match method {
        "FULLTEXT" => "FULLTEXT ",
        "SPATIAL" => "SPATIAL ",
        _ if unique => "UNIQUE ",
        _ => "",
    };
    let mut sql = format!(
        "CREATE {kind}INDEX {} ON {}",
        ident(c.val(Name)),
        ident(&m.name)
    );
    if pg {
        sql.push_str(&format!(" USING {method}"));
    }
    sql.push_str(&format!(" ({})", columns.join(", ")));
    if !pg && m.index_methods(unique).contains(&"HASH") {
        sql.push_str(&format!(" USING {method}"));
    }
    Ok(sql)
}
pub fn preview(m: &Model, base: &Model, changes: bool) -> Result<String> {
    let pg = m.dialect == Some(Postgres);
    let creating = !changes || base.name.is_empty();
    if changes && m == base {
        return Ok(String::new());
    }
    ensure!(
        !m.name.is_empty() && !m.rows[COL].is_empty(),
        "Enter a table name and add columns"
    );
    for c in &m.rows[COL] {
        validate_modifiers(c, pg)?;
    }
    let table = ident(&m.name);
    let mut sql = vec![];
    let mut alter = vec![];
    let keys = m
        .keys()
        .iter()
        .map(|k| ident(k))
        .collect::<Vec<_>>()
        .join(", ");
    if creating {
        if !pg && m == base && !m.ddl.is_empty() {
            sql.push(m.ddl.clone());
        } else {
            let mut defs = m.rows[COL]
                .iter()
                .map(|c| column(c, pg))
                .collect::<Result<Vec<_>>>()?;
            if !keys.is_empty() {
                defs.push(format!("PRIMARY KEY ({keys})"));
            }
            for key in &m.rows[FK] {
                defs.push(fk(key)?);
            }
            sql.push(format!(
                "CREATE TABLE {table} (\n    {}\n)",
                defs.join(",\n    ")
            ));
        }
    } else {
        if pg {
            let expected = base.rows[COL]
                .iter()
                .filter(|c| m.rows[COL].iter().any(|r| r.original == c.original))
                .map(|c| &c.original);
            ensure!(
                m.rows[COL]
                    .iter()
                    .take_while(|c| !c.original.is_empty())
                    .map(|c| &c.original)
                    .eq(expected),
                "PostgreSQL only supports adding columns at the end of a table"
            );
        }
        let old = ident(&base.name);
        if m.name != base.name {
            sql.push(format!("ALTER TABLE {old} RENAME TO {table}"));
        }
        for k in [TRIGGER, FK, IDX, UNIQUE] {
            for c in base.rows[k].iter().filter(|c| !m.rows[k].contains(c)) {
                let n = ident(c.val(Name));
                match k {
                    TRIGGER => sql.push(if pg {
                        format!("DROP TRIGGER {n} ON {table}")
                    } else {
                        format!("DROP TRIGGER {n}")
                    }),
                    FK => alter.push(format!(
                        "DROP {} {n}",
                        if pg { "CONSTRAINT" } else { "FOREIGN KEY" }
                    )),
                    _ if !pg => alter.push(format!("DROP INDEX {n}")),
                    _ if !c.original.is_empty() => {
                        alter.push(format!("DROP CONSTRAINT {}", ident(&c.original)))
                    }
                    _ => sql.push(format!("DROP INDEX {n}")),
                }
            }
        }
        if m.keys() != base.keys() && !base.keys().is_empty() {
            alter.push(if pg {
                format!("DROP CONSTRAINT {}", ident(&base.primary_name))
            } else {
                "DROP PRIMARY KEY".into()
            });
        }
        for c in &base.rows[COL] {
            if !m.rows[COL].iter().any(|x| x.original == c.original) {
                alter.push(format!("DROP COLUMN {}", ident(c.val(Name))));
            }
        }
        for (i, c) in m.rows[COL].iter().enumerate() {
            let prev = base.rows[COL].iter().find(|x| x.original == c.original);
            let name = ident(c.val(Name));
            let pos = if pg {
                String::new()
            } else if i == 0 {
                " FIRST".into()
            } else {
                format!(" AFTER {}", ident(m.rows[COL][i - 1].val(Name)))
            };
            let Some(old) = prev else {
                alter.push(format!("ADD COLUMN {}{pos}", column(c, pg)?));
                continue;
            };
            if !pg {
                if c != old || base.rows[COL].get(i) != Some(old) {
                    alter.push(format!(
                        "CHANGE COLUMN {} {}{pos}",
                        ident(old.val(Name)),
                        column(c, pg)?
                    ));
                }
                continue;
            }
            if c.val(Name) != old.val(Name) {
                sql.push(format!(
                    "ALTER TABLE {table} RENAME COLUMN {} TO {name}",
                    ident(old.val(Name))
                ));
            }
            let prefix = format!("ALTER COLUMN {name}");
            if type_sql(c) != type_sql(old) {
                alter.push(format!("{prefix} TYPE {}", type_sql(c)));
            }
            if c.required != old.required {
                alter.push(format!(
                    "{prefix} {} NOT NULL",
                    if c.required { "SET" } else { "DROP" }
                ));
            }
            if default_sql(c) != default_sql(old) {
                alter.push(format!(
                    "{prefix} {}",
                    default_sql(c)
                        .map_or_else(|| "DROP DEFAULT".into(), |d| format!("SET DEFAULT {d}"))
                ));
            }
            if c.auto != old.auto {
                alter.push(format!(
                    "{prefix} {}",
                    if c.auto {
                        "ADD GENERATED BY DEFAULT AS IDENTITY"
                    } else {
                        "DROP IDENTITY"
                    }
                ));
            }
            ensure!(
                c.val(Generated) == old.val(Generated) && c.val(Expression) == old.val(Expression),
                "Modify generated expressions in SQL"
            );
        }
        if m.keys() != base.keys() && !keys.is_empty() {
            alter.push(format!("ADD PRIMARY KEY ({keys})"));
        }
        for c in m.rows[FK].iter().filter(|c| !base.rows[FK].contains(c)) {
            alter.push(format!("ADD {}", fk(c)?));
        }
        if !alter.is_empty() {
            sql.push(format!(
                "ALTER TABLE {table}\n    {}",
                alter.join(",\n    ")
            ));
        }
    }
    if pg {
        for c in &m.rows[COL] {
            if (creating && !c.val(Comment).is_empty())
                || (!creating
                    && !base.rows[COL]
                        .iter()
                        .any(|b| b.original == c.original && b.val(Comment) == c.val(Comment)))
            {
                sql.push(format!(
                    "COMMENT ON COLUMN {table}.{} IS {}",
                    ident(c.val(Name)),
                    literal(c.val(Comment))
                ));
            }
        }
    }
    for k in [IDX, UNIQUE, TRIGGER] {
        for c in &m.rows[k] {
            if !creating && base.rows[k].contains(c) {
                continue;
            }
            let n = ident(c.val(Name));
            if k == TRIGGER {
                let body = c.val(Body).trim().trim_end_matches(';');
                ensure!(!body.is_empty(), "Enter a trigger body");
                if pg {
                    ensure!(
                        body.to_uppercase().starts_with("EXECUTE "),
                        "PostgreSQL triggers require EXECUTE FUNCTION"
                    );
                }
                let condition = if pg && !c.val(Condition).is_empty() {
                    format!(" WHEN ({})", c.val(Condition))
                } else {
                    String::new()
                };
                sql.push(format!(
                    "CREATE TRIGGER {n} {} {} ON {table} FOR EACH ROW{condition} {body}",
                    c.val(Timing),
                    c.val(Event)
                ));
            } else if pg && creating && !c.raw.is_empty() && base.rows[k].contains(c) {
                sql.push(c.raw.clone());
            } else if pg || !(creating && m == base && !m.ddl.is_empty()) {
                sql.push(index_sql(m, c, k == UNIQUE)?);
            }
        }
    }
    Ok(sql
        .into_iter()
        .map(|s| format!("{s};"))
        .collect::<Vec<_>>()
        .join("\n"))
}

#[cfg(test)]
mod tests {
    use super::{
        COL, Model, Postgres, Record, preview, read_builtin, type_sql, validate_modifiers,
    };
    use crate::schema::Prop::{Decimals, Length, Type};

    #[test]
    fn index_methods_validate_keys_before_writing() {
        use crate::schema::{
            IDX,
            Prop::{Columns, Method},
        };
        let mut model = Model::blank();
        let mut index = Record::new(IDX, "idx_example");
        index.put(Columns, "id");
        model.dialect = Some(super::MySql);
        model.mysql_engine = "INNODB".into();
        for method in ["FULLTEXT", "SPATIAL", "HASH"] {
            index.put(Method, method);
            assert!(super::index_sql(&model, &index, false).is_err());
        }
        model.dialect = Some(Postgres);
        assert!(super::index_sql(&model, &index, true).is_err());
        index.put(Columns, "id, name");
        assert!(super::index_sql(&model, &index, false).is_err());
        index.put(Method, "BRIN");
        assert!(
            super::index_sql(&model, &index, false)
                .unwrap()
                .ends_with(r#"USING BRIN ("id", "name")"#)
        );
    }

    #[test]
    fn pg_catalog_types_round_trip() {
        for (decl, ty, len, decimals, sql) in [
            (
                "character varying(512)",
                "VARCHAR",
                "512",
                "",
                "VARCHAR(512)",
            ),
            ("character varying", "VARCHAR", "", "", "VARCHAR"),
            ("character(12)", "CHAR", "12", "", "CHAR(12)"),
            ("numeric(3,1)", "NUMERIC", "3", "1", "NUMERIC(3,1)"),
            ("numeric(5,-2)", "NUMERIC", "5", "-2", "NUMERIC(5,-2)"),
            (
                "timestamp(0) with time zone",
                "TIMESTAMPTZ",
                "",
                "0",
                "TIMESTAMPTZ(0)",
            ),
            (
                "timestamp(3) with time zone",
                "TIMESTAMPTZ",
                "",
                "3",
                "TIMESTAMPTZ(3)",
            ),
            (
                "timestamp with time zone",
                "TIMESTAMPTZ",
                "",
                "",
                "TIMESTAMPTZ",
            ),
            (
                "timestamp(6) without time zone",
                "TIMESTAMP",
                "",
                "6",
                "TIMESTAMP(6)",
            ),
            ("time(2) with time zone", "TIMETZ", "", "2", "TIMETZ(2)"),
            ("time without time zone", "TIME", "", "", "TIME"),
            (
                "double precision",
                "DOUBLE PRECISION",
                "",
                "",
                "DOUBLE PRECISION",
            ),
        ] {
            let mut c = Record::new(COL, "field");
            read_builtin(&mut c, decl, true);
            assert_eq!(
                (c.val(Type), c.val(Length), c.val(Decimals)),
                (ty, len, decimals)
            );
            assert_eq!(type_sql(&c), sql);
            validate_modifiers(&c, true).unwrap();
        }
    }
    #[test]
    fn pg_rejects_invalid_modifiers_in_create_and_alter() {
        let mut m = Model::blank();
        m.name = "typed".into();
        m.dialect = Some(Postgres);
        m.rows[COL][1].put(Type, "TIMESTAMPTZ");
        let mut draft = m.clone();
        for value in ["7", "-1", "1.2", "2,1"] {
            draft.rows[COL][1].put(Decimals, value);
            assert!(preview(&draft, &m, false).is_err());
            assert!(preview(&draft, &m, true).is_err());
        }
    }
}
