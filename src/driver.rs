use super::*;
use crate::server::Server;
use anyhow::{Context as _, Result, ensure};
use rusqlite::{Connection, OpenFlags};
use std::time::Duration;

pub enum Database {
    Local(Connection),
    Remote(Box<Server>),
}
impl Database {
    pub fn connect(p: &Profile, t: &Target, testing: bool) -> Result<Self> {
        #[cfg(test)]
        if p.fixture {
            return Ok(Self::Local(db::open(
                if t.profile == 0 { 2256 } else { 256 },
                t.schema == "analytics",
            )?));
        }
        if p.kind != "SQLite" {
            return Ok(Self::Remote(Box::new(Server::connect(p, t)?)));
        }
        let path = p.opt("Database file", "");
        ensure!(!path.is_empty(), "Choose a SQLite database file");
        let flags = match p.opt("Access mode", "Read / Write") {
            "Read Only" => OpenFlags::SQLITE_OPEN_READ_ONLY,
            "Create if Missing" if !testing => {
                OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE
            }
            _ => OpenFlags::SQLITE_OPEN_READ_WRITE,
        };
        let db = Connection::open_with_flags(path, flags)?;
        db.busy_timeout(Duration::from_secs(p.timeout()))?;
        db.execute_batch("PRAGMA foreign_keys=ON;")?;
        db.query_row("PRAGMA schema_version", [], |_| Ok(()))?;
        Ok(Self::Local(db))
    }
    #[cfg(test)]
    pub fn local(&self) -> Result<&Connection> {
        match self {
            Self::Local(c) => Ok(c),
            _ => anyhow::bail!("Requires SQLite"),
        }
    }
    pub fn catalog(&self) -> Result<Arc<Schema>> {
        match self {
            Self::Local(c) => db::catalog(c),
            Self::Remote(c) => c.catalog(),
        }
        .map(Arc::new)
    }
    pub fn execute(&self, sql: &str, page: Page, cancel: Arc<AtomicBool>) -> Result<Output> {
        match self {
            Self::Local(c) => db::execute(c, sql, page, cancel),
            Self::Remote(c) => c.execute(sql, page, cancel),
        }
    }
    pub fn query(
        &self,
        sql: &str,
        page: Page,
        cancel: Arc<AtomicBool>,
        command: bool,
        metadata: Option<Arc<server::GridMetadata>>,
    ) -> (Result<Output>, bool, bool) {
        match self {
            Self::Local(db) => {
                let changes = db.total_changes();
                let version = || {
                    db.query_row("PRAGMA schema_version", [], |row| row.get::<_, i64>(0))
                        .ok()
                };
                let before = version();
                let was = !db.is_autocommit();
                let result = self.execute(sql, page, cancel);
                let changed = changes != db.total_changes()
                    || version() != before
                    // PRAGMA schema_version only covers main, not ATTACH or DDL
                    // against temp and attached files.
                    || sql::statements(sql, sql::Dialect::Lite).into_iter().any(|span| {
                        let stmt = db::statement_start(&sql[span]);
                        let head=stmt.split_whitespace().next().unwrap_or_default();
                        matches!(head.to_ascii_uppercase().as_str(),
                            "ATTACH" | "DETACH" | "CREATE" | "ALTER" | "DROP")
                    })
                    || (was && db.is_autocommit() && !command)
                    || (was && sql.to_ascii_uppercase().contains("ROLLBACK"));
                (result, changed, !db.is_autocommit())
            }
            Self::Remote(c) => {
                let result = c.execute_page(sql, page, cancel, metadata);
                let changed = c.may_write(sql);
                (result, changed, c.in_transaction())
            }
        }
    }
    pub fn write(&mut self, sql: &str) -> Result<()> {
        match self {
            Self::Local(db) => {
                let tx = db.savepoint()?;
                tx.execute_batch(sql)?;
                tx.commit()?;
            }
            Self::Remote(c) => c.batch(sql)?,
        }
        Ok(())
    }
    pub fn model(&self, name: &str) -> Result<schema::Model> {
        match self {
            Self::Local(c) => schema::Model::read(c, name),
            Self::Remote(c) => c.model(name),
        }
    }
    pub fn apply(&mut self, model: &schema::Model, base: &schema::Model) -> Result<String> {
        match self {
            Self::Local(c) => model.apply(c, base),
            Self::Remote(c) => c.apply(model, base),
        }
    }
    pub fn columns(&self, table: &str) -> Result<Vec<String>> {
        match self {
            Self::Local(c) => db::writable_columns(c, table),
            Self::Remote(_) => Ok(self.model(table)?.rows[schema::COL]
                .iter()
                .filter(|c| c.val(schema::Prop::Generated) == "None")
                .map(|c| c.val(schema::Prop::Name).into())
                .collect()),
        }
    }
    pub fn all_rows(&self, name: &str) -> Result<Output> {
        match self {
            Self::Local(c) => db::all_rows(c, name),
            Self::Remote(_) => self.execute(
                &select(name),
                Page {
                    size: 100_001,
                    ..Default::default()
                },
                Default::default(),
            ),
        }
    }
    pub fn dump(&self, names: Option<&[String]>, mode: db::DumpMode) -> Result<String> {
        match self {
            Self::Local(c) => db::dump_tables(c, names, mode),
            Self::Remote(c) => c.dump(names, mode),
        }
    }
}
impl Profile {
    pub fn opt<'a>(&'a self, k: &str, default: &'a str) -> &'a str {
        self.options.get(k).map_or(default, String::as_str)
    }
    pub fn timeout(&self) -> u64 {
        self.opt("Timeout", "30")
            .parse::<u64>()
            .unwrap_or(30)
            .clamp(1, 600)
    }
    pub fn target(&self, i: usize, name: &str) -> Target {
        let mut t = Target::new(i, name);
        if self.kind == "PostgreSQL" {
            t.schema = self.opt("Schema", "public").trim().to_owned();
            if t.schema.is_empty() {
                t.schema = "public".into();
            }
        }
        t
    }
}
impl Session {
    pub fn connect(p: &Profile, t: &Target, testing: bool) -> Result<Self> {
        let db = Database::connect(p, t, testing)?;
        let schema = db.catalog()?;
        let details = match &db {
            Database::Remote(c) => c.details()?,
            Database::Local(c) => vec![
                (
                    "Encoding",
                    c.query_row("PRAGMA encoding", [], |row| row.get(0))?,
                ),
                (
                    "Page Size",
                    c.query_row("PRAGMA page_size", [], |row| row.get::<_, i64>(0))?
                        .to_string(),
                ),
            ],
        };
        let (version, databases, schemas) = match &db {
            Database::Remote(c) => (c.version.clone(), c.databases.clone(), c.schemas.clone()),
            Database::Local(_) => (
                rusqlite::version().to_owned(),
                vec![t.db.clone()],
                Vec::new(),
            ),
        };
        Ok(Self {
            db: Some(db),
            schema,
            version,
            details,
            databases,
            schemas,
            ..Default::default()
        })
    }
}
impl Workspace {
    pub(super) fn database_idle(&self) -> bool {
        self.busy.is_none() && self.queries.is_empty() && self.recovery.connecting.is_empty()
    }

    pub(super) fn active_busy(&self) -> Option<&Busy> {
        self.queries
            .get(&self.tab().id)
            .or_else(|| self.recovery.connecting.get(&self.tab().target))
            .or(self.busy.as_ref())
    }

    pub(super) fn tab_in_transaction(&self, tab: &Tab) -> bool {
        tab.private_transaction
            || tab.private_db.is_none()
                && self.sessions.get(&tab.target).is_some_and(|s| {
                    s.transaction && s.transaction_owner.is_none_or(|id| id == tab.id)
                })
    }

    pub(super) fn start_operation(&mut self, operation: Operation) -> Arc<AtomicBool> {
        let cancel = Arc::new(AtomicBool::new(false));
        let busy = Busy {
            operation,
            cancel: cancel.clone(),
        };
        match busy.operation {
            Operation::Query(id) | Operation::Refresh { tab_id: id, .. } => {
                self.queries.insert(id, busy);
            }
            Operation::Restore(ref t) => {
                self.recovery.connecting.insert(t.clone(), busy);
            }
            _ => self.busy = Some(busy),
        }
        cancel
    }

    pub(super) fn connecting(&self) -> Option<&Target> {
        match &self.busy.as_ref()?.operation {
            Operation::Connect { target, .. } => Some(target),
            _ => None,
        }
    }

    pub(super) fn read_session<T: Send + 'static>(
        &mut self,
        target: Target,
        cx: &mut Cx,
        read: impl FnOnce(&Database) -> Result<T> + Send + 'static,
        done: impl FnOnce(&mut Self, Result<T>, &mut Cx) + 'static,
    ) {
        self.with_database(
            target,
            Operation::Metadata,
            cx,
            move |db, cancel| {
                let value = read(db)?;
                ensure!(!cancel.load(Ordering::Relaxed), "Query cancelled");
                Ok(value)
            },
            done,
        );
    }
    // Loan the physical connection to one worker while keeping its catalog and
    // history available for rendering. A missing session also connects off-thread.
    pub(super) fn with_database<T: Send + 'static>(
        &mut self,
        target: Target,
        operation: Operation,
        cx: &mut Cx,
        work: impl FnOnce(&Database, Arc<AtomicBool>) -> Result<T> + Send + 'static,
        done: impl FnOnce(&mut Self, Result<T>, &mut Cx) + 'static,
    ) {
        let restoring = matches!(operation, Operation::Restore(_));
        let query = match operation {
            Operation::Query(id) | Operation::Refresh { tab_id: id, .. } => Some(id),
            _ => None,
        };
        let occupied = self.sessions.get(&target).is_some_and(|s| s.db.is_none())
            || self.tabs.iter().any(|t| {
                t.target == target
                    && self.queries.contains_key(&t.id)
                    && !self.sessions.contains_key(&target)
            });
        if self.busy.is_some()
            || self.recovery.connecting.contains_key(&target)
            || query.is_some_and(|id| self.queries.contains_key(&id))
            || occupied
                && (query.is_none()
                    || self.tab().private_db.is_none() && self.tab_in_transaction(self.tab()))
        {
            self.toast("Wait for the current query", cx);
            return;
        }
        // Overlapping tabs keep their own physical connection for subsequent pages,
        // temporary tables, transaction commands and row edits.
        let private = query.is_some()
            && (occupied
                || self.tab().private_db.is_some()
                || self.sessions.get(&target).is_some_and(|s| {
                    s.transaction && s.transaction_owner.is_some() && s.transaction_owner != query
                }));
        // A second :memory: connection would silently address a different database.
        let settings = &self.settings.profiles[target.profile];
        if private && settings.kind == "SQLite" && settings.opt("Database file", "") == ":memory:" {
            self.toast(
                "Finish the current query or transaction on this in-memory database first",
                cx,
            );
            return;
        }
        let db = if private {
            self.tab_mut().private_db.take()
        } else {
            self.sessions.get_mut(&target).and_then(|s| s.db.take())
        };
        let profile = db
            .is_none()
            .then(|| self.settings.profiles[target.profile].clone());
        let need_catalog = !self.sessions.contains_key(&target);
        let cancel = self.start_operation(operation);
        let t = target.clone();
        let task = cx.background_executor().spawn(async move {
            let mut new_session = None;
            let db = match (db, profile) {
                (Some(db), _) => db,
                (_, Some(p)) if need_catalog => {
                    let mut session = Session::connect(&p, &t, false)?;
                    let db = session.db.take().context("Connection unavailable")?;
                    new_session = Some(session);
                    db
                }
                (_, Some(p)) => Database::connect(&p, &t, false)?,
                _ => anyhow::bail!("Connection unavailable"),
            };
            let result = if cancel.load(Ordering::Relaxed) {
                Err(anyhow::anyhow!("Query cancelled"))
            } else {
                work(&db, cancel)
            };
            Ok::<_, anyhow::Error>((db, new_session, result))
        });
        cx.spawn(async move |view, cx| {
            let outcome = task.await;
            let _ = view.update(cx, |s, cx| {
                if let Some(id) = query {
                    s.queries.remove(&id);
                } else if restoring {
                    s.recovery.connecting.remove(&target);
                    if !s
                        .tabs
                        .iter()
                        .any(|t| t.resume_connection && t.target == target)
                    {
                        cx.notify();
                        return;
                    }
                } else {
                    s.busy = None;
                }
                cx.notify();
                let result = match outcome {
                    Ok((db, new_session, result)) => {
                        if let Some(session) = new_session
                            && !s.sessions.contains_key(&target)
                        {
                            s.attach(target.clone(), session);
                        }
                        if private {
                            let Some(tab) = s
                                .tabs
                                .iter_mut()
                                .find(|t| Some(t.id) == query && t.target == target)
                            else {
                                return;
                            };
                            tab.private_db = Some(db);
                        } else if let Some(session) = s.sessions.get_mut(&target) {
                            session.db = Some(db);
                        } else {
                            return;
                        }
                        result
                    }
                    Err(e) => Err(e),
                };
                done(s, result, cx);
            });
        })
        .detach();
        cx.notify();
    }
    pub fn open_session(&mut self, t: Target, after: Action, w: &mut Window, cx: &mut Cx) {
        if self.recovery.connecting.contains_key(&t) {
            return;
        }
        if self.busy.is_some() {
            self.toast("Wait for the current query", cx);
            return;
        }
        let p = self.settings.profiles[t.profile].clone();
        let index = t.profile;
        let tab_id = self.tab().id;
        let cancel = self.start_operation(Operation::Connect {
            target: t.clone(),
            tab_id,
        });
        let task = cx.background_executor().spawn(async move {
            let session = Session::connect(&p, &t, false);
            (t, session)
        });
        cx.spawn_in(w, async move |view, cx| {
            let (target, session) = task.await;
            let _ = view.update_in(cx, |s, w, cx| {
                s.busy = None;
                cx.notify();
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                match session {
                    Ok(session) => {
                        s.attach(target, session);
                        s.opened.insert(format!("p{index}"));
                        if s.tab().id == tab_id && s.dialog.is_none() {
                            s.action(after, w, cx);
                        } else if s.tab().id != tab_id {
                            s.load_active(cx);
                        }
                    }
                    Err(e) => {
                        if s.dialog.is_none() && !s.settings.profiles[index].online {
                            s.panel_action(Profile(index), w, cx);
                            if let Some(d) = s.dialog.as_mut() {
                                d.error = e.to_string();
                                d.option = true;
                            }
                        } else {
                            s.toast(e.to_string(), cx)
                        }
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }
    pub fn ensure_db(&mut self, t: &Target) -> Result<()> {
        if self.sessions.contains_key(t) {
            return Ok(());
        }
        let p = self
            .settings
            .profiles
            .get(t.profile)
            .context("Add a connection first")?;
        let session = Session::connect(p, t, false)?;
        self.attach(t.clone(), session);
        Ok(())
    }
    pub fn attach(&mut self, t: Target, mut session: Session) {
        match self.store.history(&self.settings.profiles[t.profile], &t) {
            Ok(Some((revision, entries))) => {
                session.history_revision = Some(revision);
                session.history = entries;
            }
            Ok(None) => {}
            Err(e) => self.notice = format!("Cannot load history: {e}"),
        }
        let p = &mut self.settings.profiles[t.profile];
        p.online = true;
        if matches!(session.db, Some(Database::Remote(_))) {
            let default = p.databases[0].clone();
            p.databases = vec![default.clone()];
            p.databases
                .extend(session.databases.iter().filter(|d| **d != default).cloned());
        }
        if !session.schemas.is_empty() {
            self.share_schemas(&t, &session.schemas);
        }
        self.sessions.insert(t, session);
    }

    fn share_schemas(&mut self, target: &Target, names: &[String]) {
        for (t, session) in &mut self.sessions {
            if t.same_database(target) {
                names.clone_into(&mut session.schemas);
            }
        }
    }

    pub(super) fn update_catalog(&mut self, target: &Target, catalog: Arc<Schema>) {
        // The PostgreSQL catalog already includes all other visible namespaces.
        // Reuse it after DDL and refresh, without a second round trip.
        if !target.schema.is_empty() && !self.sessions[target].schemas.is_empty() {
            let mut names: Vec<_> = catalog.namespaces.keys().cloned().collect();
            names.push(target.schema.clone());
            names.sort();
            self.share_schemas(target, &names);
        }
        self.sessions.get_mut(target).unwrap().schema = catalog;
    }

    pub fn can_disconnect(&self, i: usize, cx: &App) -> Result<()> {
        ensure!(
            self.busy.is_none()
                && !self
                    .recovery
                    .connecting
                    .keys()
                    .any(|target| target.profile == i)
                && !self
                    .tabs
                    .iter()
                    .any(|t| t.target.profile == i && self.queries.contains_key(&t.id)),
            "Wait for the current query"
        );
        ensure!(!self.has_transaction(i, None), "Commit or roll back first");
        ensure!(
            !self
                .tabs
                .iter()
                .any(|tab| tab.target.profile == i && tab.pending_rows()),
            "Save or discard pending row edits before disconnecting."
        );
        ensure!(
            !self
                .tabs
                .iter()
                .any(|tab| tab.target.profile == i
                    && tab.designer.as_ref().is_some_and(|d| d.dirty(cx))),
            "Apply or discard pending structure changes before disconnecting."
        );
        Ok(())
    }
    pub fn disconnect(&mut self, i: usize, cx: &App) -> Result<()> {
        self.can_disconnect(i, cx)?;
        self.sessions.retain(|t, _| t.profile != i);
        self.settings.profiles[i].online = false;
        for tab in &mut self.tabs {
            if tab.target.profile == i {
                tab.resume_connection = false;
                tab.private_db = None;
                tab.batch = None;
                tab.assistant = None;
                tab.data = Default::default();
                tab.install_results(vec![]);
                tab.selected = None;
                tab.hidden.clear();
                tab.filter = None;
                tab.log = false;
                if tab
                    .designer
                    .as_ref()
                    .is_some_and(|d| !d.dirty(cx) && tab.table.as_deref() != Some(""))
                {
                    tab.designer = None;
                }
            }
        }
        Ok(())
    }
}
