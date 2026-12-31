use super::*;
use anyhow::{Context as _, Result, ensure};
#[derive(Clone)]
pub enum Removal {
    Group(String),
    TableGroup(Target, String),
    Tables(Target, Vec<String>, bool),
    Connection(usize),
    Database(Target),
    Query(Target, String),
    Empty(Target, String),
    Table(Target, String),
    View(Target, String),
    Index(Target, String),
}
impl Removal {
    pub fn title(&self) -> &'static str {
        match self {
            Self::Group(_) | Self::TableGroup(..) => "Remove Group",
            Self::Tables(_, _, empty) => {
                if *empty {
                    "Empty Tables"
                } else {
                    "Delete Tables"
                }
            }
            Self::Connection(_) => "Remove Connection",
            Self::Database(_) => "Delete Database",
            Self::Query(..) => "Delete Query",
            Self::Empty(..) => "Empty Table",
            Self::Table(..) => "Delete Table",
            Self::View(..) => "Delete View",
            Self::Index(..) => "Delete Index",
        }
    }
    pub fn button(&self) -> &'static str {
        match self {
            Self::Connection(_) => "Remove",
            Self::Query(..) => "Delete",
            _ => self.title(),
        }
    }
    pub fn description(&self, s: &Workspace) -> (String, String) {
        match self{
            Self::TableGroup(t,g)=>(t.db.clone(),format!("Remove “{g}” from the sidebar? Its tables will stay in the database.")),
            Self::Tables(t,names,empty)=>(format!("{} · {} tables",t.db,names.len()),if *empty{"Remove all rows from these tables? Table structures will be preserved."}else{"Delete these tables and all their data? This cannot be undone after commit."}.into()),
            Self::Group(name)=>(String::new(),format!("Remove “{name}” from the sidebar? Its connections will return to Connections. No data will be deleted.")),
            Self::Connection(i)=>(s.settings.profiles[*i].name.clone(),"Remove this connection, and its saved queries? Databases and files will be kept. Table tabs will close. Query drafts will move to another connection.".into()),
            Self::Database(t)=>(format!("{} / {}",s.settings.profiles[t.profile].name,t.db),"Permanently drop this database and all of its data on the server? Its table tabs will close. Query drafts will move to another database.".into()),
            Self::Query(_,name)=>(String::new(),format!("Delete “{name}” from saved queries? Open drafts will be kept.")),
            Self::Empty(t,_)=>(format!("{} · 1 table",t.db),"Remove all rows from this table? The table structure will be preserved.".into()),
            Self::Table(t,_)|Self::View(t,_)|Self::Index(t,_)=>{
                let object=self.title().trim_start_matches("Delete ").to_lowercase();
                let suffix=if object=="table"{" and all its data"}else{""};
                (format!("{} · 1 {object}",t.db),format!("Delete the listed {object}{suffix}? This action cannot be undone after commit."))
            }
        }
    }
    pub fn sql(&self) -> Option<(&Target, String)> {
        let (t, keyword, name) = match self {
            Self::Tables(t, names, empty) => {
                let keyword = if *empty { "DELETE FROM" } else { "DROP TABLE" };
                return Some((
                    t,
                    names
                        .iter()
                        .map(|n| format!("{keyword} {};", ident(n)))
                        .collect::<Vec<_>>()
                        .join("\n"),
                ));
            }
            Self::Empty(t, n) => (t, "DELETE FROM", n),
            Self::Table(t, n) => (t, "DROP TABLE", n),
            Self::View(t, n) => (t, "DROP VIEW", n),
            Self::Index(t, n) => (t, "DROP INDEX", n),
            _ => return None,
        };
        Some((t, format!("{keyword} {};", ident(name))))
    }
}
impl Workspace {
    pub(super) fn remove_object(&mut self, object: &Removal, cx: &mut Cx) -> Result<()> {
        ensure!(self.database_idle(), "Wait for the current query to finish");
        let current = self.tab().id;
        match object {
            Removal::TableGroup(t, g) => {
                if let Some(groups) = self.settings.table_groups.get_mut(&t.key()) {
                    groups.remove(g);
                }
                if let Some(order) = self.settings.table_order.get_mut(&t.key()) {
                    order.groups.retain(|name| name != g);
                }
                self.settings
                    .collapsed_groups
                    .remove(&explorer::group_key(Some(t), g));
            }
            Removal::Group(g) => {
                self.settings.groups.retain(|n| n != g);
                for p in &mut self.settings.profiles {
                    if &p.group == g {
                        p.group.clear();
                    }
                }
                self.settings
                    .collapsed_groups
                    .remove(&explorer::group_key(None, g));
            }
            Removal::Query(t, name) => {
                for tab in &mut self.tabs {
                    if tab.target == *t && tab.saved_name.as_ref() == Some(name) {
                        tab.saved_name = None;
                    }
                }
                if let Some(saved) = self.settings.saved.get_mut(&t.key()) {
                    saved.remove(name);
                }
            }
            Removal::Database(t) => self.remove_target(t.profile, Some(&t.db), cx)?,
            Removal::Connection(i) => self.remove_target(*i, None, cx)?,
            _ => {
                let (target, sql) = object.sql().context("No object selected")?;
                let closing = |tab: &Tab| {
                    &tab.target == target
                        && match object {
                            Removal::Tables(_, names, false) => {
                                tab.table.as_ref().is_some_and(|n| names.contains(n))
                            }
                            Removal::Table(_, n) | Removal::View(_, n) => {
                                tab.table.as_ref() == Some(n)
                            }
                            _ => false,
                        }
                };
                ensure!(
                    !self.tabs.iter().any(|t| closing(t)
                        && (t.pending_rows() || t.designer.as_ref().is_some_and(|d| d.dirty(cx)))),
                    "Apply or discard unsaved changes first"
                );
                let sql = if let Removal::Index(_, index) = object
                    && self.settings.profiles[target.profile].kind == "MySQL"
                    && self
                        .sessions
                        .get(target)
                        .is_some_and(|s| matches!(s.db, Some(Database::Remote(_))))
                {
                    let (table, name) = index.rsplit_once('.').context("Missing index owner")?;
                    format!("DROP INDEX {} ON {}", ident(name), ident(table))
                } else {
                    sql
                };
                self.apply_write_at(target.clone(), &sql, cx)?;
                let key = target.key();
                let tables = &self.sessions[target].schema.tables;
                let groups = self.settings.table_groups.get_mut(&key);
                let order = self.settings.table_order.get_mut(&key);
                if groups.is_some() || order.is_some() {
                    let live: HashSet<_> = tables.iter().collect();
                    for members in groups.into_iter().flat_map(|g| g.values_mut()) {
                        members.retain(|n| live.contains(n));
                    }
                    if let Some(order) = order {
                        order.ungrouped.retain(|n| live.contains(n));
                    }
                    self.persist(cx);
                }
                self.tabs.retain(|tab| !closing(tab));
                for tab in &mut self.tabs {
                    if &tab.target == target && tab.designer.as_ref().is_some_and(|d| !d.dirty(cx))
                    {
                        tab.designer = None;
                    }
                }
                if self.tabs.is_empty() {
                    self.idle.target = target.clone();
                }
            }
        }
        self.selection = Default::default();
        let i = self
            .tabs
            .iter()
            .position(|t| t.id == current)
            .unwrap_or_else(|| self.active.min(self.tabs.len().saturating_sub(1)));
        self.activate(i, cx);
        if object.sql().is_none() {
            self.persist(cx);
        }
        Ok(())
    }

    // Connection indices are embedded in session and settings keys as well as tab targets.
    fn remove_target(&mut self, profile: usize, db: Option<&str>, cx: &mut Cx) -> Result<()> {
        ensure!(
            !self.has_transaction(profile, db),
            "Commit or roll back the active transaction first"
        );
        let affected = |t: &Target| t.profile == profile && db.is_none_or(|name| t.db == name);
        ensure!(
            !self.tabs.iter().any(|tab| affected(&tab.target)
                && (tab.pending_rows() || tab.designer.as_ref().is_some_and(|d| d.dirty(cx)))),
            "Apply or discard unsaved changes first"
        );
        if let Some(name) = db {
            ensure!(
                self.settings.profiles[profile].databases.len() > 1,
                "Keep at least one database"
            );
            self.sessions.retain(|t, _| !affected(t));
            self.database_command(
                profile,
                Some(name),
                &format!("DROP DATABASE {}", ident(name)),
            )?;
        }
        self.store
            .remove_history(&self.settings.profiles[profile], db)?;
        let profiles = &mut self.settings.profiles;
        if let Some(name) = db {
            let p = &mut profiles[profile];
            ensure!(
                p.databases.len() > 1,
                "Keep at least one database in this connection"
            );
            p.databases.retain(|n| n != name);
            p.options
                .retain(|key, _| !key.starts_with(&format!("{name}/")));
        } else {
            profiles.remove(profile);
        }
        let index = if db.is_some() { profile } else { 0 };
        let fallback = profiles
            .get(index)
            .map(|p| p.target(index, &p.databases[0]))
            .unwrap_or_else(|| Target::new(0, ""));
        let remap = |mut t: Target| {
            if affected(&t) {
                return None;
            }
            if db.is_none() && t.profile > profile {
                t.profile -= 1;
            }
            Some(t)
        };
        self.sessions = std::mem::take(&mut self.sessions)
            .into_iter()
            .filter_map(|(t, s)| Some((remap(t)?, s)))
            .collect();
        let key = |k: String| {
            let mut stream = serde_json::Deserializer::from_str(&k).into_iter::<Target>();
            let Some(Ok(target)) = stream.next() else {
                return Some(k);
            };
            Some(format!(
                "{}{}",
                remap(target)?.key(),
                &k[stream.byte_offset()..]
            ))
        };
        self.settings.table_order = std::mem::take(&mut self.settings.table_order)
            .into_iter()
            .filter_map(|(k, v)| Some((key(k)?, v)))
            .collect();
        self.settings.table_groups = std::mem::take(&mut self.settings.table_groups)
            .into_iter()
            .filter_map(|(k, v)| Some((key(k)?, v)))
            .collect();
        self.settings.saved = std::mem::take(&mut self.settings.saved)
            .into_iter()
            .filter_map(|(k, v)| Some((key(k)?, v)))
            .collect();
        self.settings.widths = std::mem::take(&mut self.settings.widths)
            .into_iter()
            .filter_map(|(k, v)| Some((key(k)?, v)))
            .collect();
        self.tabs.retain_mut(|tab| {
            if let Some(t) = remap(tab.target.clone()) {
                tab.target = t;
                return true;
            }
            if tab.table.is_some() || tab.history {
                return false;
            }
            tab.saved_name = None;
            tab.assistant = None;
            tab.private_db = None;
            tab.batch = None;
            tab.target = fallback.clone();
            tab.data = Default::default();
            tab.install_results(vec![]);
            tab.selected = None;
            tab.filter = None;
            tab.hidden.clear();
            tab.error.clear();
            tab.error_sql.clear();
            true
        });
        self.settings.collapsed_groups = std::mem::take(&mut self.settings.collapsed_groups)
            .into_iter()
            .filter_map(key)
            .collect();
        self.opened.clear();
        self.expand_table_path(&fallback);
        self.selected_node = explorer::Node::Root;
        self.focused_node = explorer::Node::Root;

        self.idle.target = remap(self.idle.target.clone()).unwrap_or(fallback);
        Ok(())
    }
}
