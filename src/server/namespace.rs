//! Catalog entries live for one catalog snapshot. A background completion
//! can read a different schema without taking the editor's transaction lock.
use super::*;
use std::sync::OnceLock;

pub(crate) struct Namespace {
    source: Option<(Arc<Options>, Duration)>,
    cached: OnceLock<Option<Schema>>,
    #[cfg(test)]
    pub loads: std::sync::atomic::AtomicUsize,
}
impl Namespace {
    pub(crate) fn ready(schema: Schema) -> Self {
        Self {
            source: None,
            cached: OnceLock::from(Some(schema)),
            #[cfg(test)]
            loads: Default::default(),
        }
    }
    pub(super) fn lazy(options: Arc<Options>, timeout: Duration) -> Self {
        Self {
            source: Some((options, timeout)),
            cached: OnceLock::new(),
            #[cfg(test)]
            loads: Default::default(),
        }
    }
    // Only invoked by the background resolver. Cache unavailable namespaces
    // until Refresh as well, to avoid retrying on every keypress.
    pub(crate) fn get(&self, name: &str) -> Option<&Schema> {
        self.cached
            .get_or_init(|| {
                let (options, timeout) = self.source.as_ref()?;
                #[cfg(test)]
                self.loads.fetch_add(1, Ordering::Relaxed);
                let result = IO.block_on(async {
                    tokio::time::timeout(
                        (*timeout).min(Duration::from_secs(5)),
                        load(options, name),
                    )
                    .await
                });
                #[cfg(test)]
                if let Ok(Err(ref e)) = result {
                    eprintln!("metadata load failed: {e}");
                }
                result.ok()?.ok()
            })
            .as_ref()
    }
}

async fn load(options: &Options, name: &str) -> Result<Schema> {
    let mut schema = Schema::default();
    // Fixed, bound metadata query. Never send editor text to this connection.
    let query="SELECT c.table_name,t.table_type,c.column_name
        FROM information_schema.columns c
        JOIN information_schema.tables t ON t.table_schema=c.table_schema AND t.table_name=c.table_name
        WHERE c.table_schema=? ORDER BY c.table_name,c.ordinal_position";
    macro_rules! read_columns {
        ($connection:expr,$sql:expr) => {{
            let mut rows = sqlx::query($sql).bind(name).fetch($connection);
            let mut count = 0;
            while let Some(row) = rows.try_next().await? {
                // MySQL reports binary collations on INFORMATION_SCHEMA names,
                // and PostgreSQL uses domains. Decode the known UTF-8 payloads.
                let table: String = row.try_get_unchecked(0)?;
                let kind: &str = row.try_get_unchecked(1)?;
                let column: String = row.try_get_unchecked(2)?;
                count += 1;
                ensure!(count <= 100_000, "Namespace too large for completion");
                if !schema.columns.contains_key(&table) {
                    if kind == "VIEW" {
                        schema.views.push(table.clone())
                    } else {
                        schema.tables.push(table.clone())
                    }
                }
                schema.columns.entry(table).or_default().push(column);
            }
        }};
    }
    match options.dial().await? {
        Wire::My(mut c) => read_columns!(&mut c, query),
        Wire::Pg(mut c) => {
            let sql = query.replace("=?", "=$1");
            read_columns!(&mut c, &sql);
        }
    }
    Ok(schema)
}

#[cfg(test)]
mod tests {
    use super::Namespace;
    use crate::{
        Schema,
        sql::{Dialect, complete},
    };
    use std::sync::Arc;

    #[test]
    fn local_alias_never_requests_unrelated_metadata() {
        // An unresolved entry without credentials records attempts to
        // initialize its cache without making a real network connection.
        let remote = Arc::new(Namespace {
            source: None,
            cached: Default::default(),
            loads: Default::default(),
        });
        let mut schema = Schema::default();
        schema.columns.insert("items".into(), vec!["amount".into()]);
        schema.namespaces.insert("archive".into(), remote.clone());
        for text in [
            "SELECT l.| FROM items l JOIN archive.items r ON true",
            "WITH r AS (SELECT * FROM archive.items) SELECT l.| FROM items l JOIN r ON true",
            "SELECT * FROM items l LEFT JOIN archive.items r ON true ORDER BY l.|",
            "SELECT * FROM items l WHERE EXISTS (SELECT 1 FROM archive.items r WHERE l.|)",
            "SELECT t.| FROM (SELECT l.* FROM items l JOIN archive.items r ON true) t",
            "SELECT t.| FROM (SELECT r.id AS amount FROM archive.items r) t",
        ] {
            let got = complete(
                &text.replace('|', ""),
                text.find('|').unwrap(),
                Dialect::Pg,
                &schema,
                "public",
                false,
            )
            .unwrap();
            assert_eq!(got.items[0].insert, "amount");
            assert!(remote.cached.get().is_none(), "{text}");
        }
        let text = "SELECT * FROM archive.items r WHERE r.";
        let _ = complete(text, text.len(), Dialect::Pg, &schema, "public", false);
        assert!(remote.cached.get().is_some());
    }
}
