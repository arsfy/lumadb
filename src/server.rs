//! One physical connection per workspace target. Never pool transaction state across tabs.
use super::*;
use crate::schema::{COL, FK, IDX, Model, Prop::*, Record, TRIGGER, UNIQUE};
use anyhow::{Context as _, Result, bail, ensure};
use db::{Column, DumpMode, Row};
use futures_util::TryStreamExt;
use sqlx::{
    Column as _, Connection as _, Executor as _, MySqlConnection, PgConnection, Row as _,
    TypeInfo as _, ValueRef as _,
    mysql::{MySqlConnectOptions, MySqlSslMode},
    postgres::{PgConnectOptions, PgSslMode},
};
use std::{
    sync::{LazyLock, Mutex},
    time::Duration,
};
mod design;
mod namespace;
pub use design::preview;
pub(crate) use design::temporal;
pub(crate) use namespace::Namespace;
mod rows;
pub(crate) use rows::GridMetadata;
pub use rows::delete_sql;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dialect {
    MySql,
    Postgres,
}
use Dialect::*;
enum Wire {
    My(MySqlConnection),
    Pg(PgConnection),
}
#[derive(Clone)]
enum Options {
    My(MySqlConnectOptions),
    Pg(PgConnectOptions),
}
impl Options {
    async fn dial(&self) -> Result<Wire> {
        Ok(match self {
            Self::My(o) => Wire::My(MySqlConnection::connect_with(o).await?),
            Self::Pg(o) => Wire::Pg(PgConnection::connect_with(o).await?),
        })
    }
}
pub struct Server {
    pub dialect: Dialect,
    options: Options,
    _tunnel: Option<tunnel::Tunnel>,
    conn: Arc<Mutex<Wire>>,
    pub(super) health: Arc<crate::reconnect::Health>,
    pub version: String,
    pub databases: Vec<String>,
    pub schemas: Vec<String>,
    namespace: String,
    database: String,
    backend: u32,
    transaction: AtomicBool,
    #[cfg(test)]
    pub(crate) requests: std::sync::atomic::AtomicUsize,
    timeout: Duration,
}
#[derive(Default)]
struct Data {
    previous: Vec<Data>,
    cols: Vec<Column>,
    rows: Vec<Row>,
    affected: u64,
    elapsed: f64,
}
impl Data {
    fn first(&self) -> Result<&str> {
        self.rows
            .first()
            .and_then(|r| r.first()?.as_deref())
            .context("Server returned no value")
    }
    fn names(self) -> Vec<String> {
        self.rows
            .into_iter()
            .filter_map(|r| r.into_iter().next().flatten())
            .collect()
    }
}
fn field(r: &Row, i: usize) -> &str {
    r.get(i).and_then(Option::as_deref).unwrap_or_default()
}
fn mysql_bytes(row: &sqlx::mysql::MySqlRow, i: usize) -> Result<&[u8]> {
    Ok(row.try_get_unchecked::<&[u8], _>(i)?)
}
fn pg_bytes(row: &sqlx::postgres::PgRow, i: usize) -> Result<&[u8]> {
    row.try_get_raw(i)?
        .as_bytes()
        .map_err(anyhow::Error::from_boxed)
}
fn mysql_binary(ty: &str) -> bool {
    matches!(
        ty.split('(').next(),
        Some("BIT" | "BINARY" | "VARBINARY" | "BLOB" | "TINYBLOB" | "MEDIUMBLOB" | "LONGBLOB")
    )
}
fn display_bytes(raw: &[u8]) -> String {
    match std::str::from_utf8(raw) {
        Ok(s) => s.to_owned(),
        Err(_) => format!(
            "0x{}",
            raw.iter().map(|b| format!("{b:02x}")).collect::<String>()
        ),
    }
}
fn result_column(name: &str, ty: &str, pg_oid: u32) -> Column {
    // Use the same SQL spelling as format_type for built-in expression results.
    let ty = if (1..16384).contains(&pg_oid) {
        let (base, suffix) = ty.strip_suffix("[]").map_or((ty, ""), |s| (s, "[]"));
        let sql = match base {
            "BOOL" => "BOOLEAN",
            "INT2" => "SMALLINT",
            "INT4" => "INTEGER",
            "INT8" => "BIGINT",
            "FLOAT4" => "REAL",
            "FLOAT8" => "DOUBLE PRECISION",
            "BPCHAR" => "CHAR",
            _ => base,
        };
        format!("{sql}{suffix}")
    } else {
        ty.into()
    };
    Column {
        name: name.into(),
        ty,
        pg_oid,
        ..Default::default()
    }
}
fn pg_oid(c: &sqlx::postgres::PgColumn) -> u32 {
    c.type_info().oid().map_or(0, |id| id.0)
}
struct WireFailure {
    cause: sqlx::Error,
    completed: Vec<Data>,
}
impl std::fmt::Display for WireFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.cause)
    }
}
impl std::fmt::Debug for WireFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}
impl std::error::Error for WireFailure {}
impl Wire {
    // Both text protocols return the server representation, including exact decimals,
    // user-defined types and timestamps. Never round-trip these through f64.
    async fn fetch(&mut self, sql: &str) -> Result<Data> {
        let mut data = Data::default();
        let mut bytes = 0usize;
        let mut completed = Vec::new();
        let mut started = Instant::now();
        let mut next = true;
        macro_rules! read {
            ($conn:expr,$bytes:ident,$oid:expr) => {
                let mut stream = sqlx::raw_sql(sql).fetch_many($conn);
                loop {
                    let item = match stream.try_next().await {
                        Ok(Some(item)) => item,
                        Ok(None) => break,
                        Err(e) => {
                            return Err(anyhow::Error::new(WireFailure {
                                cause: e,
                                completed,
                            }));
                        }
                    };
                    match item {
                        sqlx::Either::Left(done) => {
                            if next {
                                data = Data::default();
                            }
                            data.affected = done.rows_affected();
                            data.elapsed = started.elapsed().as_secs_f64() * 1000.;
                            started = Instant::now();
                            completed.push(std::mem::take(&mut data));
                            next = true;
                        }
                        sqlx::Either::Right(row) => {
                            if next {
                                data = Data::default();
                                for c in row.columns() {
                                    data.cols.push(result_column(
                                        c.name(),
                                        c.type_info().name(),
                                        ($oid)(c),
                                    ));
                                }
                                next = false;
                            }
                            ensure!(
                                data.rows.len() < 100_000,
                                "Result exceeds 100,000 rows. Add LIMIT or export a smaller range."
                            );
                            bytes += row.len() * std::mem::size_of::<Option<String>>();
                            ensure!(
                                bytes <= 64 * 1024 * 1024,
                                "Result exceeds 64 MB. Reduce the page size."
                            );
                            let mut values = Vec::with_capacity(row.len());
                            for i in 0..row.len() {
                                if row.try_get_raw(i)?.is_null() {
                                    values.push(None);
                                    continue;
                                }
                                let raw = $bytes(&row, i)?;
                                bytes += raw.len();
                                ensure!(
                                    bytes <= 64 * 1024 * 1024,
                                    "Result exceeds 64 MB. Reduce the page size."
                                );
                                values.push(Some(display_bytes(raw)));
                            }
                            data.rows.push(values);
                        }
                    }
                }
            };
        }
        match self {
            Self::My(c) => {
                read!(c, mysql_bytes, |_: &sqlx::mysql::MySqlColumn| 0);
            }
            Self::Pg(c) => {
                read!(c, pg_bytes, pg_oid);
            }
        }
        if next {
            data = completed.pop().unwrap_or_default();
        }
        data.previous = completed;
        Ok(data)
    }
    async fn describe(&mut self, sql: &str) -> Result<Vec<Column>> {
        macro_rules! describe {
            ($c:expr, $oid:expr) => {
                $c.describe(sql)
                    .await?
                    .columns()
                    .iter()
                    .map(|c| result_column(c.name(), c.type_info().name(), ($oid)(c)))
                    .collect()
            };
        }
        Ok(match self {
            Self::Pg(c) => describe!(c, pg_oid),
            Self::My(c) => describe!(c, |_: &sqlx::mysql::MySqlColumn| 0),
        })
    }
}

impl Server {
    pub fn connect(p: &Profile, t: &Target) -> Result<Self> {
        let timeout = Duration::from_secs(p.timeout());
        let port = p.port.parse::<u16>()?;
        let ssl = p.opt("SSL mode", "Preferred");
        let tunnel = tunnel::Tunnel::start(p, port)?;
        let (dialect, options, namespace) = match p.kind.as_str() {
            "PostgreSQL" => {
                let mode = match ssl {
                    "Disabled" => PgSslMode::Disable,
                    "Preferred" => PgSslMode::Prefer,
                    "Required" => PgSslMode::Require,
                    "Verify CA" => PgSslMode::VerifyCa,
                    "Verify Full" => PgSslMode::VerifyFull,
                    _ => bail!("Unknown SSL mode"),
                };
                let options = PgConnectOptions::new_without_pgpass()
                    .host(&p.host)
                    .port(port)
                    .username(&p.user)
                    .password(&p.password)
                    .database(&t.db)
                    .ssl_mode(mode);
                let options = if let Some(tunnel) = &tunnel {
                    options.socket(tunnel.directory())
                } else {
                    options
                };
                (Postgres, Options::Pg(options), t.schema_name(p).to_string())
            }
            "MySQL" => {
                let mode = match ssl {
                    "Disabled" => MySqlSslMode::Disabled,
                    "Preferred" => MySqlSslMode::Preferred,
                    "Required" => MySqlSslMode::Required,
                    "Verify CA" => MySqlSslMode::VerifyCa,
                    "Verify Full" => MySqlSslMode::VerifyIdentity,
                    _ => bail!("Unknown SSL mode"),
                };
                let options = MySqlConnectOptions::new()
                    .host(&p.host)
                    .port(port)
                    .username(&p.user)
                    .password(&p.password)
                    .database(&t.db)
                    .charset(p.opt("Character Set", "utf8mb4"))
                    .ssl_mode(mode);
                let options = if let Some(tunnel) = &tunnel {
                    options.socket(&tunnel.socket)
                } else {
                    options
                };
                (MySql, Options::My(options), t.db.clone())
            }
            _ => bail!("Unsupported database driver"),
        };
        let mut conn = IO
            .block_on(async { tokio::time::timeout(timeout, options.dial()).await })
            .context("Connection timed out")??;
        let (init,info,list) = match dialect {
            Postgres => (
                format!("SET standard_conforming_strings=on; SET search_path TO {};", ident(&namespace)),
                "SELECT current_setting('server_version'),pg_backend_pid()",
                "SELECT datname FROM pg_database WHERE datallowconn AND NOT datistemplate
                 AND has_database_privilege(datname,'CONNECT') ORDER BY 1"
            ),
            MySql => (
                "SET SESSION sql_mode=CONCAT_WS(',',NULLIF(@@sql_mode,''),'ANSI_QUOTES','NO_BACKSLASH_ESCAPES')".into(),
                "SELECT VERSION(),CONNECTION_ID()",
                "SHOW DATABASES"
            )
        };
        IO.block_on(conn.fetch(&init))?;
        let lock_timeout = match dialect {
            Postgres => format!("SET lock_timeout='{}s'", timeout.as_secs()),
            MySql => format!("SET SESSION innodb_lock_wait_timeout={}", timeout.as_secs()),
        };
        IO.block_on(conn.fetch(&lock_timeout))?;
        let info = IO.block_on(conn.fetch(info))?;
        let version = info.first()?.to_owned();
        let backend = field(&info.rows[0], 1).parse()?;
        let databases = IO.block_on(conn.fetch(list))?.names();
        let schemas = if dialect == Postgres {
            let names = IO.block_on(conn.fetch(
                "SELECT schema_name FROM information_schema.schemata
                 WHERE schema_name NOT LIKE 'pg_toast%' AND schema_name NOT LIKE 'pg_temp_%' ORDER BY 1"
            ))?.names();
            ensure!(
                names.contains(&namespace),
                "Schema {namespace} does not exist or is not accessible"
            );
            names
        } else {
            vec![]
        };
        Ok(Self {
            dialect,
            options,
            _tunnel: tunnel,
            conn: Arc::new(Mutex::new(conn)),
            health: Default::default(),
            version,
            backend,
            databases,
            schemas,
            namespace,
            database: t.db.clone(),
            transaction: false.into(),
            #[cfg(test)]
            requests: Default::default(),
            timeout,
        })
    }
    pub(super) fn ping_task(&self) -> impl FnOnce() -> bool + Send + use<> {
        let weak = Arc::downgrade(&self.conn);
        let timeout = self.timeout.min(Duration::from_secs(5));
        move || {
            let Some(conn) = weak.upgrade() else {
                return true;
            };
            // Skip a connection that was checked out after scheduling the probe.
            let Ok(mut wire) = conn.try_lock() else {
                return true;
            };
            IO.block_on(async {
                matches!(
                    tokio::time::timeout(timeout, async {
                        match &mut *wire {
                            Wire::My(c) => c.ping().await,
                            Wire::Pg(c) => c.ping().await,
                        }
                    })
                    .await,
                    Ok(Ok(()))
                )
            })
        }
    }
    pub fn details(&self) -> Result<Vec<(&'static str, String)>> {
        let (sql, labels): (_, &[&str]) = match self.dialect {
            Postgres => (
                "SELECT pg_get_userbyid(d.datdba), d.datcollate, d.datctype, t.spcname, pg_encoding_to_char(d.encoding), d.datconnlimit, current_schema() FROM pg_database d JOIN pg_tablespace t ON t.oid=d.dattablespace WHERE d.datname=current_database()",
                &[
                    "Owner",
                    "Collation Order",
                    "Character Classification",
                    "Tablespace",
                    "Encoding",
                    "Connection Limit",
                    "Schema",
                ],
            ),
            MySql => (
                "SELECT @@character_set_database, @@collation_database",
                &["Character Set", "Collation"],
            ),
        };
        let data = self.raw(sql)?;
        let values = data
            .rows
            .first()
            .context("No database information returned")?;
        Ok(labels
            .iter()
            .enumerate()
            .map(|(i, &k)| (k, field(values, i).to_owned()))
            .collect())
    }
    pub fn in_transaction(&self) -> bool {
        self.transaction.load(Ordering::Relaxed)
    }
    fn raw(&self, sql: &str) -> Result<Data> {
        self.run(sql, &AtomicBool::new(false))
    }
    fn run(&self, sql: &str, cancel: &AtomicBool) -> Result<Data> {
        #[cfg(test)]
        self.requests.fetch_add(1, Ordering::Relaxed);
        ensure!(!cancel.load(Ordering::Relaxed), "Query cancelled");
        let mut c = self
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("Connection lost"))?;
        IO.block_on(async {
            let mut query = std::pin::pin!(c.fetch(sql));
            let started = Instant::now();
            loop {
                tokio::select! {
                    result = &mut query => return result,
                    _ = tokio::time::sleep(Duration::from_millis(60)) => {}
                }
                let stopped = cancel.load(Ordering::Relaxed);
                if !stopped && started.elapsed() <= self.timeout {
                    continue;
                }
                let cancel_sql = match self.dialect {
                    Postgres => format!("SELECT pg_cancel_backend({})", self.backend),
                    MySql => format!("KILL QUERY {}", self.backend),
                };
                let grace = Duration::from_secs(5);
                let mut control = tokio::time::timeout(grace, self.options.dial())
                    .await
                    .context("Could not connect to cancel the query")??;
                tokio::time::timeout(grace, control.fetch(&cancel_sql))
                    .await
                    .context("Cancellation timed out")??;
                // Drain the response before making this physical connection available again.
                let _ = tokio::time::timeout(grace, &mut query).await;
                bail!(if stopped {
                    "Query cancelled"
                } else {
                    "Query timed out"
                })
            }
        })
    }
    fn describe(&self, sql: &str) -> Result<Vec<Column>> {
        #[cfg(test)]
        self.requests.fetch_add(1, Ordering::Relaxed);
        let mut c = self
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("Connection lost"))?;
        IO.block_on(c.describe(sql))
    }
    // Raw SQL transactions bypass SQLx's managed transaction depth. Keep the
    // editor controls in sync even if a later statement in the script fails.
    fn track_transaction(&self, sql: &str, success: bool) {
        let spans = sql::statements(sql, self.editor_dialect());
        if self.dialect == Postgres && spans.len() > 1 {
            if !self.may_write(sql) {
                return;
            }
            // In a standalone statement PostgreSQL starts the transaction at
            // statement_timestamp(). A failed explicit transaction rejects the probe.
            let open = self
                .raw("SELECT transaction_timestamp() <> statement_timestamp()")
                .map(|d| d.rows.first().is_some_and(|r| field(r, 0) == "t"))
                .unwrap_or(true);
            self.transaction.store(open, Ordering::Relaxed);
            return;
        }
        for span in spans {
            let stmt = db::statement_start(&sql[span])
                .trim_end_matches(';')
                .trim_end();
            let mut words = stmt.split_whitespace();
            let head = words.next().unwrap_or("").to_ascii_uppercase();
            let opens = matches!(head.as_str(), "BEGIN" | "START");
            let closes = matches!(head.as_str(), "COMMIT" | "END" | "ABORT")
                || (head == "ROLLBACK" && !words.any(|w| w.eq_ignore_ascii_case("TO")))
                || (self.dialect == MySql && self.may_ddl(stmt));
            if opens || (success && closes) {
                let chained = stmt.to_ascii_uppercase().ends_with("AND CHAIN");
                self.transaction.store(opens || chained, Ordering::Relaxed);
            }
        }
    }
    fn editor_dialect(&self) -> sql::Dialect {
        if self.dialect == Postgres {
            sql::Dialect::Pg
        } else {
            sql::Dialect::My
        }
    }
    pub fn may_write(&self, sql: &str) -> bool {
        sql::statements(sql, self.editor_dialect()).iter().any(|r| {
            !matches!(
                db::statement_start(&sql[r.clone()])
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_uppercase()
                    .as_str(),
                "SELECT" | "SHOW" | "EXPLAIN" | "DESCRIBE"
            )
        })
    }
    pub(crate) fn verify_context(&self) -> Result<()> {
        let valid = match self.dialect {
            MySql => {
                let d = self.raw("SELECT DATABASE(),@@session.sql_mode")?;
                let mode = field(&d.rows[0], 1);
                d.first()? == self.database
                    && mode.contains("ANSI_QUOTES")
                    && mode.contains("NO_BACKSLASH_ESCAPES")
            }
            Postgres => {
                let d=self.raw("SELECT current_database(),current_schema(),current_setting('standard_conforming_strings')")?;
                d.first()? == self.database
                    && field(&d.rows[0], 1) == self.namespace
                    && field(&d.rows[0], 2) == "on"
            }
        };
        ensure!(
            valid,
            "Database, schema or quoting mode changed. Reconnect before continuing."
        );
        Ok(())
    }
    pub fn batch(&self, sql: &str) -> Result<()> {
        self.verify_context()?;
        if self.dialect == MySql && self.may_ddl(sql) {
            ensure!(
                !self.in_transaction(),
                "MySQL DDL implicitly commits. Finish the transaction first."
            );
            self.raw(sql)?;
        } else {
            self.atomic(|| self.raw(sql).map(|_| ()))?
        }
        Ok(())
    }
    fn may_ddl(&self, sql: &str) -> bool {
        matches!(
            db::statement_start(sql)
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_uppercase()
                .as_str(),
            "ALTER" | "CREATE" | "DROP" | "RENAME" | "TRUNCATE"
        )
    }
    fn atomic<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        let nested = self.in_transaction();
        self.raw(if nested {
            "SAVEPOINT lumadb_write"
        } else {
            "BEGIN"
        })?;
        let result = f();
        match result {
            Ok(v) => {
                self.raw(if nested {
                    "RELEASE SAVEPOINT lumadb_write"
                } else {
                    "COMMIT"
                })?;
                Ok(v)
            }
            Err(e) => {
                let _ = self.raw(if nested {
                    "ROLLBACK TO SAVEPOINT lumadb_write; RELEASE SAVEPOINT lumadb_write"
                } else {
                    "ROLLBACK"
                });
                Err(e)
            }
        }
    }
}

impl Server {
    pub fn database_command(&self, sql: &str) -> Result<()> {
        ensure!(!self.in_transaction(), "Finish the transaction first");
        self.verify_context()?;
        self.raw(sql)?;
        Ok(())
    }
}

#[cfg(test)]
mod result_tests {
    use super::{Output, Page, result_column};
    #[test]
    fn pg_expression_types_and_values_preserve_wire_data() {
        let out = Output {
            cols: vec![
                result_column("flag", "BOOL", 16),
                result_column("text", "TEXT", 25),
                result_column("array", "INT4[]", 1007),
                result_column("amount", "NUMERIC", 1700),
            ],
            rows: vec![
                vec![
                    Some("t".into()),
                    Some("f".into()),
                    Some("{1,2}".into()),
                    Some("98765432109876.3210".into()),
                ],
                vec![Some("f".into()), None, None, None],
            ],
            ..Default::default()
        };
        assert_eq!(out.cols[0].ty, "BOOLEAN");
        assert_eq!(out.cols[2].ty, "INTEGER[]");
        assert_eq!(out.visible(0, 0), "true");
        assert_eq!(out.visible(1, 0), "false");
        assert_eq!(out.visible(0, 1), "f");
        assert_eq!(out.visible(1, 1), "NULL");
        assert_eq!(out.visible(0, 3), "98765432109876.3210");
        assert_eq!(out.rows[0][0].as_deref(), Some("t"));
        assert_eq!(result_column("custom", "INT8", 17001).ty, "INT8");
    }

    #[test]
    fn local_pg_bigint_pages_sort_without_rounding() {
        let mut out = Output {
            cols: vec![result_column("n", "INT8", 20)],
            rows: ["9007199254740993", "9007199254740992", "9"]
                .map(|n| vec![Some(n.into())])
                .into(),
            ..Default::default()
        };
        let page = Page {
            size: 2,
            sort: vec![(0, false)],
            ..Default::default()
        };
        out.refine(page.clone());
        assert_eq!(out.visible(0, 0), "9");
        assert_eq!(out.visible(1, 0), "9007199254740992");
        out.refine(Page { index: 1, ..page });
        assert_eq!(out.visible(0, 0), "9007199254740993");
    }
}
