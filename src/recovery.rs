//! Persist editing context separately from connection preferences and history.
//! Never hydrate query results or execute a saved editor buffer during startup.
use super::*;
use anyhow::Result;

#[derive(Default)]
pub(super) struct Autosave {
    timer: Option<Task<()>>,
    revision: Option<i64>,
    last: String,
    failed: bool,
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    active: usize,
    query_number: usize,
    tabs: Vec<Saved>,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    endpoint: String,
    target: Target,
    connected: bool,
    title: String,
    saved_name: Option<String>,
    table: Option<String>,
    history: bool,
    structure: bool,
    text: String,
    cursor: usize,
    anchor: usize,
    grid: Option<Grid>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Grid {
    source: String,
    pub page: Page,
    filter: Option<(Vec<Predicate>, Predicate)>,
    hidden: HashSet<usize>,
}

impl Grid {
    pub fn matches(&self, sql: &str) -> bool {
        self.source.trim().trim_end_matches(';') == sql.trim().trim_end_matches(';')
    }
    pub fn apply(self, tab: &mut Tab, cx: &mut Cx) {
        let n = tab.data.cols.len();
        tab.hidden = self.hidden.into_iter().filter(|i| *i < n).collect();
        if tab.hidden.len() == n {
            tab.hidden.clear();
        }
        if let Some((pinned, draft)) = self.filter {
            let input = Field::new(cx, &draft.value, "Search for a value…", false);
            cx.observe(&input, |_, _, cx| cx.notify()).detach();
            tab.filter = Some(grid::GridFilter {
                field: draft.field.filter(|i| *i < n),
                op: draft.op,
                join: draft.join,
                input,
                pinned: pinned
                    .into_iter()
                    .filter(|f| f.field.is_none_or(|i| i < n))
                    .collect(),
            });
        }
    }
}

impl Workspace {
    fn snapshot(&self, cx: &App) -> Snapshot {
        let mut active = 0;
        let mut tabs = vec![];
        for (i, t) in self.tabs.iter().enumerate() {
            let Some(profile) = self.settings.profiles.get(t.target.profile) else {
                continue;
            };
            if t.table.as_deref() == Some("") {
                continue;
            }
            if i <= self.active {
                active = tabs.len()
            }
            let f = t.editor.read(cx);
            let grid = t.resume_grid.clone().or_else(|| {
                let out = &t.data;
                if out.source.is_empty() {
                    return None;
                }
                Some(Grid {
                    source: out.source.clone(),
                    page: out.page.clone(),
                    hidden: t.hidden.clone(),
                    filter: t.filter.as_ref().map(|filter| {
                        (
                            filter.pinned.clone(),
                            Predicate {
                                join: filter.join,
                                field: filter.field,
                                op: filter.op,
                                value: filter.input.read(cx).value.clone(),
                            },
                        )
                    }),
                })
            });
            tabs.push(Saved {
                endpoint: storage::endpoint(profile),
                target: t.target.clone(),
                connected: t.resume_connection
                    || profile.online && self.sessions.contains_key(&t.target),
                title: t.title.clone(),
                saved_name: t.saved_name.clone(),
                table: t.table.clone(),
                history: t.history,
                structure: t.structure,
                text: f.value.clone(),
                cursor: f.cursor,
                anchor: f.anchor(),
                grid,
            });
        }
        Snapshot {
            active,
            query_number: self.query_number,
            tabs,
        }
    }

    pub(super) fn save_workspace(&mut self, cx: &App) -> Result<()> {
        if self.recovery.failed
            || self.store.error.is_some()
            || self.tabs.is_empty() && self.recovery.last.is_empty()
        {
            return Ok(());
        }
        let json = serde_json::to_string(&self.snapshot(cx))?;
        if json != self.recovery.last {
            self.recovery.revision = self.store.save_tabs(&json, self.recovery.revision)?;
            self.recovery.last = json;
        }
        Ok(())
    }

    fn load_snapshot(&mut self, cx: &mut Cx) -> Result<()> {
        let Some((json, revision)) = self.store.tabs()? else {
            return Ok(());
        };
        let snapshot: Snapshot = serde_json::from_str(&json)?;
        self.recovery.revision = Some(revision);
        self.recovery.last = json;
        self.query_number = snapshot.query_number;
        for (i, saved) in snapshot.tabs.into_iter().enumerate() {
            let profile = saved.target.profile;
            if self
                .settings
                .profiles
                .get(profile)
                .is_none_or(|p| storage::endpoint(p) != saved.endpoint)
            {
                continue;
            }
            if i <= snapshot.active {
                self.active = self.tabs.len();
            }
            self.serial += 1;
            let mut t = Tab::new(
                self.serial,
                saved.target,
                &saved.title,
                &saved.text,
                saved.table,
                cx,
            );
            if saved.history {
                t.history = true;
                t.editor = Field::new(cx, &saved.text, "Search SQL or errors", false);
                cx.observe(&t.editor, |_, _, cx| cx.notify()).detach();
            }
            t.editor
                .update(cx, |f, _| f.restore_cursor(saved.cursor, saved.anchor));
            t.saved_name = saved.saved_name;
            t.structure = saved.structure;
            t.resume_grid = saved.grid;
            t.resume_connection = saved.connected;
            self.tabs.push(t);
        }
        if !self.tabs.is_empty() {
            self.idle.target = self.tab().target.clone();
            self.tab_scroll.scroll_to_item(self.active);
            let view = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = view.update(cx, |s, cx| s.load_active(cx));
            });
        }
        Ok(())
    }

    pub(super) fn resume_target(&mut self, cx: &mut Cx) {
        let target = self.tab().target.clone();
        let tab_id = self.tab().id;
        self.with_database(
            target.clone(),
            Operation::Connect {
                target: target.clone(),
                tab_id,
            },
            cx,
            |_, _| Ok(()),
            move |s, result, cx| match result {
                Ok(()) => {
                    s.opened.extend([
                        format!("p{}", target.profile),
                        target.key(),
                        format!("{}Tables", target.key()),
                    ]);
                    s.load_active(cx);
                }
                Err(e) => {
                    s.toast(format!("Could not reconnect: {e}"), cx);
                    if s.tab().id != tab_id && s.tab().target != target {
                        s.load_active(cx);
                    }
                }
            },
        );
    }

    pub(super) fn restore_workspace(&mut self, cx: &mut Cx) {
        if let Err(e) = self.load_snapshot(cx) {
            self.notice = format!("Cannot restore tabs: {e}");
            self.recovery.failed = true;
            return;
        }
        cx.observe_self(|s, cx| {
            if s.recovery.timer.is_some() || s.recovery.failed {
                return;
            }
            s.recovery.timer = Some(cx.spawn(async move |view, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(500))
                    .await;
                let _ = view.update(cx, |s, cx| {
                    s.recovery.timer = None;
                    if let Err(e) = s.save_workspace(cx) {
                        s.recovery.failed = true;
                        s.toast(e.to_string(), cx);
                    }
                });
            }));
        })
        .detach();
        cx.on_app_quit(|s, cx| {
            let _ = s.save_workspace(cx);
            async {}
        })
        .detach();
        cx.on_release(|s, cx| {
            let _ = s.save_workspace(cx);
        })
        .detach();
    }
}
