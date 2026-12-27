//! Only local application state uses SQLCipher. User databases use independent connections.
use super::{PROVIDERS, Profile, Settings};
use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::{
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const SCHEMA: &str = "
CREATE TABLE preferences (id INTEGER PRIMARY KEY CHECK(id=1),dark INTEGER,dense INTEGER,font REAL,sidebar REAL,page_size INTEGER,revision INTEGER NOT NULL);
CREATE TABLE profiles (id INTEGER PRIMARY KEY,name TEXT,engine TEXT,host TEXT,port TEXT,username TEXT,password TEXT,group_name TEXT);
CREATE TABLE databases (profile INTEGER,position INTEGER,name TEXT,PRIMARY KEY(profile,position));
CREATE TABLE options (profile INTEGER,name TEXT,value TEXT,PRIMARY KEY(profile,name));
CREATE TABLE ssh (profile INTEGER PRIMARY KEY,enabled INTEGER,host TEXT,port TEXT,username TEXT,identity_file TEXT,password TEXT,accept_new INTEGER);
CREATE TABLE groups (position INTEGER PRIMARY KEY,name TEXT);
CREATE TABLE saved_queries (target TEXT,name TEXT,sql TEXT,PRIMARY KEY(target,name));
CREATE TABLE table_groups (target TEXT,name TEXT,PRIMARY KEY(target,name));
CREATE TABLE group_members (target TEXT,name TEXT,position INTEGER,member TEXT,PRIMARY KEY(target,name,position));
CREATE TABLE widths (name TEXT PRIMARY KEY,width REAL);
CREATE TABLE legacy (original BLOB);
PRAGMA user_version=1;";

#[derive(Default)]
pub struct Store {
    db: Option<Connection>,
    revision: i64,
    pub error: Option<String>,
}
fn folder() -> Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .context("Home directory unavailable")?;
    Ok(PathBuf::from(home).join(if cfg!(target_os = "macos") {
        "Library/Application Support/LumaDB"
    } else {
        ".config/lumadb"
    }))
}
fn system_key(entry: &keyring::Entry, create: bool) -> Result<Zeroizing<Vec<u8>>> {
    match entry.get_secret() {
        Ok(key) => {
            ensure!(
                key.len() == 32,
                "Invalid LumaDB key in system credential store"
            );
            Ok(Zeroizing::new(key))
        }
        Err(keyring::Error::NoEntry) if create => {
            let mut key = Zeroizing::new(vec![0u8; 32]);
            getrandom::fill(&mut key)
                .map_err(|_| anyhow::anyhow!("Unable to generate a storage key"))?;
            entry.set_secret(&key)?;
            let saved = Zeroizing::new(entry.get_secret()?);
            ensure!(saved == key, "Storage key verification failed");
            Ok(key)
        }
        Err(e) => Err(e).context("Cannot unlock LumaDB. Check the system credential store"),
    }
}
fn system_open(dir: &Path) -> Result<Store> {
    fs::create_dir_all(dir)?;
    // Serialize key creation across processes before checking for a missing
    // credential. Never replace the key for an existing workspace.
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("workspace.lock"))?;
    lock.try_lock()
        .context("Workspace is being unlocked by another process")?;
    let path = dir.join("workspace.sqlite3");
    let entry = keyring::Entry::new("app.lumadb.workspace", "sqlcipher-v1")?;
    let key = system_key(&entry, !path.try_exists()?)?;
    Store::open(&path, &key)
}
impl Store {
    pub fn startup() -> (Self, Settings) {
        if cfg!(test) {
            return Default::default();
        }
        Self::load().unwrap_or_else(|e| {
            (
                Self {
                    error: Some(format!("{e:#}")),
                    ..Default::default()
                },
                Settings::default(),
            )
        })
    }
    fn load() -> Result<(Self, Settings)> {
        let dir = folder()?;
        let old = dir.join("connections.json");
        if dir.join("workspace.sqlite3").try_exists()? || old.try_exists()? {
            let mut store = system_open(&dir)?;
            let settings = store.restore(&old)?;
            return Ok((store, settings));
        }
        // Do not create a key or a database just to display the empty workspace.
        let old = fs::read(dir.join("workspace.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Settings>(&b).ok())
            .unwrap_or_default();
        Ok((
            Self::default(),
            Settings {
                font: old.font,
                dark: old.dark,
                dense: old.dense,
                sidebar: old.sidebar,
                limit: old.limit.clamp(1, 10000),
                ..Default::default()
            },
        ))
    }
    #[cfg(test)]
    pub fn isolated(path: &Path) -> Result<(Self, Settings)> {
        let store = Self::open(path, &[42; 32])?;
        let s = store.read()?;
        Ok((store, s))
    }
    fn open(path: &Path, key: &[u8]) -> Result<Self> {
        ensure!(key.len() == 32, "Expected a 256-bit storage key");
        let db = Connection::open(path)?;
        let mut raw = Zeroizing::new(String::with_capacity(67));
        raw.push_str("x'");
        for byte in key {
            write!(raw, "{byte:02x}")?;
        }
        raw.push('\'');
        db.pragma_update(None, "key", raw.as_str())?;
        let version: String = db
            .query_row("PRAGMA cipher_version", [], |r| r.get(0))
            .context("SQLCipher unavailable")?;
        ensure!(!version.is_empty(), "SQLCipher unavailable");
        let schema: i64 = db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .context("Cannot decrypt local workspace")?;
        db.execute_batch("PRAGMA temp_store=MEMORY; PRAGMA secure_delete=ON;")?;
        match schema {
            0 => {
                let tx = db.unchecked_transaction()?;
                tx.execute_batch(SCHEMA)?;
                tx.commit()?;
            }
            1 => {}
            _ => bail!("Unsupported workspace version {schema}"),
        }
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS connection_order(profile INTEGER PRIMARY KEY, position INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS table_order(target TEXT PRIMARY KEY, payload TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS sidebar_state(
            id INTEGER PRIMARY KEY CHECK(id=1), collapsed_groups TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS query_history(
            endpoint TEXT NOT NULL, db TEXT NOT NULL, namespace TEXT NOT NULL,
            revision INTEGER NOT NULL, payload TEXT NOT NULL, PRIMARY KEY(endpoint,db,namespace));
            CREATE TABLE IF NOT EXISTS ai_settings(
            id INTEGER PRIMARY KEY CHECK(id=1),enabled INTEGER NOT NULL,
            endpoint TEXT NOT NULL,api_key TEXT NOT NULL,model TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS sql_snippets(
            prefix TEXT PRIMARY KEY, body TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS update_settings(
            id INTEGER PRIMARY KEY CHECK(id=1), payload TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS workspace_tabs(
            id INTEGER PRIMARY KEY CHECK(id=1), payload TEXT NOT NULL, revision INTEGER NOT NULL)",
        )?;
        let revision = db.query_row(
            "SELECT coalesce(max(revision),0) FROM preferences",
            [],
            |r| r.get(0),
        )?;
        Ok(Self {
            db: Some(db),
            revision,
            error: None,
        })
    }
    fn restore(&mut self, old: &Path) -> Result<Settings> {
        if self.revision == 0 && old.try_exists()? {
            let bytes = fs::read(old)?;
            let s: Settings =
                serde_json::from_slice(&bytes).context("Cannot read connections.json")?;
            validate(&s)?;
            self.write(&s, Some(&bytes))?;
        }
        let db = self.db.as_ref().unwrap();
        let s = self.read()?;
        // Preserve the exact legacy bytes inside the encrypted store. Only retire
        // the old file after the transaction commits and the contents match.
        if old.try_exists()? {
            let bytes = fs::read(old)?;
            let migrated: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM legacy WHERE original=?1)",
                [&bytes],
                |r| r.get(0),
            )?;
            if migrated {
                fs::remove_file(old)
                    .context("Migrated connections but could not retire the plaintext file")?;
            }
        }
        Ok(s)
    }
    pub(super) fn tabs(&self) -> Result<Option<(String, i64)>> {
        let Some(db) = &self.db else { return Ok(None) };
        Ok(db
            .query_row(
                "SELECT payload,revision FROM workspace_tabs WHERE id=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }
    pub(super) fn save_tabs(&self, payload: &str, revision: Option<i64>) -> Result<Option<i64>> {
        let Some(db) = &self.db else { return Ok(None) };
        let rev = db
            .query_row(
                "INSERT INTO workspace_tabs(id,payload,revision)
             SELECT 1,?1,random() WHERE (SELECT revision FROM preferences WHERE id=1)=?2
             ON CONFLICT(id) DO UPDATE SET payload=excluded.payload,revision=excluded.revision
             WHERE workspace_tabs.revision=?3 RETURNING revision",
                params![payload, self.revision, revision],
                |r| r.get(0),
            )
            .context("Unable to save tabs. Check whether another window changed the workspace.")?;
        Ok(Some(rev))
    }
    pub fn save(&mut self, s: &Settings) -> Result<()> {
        if let Some(error) = &self.error {
            bail!("{error}");
        }
        if self.db.is_none() {
            if cfg!(test) {
                return Ok(());
            }
            let store = system_open(&folder()?)?;
            ensure!(
                store.revision == 0,
                "Workspace changed in another window. Reopen LumaDB."
            );
            *self = store;
        }
        self.write(s, None)
    }
    fn write_group_state(db: &Connection, s: &Settings) -> Result<()> {
        db.execute(
            "INSERT OR REPLACE INTO sidebar_state(id,collapsed_groups) VALUES(1,?)",
            [serde_json::to_string(&s.collapsed_groups)?],
        )?;
        Ok(())
    }
    // Folding a group shouldn't rewrite connections, secrets and saved queries.
    pub(super) fn save_group_state(&mut self, s: &Settings) -> Result<()> {
        if self.revision == 0 {
            return self.save(s);
        }
        let tx = self
            .db
            .as_mut()
            .unwrap()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(
            tx.execute(
                "UPDATE preferences SET revision=revision+1 WHERE id=1 AND revision=?",
                [self.revision]
            )? == 1,
            "Workspace changed in another window. Reopen LumaDB."
        );
        Self::write_group_state(&tx, s)?;
        tx.commit()?;
        self.revision += 1;
        Ok(())
    }
    fn write(&mut self, s: &Settings, legacy: Option<&[u8]>) -> Result<()> {
        validate(s)?;
        let tx = self
            .db
            .as_mut()
            .unwrap()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let revision: i64 = tx.query_row(
            "SELECT coalesce(max(revision),0) FROM preferences",
            [],
            |r| r.get(0),
        )?;
        ensure!(
            revision == self.revision,
            "Workspace changed in another window. Reopen LumaDB."
        );
        tx.execute_batch(
            "DELETE FROM sql_snippets; DELETE FROM profiles; DELETE FROM databases; DELETE FROM options;
             DELETE FROM ssh; DELETE FROM connection_order; DELETE FROM groups; DELETE FROM saved_queries;
             DELETE FROM table_order; DELETE FROM table_groups; DELETE FROM group_members; DELETE FROM widths;",
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO preferences VALUES(1,?,?,?,?,?,?)",
            params![s.dark, s.dense, s.font, s.sidebar, s.limit, revision + 1],
        )?;
        for (prefix, body) in &s.snippets {
            tx.execute(
                "INSERT INTO sql_snippets(prefix,body) VALUES(?,?)",
                params![prefix, body],
            )?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO update_settings(id,payload) VALUES(1,?)",
            [serde_json::to_string(&s.updates)?],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO ai_settings(id,enabled,endpoint,api_key,model) VALUES(1,?,?,?,?)",
            params![s.ai.enabled, s.ai.endpoint, s.ai.key, s.ai.model],
        )?;
        if let Some(bytes) = legacy {
            tx.execute("INSERT INTO legacy VALUES(?)", [bytes])?;
        }
        for (i, p) in s.profiles.iter().enumerate() {
            tx.execute(
                "INSERT INTO profiles VALUES(?,?,?,?,?,?,?,?)",
                params![
                    i, p.name, p.kind, p.host, p.port, p.user, p.password, p.group
                ],
            )?;
            if let Some(position) = p.sidebar_position {
                tx.execute(
                    "INSERT INTO connection_order VALUES(?,?)",
                    params![i, position],
                )?;
            }
            for (j, n) in p.databases.iter().enumerate() {
                tx.execute("INSERT INTO databases VALUES(?,?,?)", params![i, j, n])?;
            }
            for (k, v) in &p.options {
                tx.execute("INSERT INTO options VALUES(?,?,?)", params![i, k, v])?;
            }
            let t = &p.ssh;
            tx.execute(
                "INSERT INTO ssh VALUES(?,?,?,?,?,?,?,?)",
                params![
                    i,
                    t.enabled,
                    t.host,
                    t.port,
                    t.user,
                    t.identity,
                    t.password,
                    t.accept_new
                ],
            )?;
        }
        Self::write_group_state(&tx, s)?;
        for (i, n) in s.groups.iter().enumerate() {
            tx.execute("INSERT INTO groups VALUES(?,?)", params![i, n])?;
        }
        for (target, queries) in &s.saved {
            for (name, sql) in queries {
                tx.execute(
                    "INSERT INTO saved_queries VALUES(?,?,?)",
                    params![target, name, sql],
                )?;
            }
        }
        for (target, order) in &s.table_order {
            tx.execute(
                "INSERT INTO table_order(target,payload) VALUES(?,?)",
                params![target, serde_json::to_string(order)?],
            )?;
        }
        for (target, groups) in &s.table_groups {
            for (name, members) in groups {
                tx.execute(
                    "INSERT INTO table_groups VALUES(?,?)",
                    params![target, name],
                )?;
                for (i, n) in members.iter().enumerate() {
                    tx.execute(
                        "INSERT INTO group_members VALUES(?,?,?,?)",
                        params![target, name, i, n],
                    )?;
                }
            }
        }
        for (name, width) in &s.widths {
            tx.execute("INSERT INTO widths VALUES(?,?)", params![name, width])?;
        }
        tx.commit()?;
        self.revision += 1;
        Ok(())
    }
    fn read(&self) -> Result<Settings> {
        let db = self.db.as_ref().unwrap();
        if self.revision == 0 {
            return Ok(Settings::default());
        }
        let mut s = db.query_row(
            "SELECT dark,dense,font,sidebar,page_size FROM preferences WHERE id=1",
            [],
            |r| {
                Ok(Settings {
                    dark: r.get(0)?,
                    dense: r.get(1)?,
                    font: r.get(2)?,
                    sidebar: r.get(3)?,
                    limit: r.get::<_, usize>(4)?.clamp(1, 10000),
                    ..Default::default()
                })
            },
        )?;
        if let Some(json) = db
            .query_row("SELECT payload FROM update_settings WHERE id=1", [], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
        {
            s.updates = serde_json::from_str(&json)?;
        }
        s.snippets = db
            .prepare("SELECT prefix,body FROM sql_snippets")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        s.ai = db
            .query_row(
                "SELECT enabled,endpoint,api_key,model FROM ai_settings WHERE id=1",
                [],
                |r| {
                    Ok(crate::ai::Config {
                        enabled: r.get(0)?,
                        endpoint: r.get(1)?,
                        key: r.get(2)?,
                        model: r.get(3)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default();
        let mut profiles = db.prepare(
            "SELECT id,name,engine,host,port,username,password,group_name,position
             FROM profiles LEFT JOIN connection_order ON profile=id ORDER BY id",
        )?;
        let mut rows = profiles.query([])?;
        while let Some(r) = rows.next()? {
            let id: usize = r.get(0)?;
            ensure!(id == s.profiles.len(), "Missing connection record");
            let databases = db
                .prepare("SELECT name FROM databases WHERE profile=? ORDER BY position")?
                .query_map([id], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let options = db
                .prepare("SELECT name,value FROM options WHERE profile=?")?
                .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let ssh = db.query_row(
                "SELECT enabled,host,port,username,identity_file,password,accept_new FROM ssh WHERE profile=?",
                [id],
                |r| Ok(super::tunnel::Ssh {
                    enabled:r.get(0)?,
                    host:r.get(1)?,
                    port:r.get(2)?,
                    user:r.get(3)?,
                    identity:r.get(4)?,
                    password:r.get(5)?,
                    accept_new:r.get(6)?,
                }),
            )?;
            s.profiles.push(Profile {
                name: r.get(1)?,
                kind: r.get(2)?,
                host: r.get(3)?,
                port: r.get(4)?,
                user: r.get(5)?,
                password: r.get(6)?,
                group: r.get(7)?,
                sidebar_position: r.get(8)?,
                databases,
                options,
                ssh,
                online: false,
                #[cfg(test)]
                fixture: false,
            });
        }
        if let Some(json) = db
            .query_row(
                "SELECT collapsed_groups FROM sidebar_state WHERE id=1",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            s.collapsed_groups = serde_json::from_str(&json)?;
        }
        s.groups = db
            .prepare("SELECT name FROM groups ORDER BY position")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        s.widths = db
            .prepare("SELECT name,width FROM widths")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut queries = db.prepare("SELECT target,name,sql FROM saved_queries")?;
        let mut rows = queries.query([])?;
        while let Some(r) = rows.next()? {
            s.saved
                .entry(r.get(0)?)
                .or_default()
                .insert(r.get(1)?, r.get(2)?);
        }
        let mut orders = db.prepare("SELECT target,payload FROM table_order")?;
        let mut rows = orders.query([])?;
        while let Some(r) = rows.next()? {
            s.table_order
                .insert(r.get(0)?, serde_json::from_str(&r.get::<_, String>(1)?)?);
        }
        let mut groups = db.prepare("SELECT target,name FROM table_groups")?;
        let mut rows = groups.query([])?;
        while let Some(r) = rows.next()? {
            let (target, name): (String, String) = (r.get(0)?, r.get(1)?);
            let members = db
                .prepare(
                    "SELECT member FROM group_members WHERE target=? AND name=? ORDER BY position",
                )?
                .query_map([&target, &name], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            s.table_groups
                .entry(target)
                .or_default()
                .insert(name, members);
        }
        validate(&s)?;
        Ok(s)
    }
}
fn validate(s: &Settings) -> Result<()> {
    ensure!(
        s.profiles.iter().all(
            |p| !p.databases.is_empty() && PROVIDERS.iter().any(|(name, _, _)| *name == p.kind)
        ),
        "Invalid connection metadata"
    );
    Ok(())
}

// Profile positions change on removal. Scope histories to connection identity
// without including passwords or key material in the lookup key.
pub(super) fn endpoint(p: &Profile) -> String {
    serde_json::to_string(&(
        &p.name,
        &p.kind,
        &p.host,
        &p.port,
        &p.user,
        p.opt("Database file", ""),
        p.ssh
            .enabled
            .then_some((&p.ssh.host, &p.ssh.port, &p.ssh.user)),
    ))
    .unwrap()
}
fn namespace<'a>(p: &'a Profile, t: &'a super::Target) -> &'a str {
    if p.kind == "PostgreSQL" {
        t.schema_name(p)
    } else {
        ""
    }
}
impl Store {
    pub fn history(
        &self,
        p: &Profile,
        t: &super::Target,
    ) -> Result<Option<(i64, Vec<super::Entry>)>> {
        let Some(db) = &self.db else { return Ok(None) };
        let row=db.query_row("SELECT revision,payload FROM query_history WHERE endpoint=? AND db=? AND namespace=?",
            params![endpoint(p),t.db,namespace(p,t)],|r|Ok((r.get(0)?,r.get::<_,String>(1)?))).optional()?;
        row.map(|(rev, payload)| Ok((rev, serde_json::from_str(&payload)?)))
            .transpose()
    }
    pub fn remove_history(&self, p: &Profile, name: Option<&str>) -> Result<()> {
        if let Some(db) = &self.db {
            db.execute(
                "DELETE FROM query_history WHERE endpoint=?1 AND (?2 IS NULL OR db=?2)",
                params![endpoint(p), name],
            )?;
        }
        Ok(())
    }
    pub fn save_history(
        &self,
        p: &Profile,
        t: &super::Target,
        revision: Option<i64>,
        entries: Option<&[&super::Entry]>,
    ) -> Result<Option<i64>> {
        let db = self
            .db
            .as_ref()
            .context("Encrypted workspace is unavailable")?;
        let Some(entries) = entries else {
            db.execute(
                "DELETE FROM query_history WHERE endpoint=? AND db=? AND namespace=?",
                params![endpoint(p), t.db, namespace(p, t)],
            )?;
            return Ok(None);
        };
        // An old window must never resurrect cleared or disabled history.
        let sql = if revision.is_some() {
            "UPDATE query_history SET revision=random(),payload=?4 WHERE endpoint=?1 AND db=?2 AND namespace=?3 AND revision=?5 RETURNING revision"
        } else {
            "INSERT INTO query_history(endpoint,db,namespace,payload,revision) VALUES(?1,?2,?3,?4,coalesce(?5,random())) ON CONFLICT DO NOTHING RETURNING revision"
        };
        let rev = db
            .query_row(
                sql,
                params![
                    endpoint(p),
                    t.db,
                    namespace(p, t),
                    serde_json::to_string(entries)?,
                    revision
                ],
                |r| r.get(0),
            )
            .context("Cannot save history. Reconnect if another window changed it.")?;
        Ok(Some(rev))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encrypted_workspace_migration_and_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let old = dir.path().join("connections.json");
        let path = dir.path().join("workspace.sqlite3");
        let mut s = Settings::default();
        s.snippets
            .insert("recent".into(), "SELECT '水'\nLIMIT 10".into());
        s.updates.automatic = false;
        s.updates.channel = crate::updates::UpdateChannel::Preview;
        let mut p = Profile::new(1, "private-name", &["one", "two"]);
        p.options.insert("Schema".into(), "private-schema".into());
        let target = p.target(0, "one").key();
        s.profiles.push(p);
        s.groups.push("test group".into());
        s.table_groups
            .entry(target.clone())
            .or_default()
            .insert("group".into(), vec!["b".into(), "a".into()]);
        s.saved
            .entry(target)
            .or_default()
            .insert("query".into(), "SELECT 'secret-value'".into());
        s.widths.insert("key".into(), 128.);
        fs::write(&old, serde_json::to_vec(&s)?)?;
        let mut store = Store::open(&path, &[1; 32])?;
        let mut loaded = store.restore(&old)?;
        assert!(!old.exists());
        assert_eq!(serde_json::to_value(&loaded)?, serde_json::to_value(&s)?);
        let p = &mut loaded.profiles[0];
        p.online = true;
        p.password = "db-secret-example".into();
        p.ssh.enabled = true;
        p.ssh.user = "ssh-user".into();
        p.ssh.password = "ssh-secret-example".into();
        loaded.ai = crate::ai::Config {
            enabled: true,
            endpoint: "https://example.com/v1".into(),
            key: "ai-private-key".into(),
            model: "demo".into(),
        };
        assert!(!serde_json::to_string(&loaded)?.contains("ai-private-key"));
        let mut stale = Store::open(&path, &[1; 32])?;
        store.save(&loaded)?;
        assert!(stale.save(&s).is_err());
        drop(stale);
        drop(store);
        let bytes = fs::read(&path)?;
        for value in [
            "SQLite format",
            "db-secret-example",
            "private-name",
            "ssh-secret-example",
            "ai-private-key",
            "secret-value",
        ] {
            assert!(!bytes.windows(value.len()).any(|w| w == value.as_bytes()));
        }
        assert!(Store::open(&path, &[2; 32]).is_err());
        assert_eq!(fs::read(&path)?, bytes);
        let reopened = Store::open(&path, &[1; 32])?.read()?;
        assert!(reopened.ai == loaded.ai);
        let p = &reopened.profiles[0];
        assert!(!p.online);
        assert_eq!(p.password, "db-secret-example");
        assert!(p.ssh.enabled && p.ssh.password == "ssh-secret-example");
        assert_eq!(serde_json::to_value(reopened)?, serde_json::to_value(s)?);
        Ok(())
    }
    #[test]
    #[ignore = "Requires the system credential store"]
    fn keychain_reopen() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("workspace.sqlite3");
        let account = format!(
            "integration-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_micros()
        );
        let entry = keyring::Entry::new("app.lumadb.tests", &account)?;
        let key = system_key(&entry, true)?;
        let check = (|| -> Result<()> {
            let mut settings = Settings::default();
            let mut p = Profile::new(0, "test", &["database"]);
            p.password = "test-keychain-roundtrip".into();
            settings.profiles.push(p);
            Store::open(&path, &key)?.save(&settings)?;
            drop(key);
            let entry = keyring::Entry::new("app.lumadb.tests", &account)?;
            let s = Store::open(&path, &system_key(&entry, false)?)?.read()?;
            assert_eq!(s.profiles[0].password, "test-keychain-roundtrip");
            Ok(())
        })();
        entry.delete_credential()?;
        check
    }
}
