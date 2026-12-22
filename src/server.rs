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
pub use design::preview;
mod rows;
pub use rows::delete_sql;

static IO: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
});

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
    conn: Mutex<Wire>,
    pub version: String,
    pub databases: Vec<String>,
    pub schemas: Vec<String>,
    namespace: String,
    database: String,
    backend: u32,
    transaction: AtomicBool,
    timeout: Duration,
}
#[derive(Default)]
struct Data {
    cols: Vec<Column>,
    rows: Vec<Row>,
    affected: u64,
    pg_types: Vec<u32>,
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
impl Wire {
    // Both text protocols return the server representation, including exact decimals,
    // user-defined types and timestamps. Never round-trip these through f64.
    async fn fetch(&mut self, sql: &str) -> Result<Data> {
        let mut data = Data::default();
        let mut bytes = 0usize;
        let mut next = true;
        macro_rules! read {
            ($conn:expr,$bytes:ident,$oid:expr) => {
                let mut stream = sqlx::raw_sql(sql).fetch_many($conn);
                while let Some(item) = stream.try_next().await? {
                    match item {
                        sqlx::Either::Left(done) => {
                            if next {
                                data = Data::default();
                            }
                            data.affected = done.rows_affected();
                            next = true;
                        }
                        sqlx::Either::Right(row) => {
                            if next {
                                data = Data::default();
                                for c in row.columns() {
                                    data.cols.push(Column {
                                        name: c.name().into(),
                                        ty: c.type_info().name().to_owned(),
                                        ..Default::default()
                                    });
                                    data.pg_types.push(($oid)(c));
                                }
                                next = false;
                            }
                            ensure!(
                                data.rows.len() < 100_000,
                                "Result exceeds 100,000 rows. Add LIMIT or export a smaller range."
                            );
                            let mut values = Vec::with_capacity(row.len());
                            for i in 0..row.len() {
                                if row.try_get_raw(i)?.is_null() {
                                    values.push(None);
                                    continue;
                                }
                                let raw = $bytes(&row, i)?;
                                bytes += raw.len() + std::mem::size_of::<Option<String>>();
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
                read!(c, pg_bytes, |col: &sqlx::postgres::PgColumn| col
                    .type_info()
                    .oid()
                    .map_or(0, |id| id.0));
            }
        }
        Ok(data)
    }
    async fn describe(&mut self, sql: &str) -> Result<Vec<Column>> {
        macro_rules! describe {
            ($c:expr) => {
                $c.describe(sql)
                    .await?
                    .columns()
                    .iter()
                    .map(|c| Column {
                        name: c.name().into(),
                        ty: c.type_info().name().into(),
                        ..Default::default()
                    })
                    .collect()
            };
        }
        Ok(match self {
            Self::Pg(c) => describe!(c),
            Self::My(c) => describe!(c),
        })
    }
}

impl Server {
    pub fn connect(p: &Profile, t: &Target) -> Result<Self> {
        let timeout = Duration::from_secs(p.timeout());
        let port = p.port.parse::<u16>()?;
        let ssl = p.opt("SSL mode", "Preferred");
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
            conn: Mutex::new(conn),
            version,
            backend,
            databases,
            schemas,
            namespace,
            database: t.db.clone(),
            transaction: false.into(),
            timeout,
        })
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
        let mut c = self
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("Connection lost"))?;
        IO.block_on(c.describe(sql))
    }
    // Raw SQL transactions bypass SQLx's managed transaction depth. Keep the
    // editor controls in sync even if a later statement in the script fails.
    fn track_transaction(&self, sql: &str, success: bool) {
        if self.dialect == Postgres && sql.contains(';') {
            // In a standalone statement PostgreSQL starts the transaction at
            // statement_timestamp(). A failed explicit transaction rejects the probe.
            let open = self
                .raw("SELECT transaction_timestamp() <> statement_timestamp()")
                .map(|d| d.rows.first().is_some_and(|r| field(r, 0) == "t"))
                .unwrap_or(true);
            self.transaction.store(open, Ordering::Relaxed);
            return;
        }
        static TOKEN: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(
                r#"(?s)'(?:''|[^'])*'|"(?:""|[^"])*"|`(?:``|[^`])*`|/\*.*?\*/|--[^\n]*|#[^\n]*|;"#,
            )
            .unwrap()
        });
        let mut start = 0;
        for end in TOKEN
            .find_iter(sql)
            .filter(|m| m.as_str() == ";")
            .map(|m| m.start())
            .chain(std::iter::once(sql.len()))
        {
            let stmt = db::statement_start(&sql[start..end]);
            start = end + 1;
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
    pub fn may_write(&self, sql: &str) -> bool {
        let head = db::statement_start(sql).trim_end_matches(';');
        head.contains(';')
            || !matches!(
                head.split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_uppercase()
                    .as_str(),
                "SELECT" | "SHOW" | "EXPLAIN" | "DESCRIBE"
            )
    }
    fn verify_context(&self) -> Result<()> {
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
