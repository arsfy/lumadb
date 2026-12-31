use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum RunMode {
    Editor,
    Page,
    Jump(usize, usize),
    RelatedRow,
    // Internal reads after a write must not replace the write in the SQL log.
    Reload,
    Transaction,
}

struct EditorOrigin {
    revision: u64,
    start: usize,
    prefix: usize,
    dialect: sql::Dialect,
}

impl RunMode {
    fn operation(self, tab: &Tab, page: &Page) -> Operation {
        let tab_id = tab.id;
        if tab.data.cols.is_empty() || self == Self::Transaction {
            return Operation::Query(tab_id);
        }
        let current = &tab.data.page;
        let label = if self == Self::Editor {
            "Running query…"
        } else if page.filters != current.filters {
            if page.filters.is_empty() {
                "Clearing filters…"
            } else {
                "Applying filters…"
            }
        } else if page.sort != current.sort {
            "Sorting rows…"
        } else if page.index != current.index || page.size != current.size {
            "Loading page…"
        } else {
            "Refreshing data…"
        };
        Operation::Refresh {
            tab_id,
            label,
            show_overlay: false,
        }
    }
}

impl Tab {
    fn invalidate_model(&mut self, cx: &App) {
        Arc::make_mut(&mut self.data).grid_metadata = None;
        if self.designer.as_ref().is_some_and(|d| !d.dirty(cx)) && self.table.as_deref() != Some("")
        {
            self.designer = None;
        }
    }
}

impl Workspace {
    pub(super) fn new(w: &mut Window, cx: &mut Cx) -> Self {
        Self::from_store(storage::Store::startup(), w, cx)
    }
    pub(super) fn from_store(
        (store, settings): (storage::Store, Settings),
        w: &mut Window,
        cx: &mut Cx,
    ) -> Self {
        let mut app = Self::from_settings(settings, w, cx);
        app.store = store;
        app.restore_workspace(w, cx);
        app.monitor_connections(cx);
        app
    }
    #[cfg(test)]
    pub(super) fn with_fixtures(w: &mut Window, cx: &mut Cx) -> Self {
        let mut app = Self::from_settings(fixtures::settings(), w, cx);
        let (tabs, selected) = fixtures::tabs(&app.tab().target, cx);
        app.serial = tabs.len();
        app.query_number = 1;
        app.tabs = tabs;
        app.selected_node = selected;
        app.run(fixtures::RECENT.into(), app.first(), RunMode::Editor, cx);
        app
    }
    fn from_settings(settings: Settings, w: &mut Window, cx: &mut Cx) -> Self {
        // GPUI also reports bounds when a window becomes active, even if it hasn't moved.
        let mut last_bounds = w.bounds();
        cx.observe_window_bounds(w, move |s, w, cx| {
            let bounds = w.bounds();
            if bounds == last_bounds {
                return;
            }
            last_bounds = bounds;
            if s.menu.take().is_some() {
                cx.notify();
            }
        })
        .detach();
        cx.observe_window_activation(w, |s, w, cx| {
            if !w.is_window_active() && s.menu.take().is_some() {
                cx.notify();
            }
        })
        .detach();
        let target = settings
            .profiles
            .first()
            .map(|p| p.target(0, &p.databases[0]))
            .unwrap_or_else(|| Target::new(0, ""));
        let focus = cx.focus_handle();
        focus.focus(w, cx);
        let search = Field::new(cx, "", "Search objects", false);
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        // The explorer owns the current target when the editor has no open tabs.
        let idle = Tab::new(0, target.clone(), "", "", None, cx);
        Self {
            store: Default::default(),
            idle,
            logos: ui::ProviderLogos::new(cx),
            settings,
            focus,
            tree_focus: cx.focus_handle(),
            focused_node: explorer::Node::Root,
            search,
            sessions: HashMap::new(),
            serial: 0,
            tabs: vec![],
            active: 0,
            query_number: 0,
            sidebar: true,
            opened: HashSet::from([
                "p0".into(),
                target.database_key(),
                target.key(),
                format!("{}Tables", target.key()),
            ]),
            selected_node: explorer::Node::Root,
            editor_height: None,
            limit_input: None,
            drag: None,
            resize_column: None,
            selection: Default::default(),
            menu: None,
            completion: None,
            completion_task: None,
            dialog: None,
            closing_dialog: None,
            edit: None,
            busy: None,
            queries: Default::default(),
            updates: Default::default(),
            recovery: Default::default(),
            notice: String::new(),
            notice_id: 0,
            theme: Theme::new(true),
            tab_scroll: ScrollHandle::new(),
            sidebar_scroll: ScrollHandle::new(),
        }
    }
    pub(super) fn tab(&self) -> &Tab {
        self.tabs.get(self.active).unwrap_or(&self.idle)
    }
    pub(super) fn tab_mut(&mut self) -> &mut Tab {
        self.tabs.get_mut(self.active).unwrap_or(&mut self.idle)
    }
    pub(super) fn first(&self) -> Page {
        Page {
            size: self.settings.limit,
            ..Default::default()
        }
    }
    pub(super) fn profile(&self) -> &Profile {
        static OFFLINE: std::sync::LazyLock<Profile> = std::sync::LazyLock::new(|| {
            let mut p = Profile::new(2, "New Connection", &[""]);
            p.kind = "Disconnected".into();
            p
        });
        self.settings
            .profiles
            .get(self.tab().target.profile)
            .unwrap_or(&OFFLINE)
    }
    pub(super) fn session(&self) -> Option<&Session> {
        self.sessions.get(&self.tab().target)
    }
    pub(super) fn persist(&mut self, cx: &mut Cx) {
        if let Err(e) = self.store.save(&self.settings) {
            self.toast(e.to_string(), cx)
        }
    }
    pub(super) fn toast(&mut self, msg: impl Into<String>, cx: &mut Cx) {
        self.notice = msg.into();
        self.notice_id += 1;
        let id = self.notice_id;
        cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(3))
                .await;
            let _ = view.update(cx, |s, cx| {
                if s.notice_id == id {
                    s.notice.clear();
                    cx.notify()
                }
            });
        })
        .detach();
        cx.notify();
    }
    fn run(&mut self, sql: String, page: Page, mode: RunMode, cx: &mut Cx) {
        self.run_at(sql, page, mode, None, cx)
    }
    fn run_at(
        &mut self,
        sql: String,
        mut page: Page,
        mode: RunMode,
        origin: Option<EditorOrigin>,
        cx: &mut Cx,
    ) {
        if self.tab().batch.is_some() {
            self.toast("Apply or discard the batch first", cx);
            return;
        }
        if self.active_busy().is_some() {
            self.toast("A query is already running", cx);
            return;
        }
        let target = self.tab().target.clone();
        if !self.profile().online {
            self.toast("Double-click the connection in the sidebar to connect.", cx);
            return;
        }
        let id = self.tab().id;
        if matches!(mode, RunMode::Editor | RunMode::Page | RunMode::Reload)
            && let Some(saved) = &self.tab().resume_grid
            && saved.matches(&sql)
        {
            page = saved.page.clone();
        }
        let metadata = if matches!(mode, RunMode::Page | RunMode::Reload | RunMode::Jump(..)) {
            self.tab().data.grid_metadata.clone()
        } else {
            None
        };
        if origin.is_some() {
            self.tab().editor.update(cx, |f, cx| {
                if f.diagnostic.take().is_some() {
                    cx.notify()
                }
            });
        }
        self.tab_mut().stale = false;
        self.with_database(
            target.clone(),
            mode.operation(self.tab(), &page),
            cx,
            move |db, flag| {
                let start = Instant::now();
                if mode == RunMode::RelatedRow
                    && let Database::Remote(server) = db
                {
                    server.verify_context()?;
                }
                let (result, changed, transaction) =
                    db.query(&sql, page, flag, mode == RunMode::Transaction, metadata);
                let elapsed = start.elapsed().as_secs_f64() * 1000.;
                let schema = if changed { db.catalog().ok() } else { None };
                Ok((sql, result, schema, elapsed, changed, transaction))
            },
            move |s, outcome, cx| {
                let (sql, result, schema, elapsed, changed, transaction) = match outcome {
                    Ok(values) => values,
                    Err(e) => {
                        if let Some(t) = s.tabs.iter_mut().find(|t| t.id == id) {
                            t.error = e.to_string();
                            t.error_sql.clear();
                            t.messages = true;
                        }
                        if s.tab().id != id || s.tab().structure {
                            s.load_active(cx);
                        }
                        return;
                    }
                };
                if s.tab().id == id
                    && s.menu.as_ref().is_some_and(|m| {
                        matches!(
                            m.target,
                            Some(menu::TargetMenu::Cell(..) | menu::TargetMenu::Column(_))
                        )
                    })
                {
                    s.menu = None;
                }
                if let Some(schema) = schema {
                    s.update_catalog(&target, schema);
                }
                let session = s.sessions.get_mut(&target).unwrap();
                if let Some(tab) = s
                    .tabs
                    .iter_mut()
                    .find(|t| t.id == id && t.private_db.is_some())
                {
                    tab.private_transaction = transaction;
                } else {
                    // Table transactions historically span the target. SQL tabs pin
                    // their own explicit transaction until commit or rollback.
                    if !transaction {
                        session.transaction_owner = None;
                    } else if !session.transaction
                        && s.tabs.iter().any(|t| t.id == id && t.table.is_none())
                    {
                        session.transaction_owner = Some(id);
                    }
                    session.transaction = transaction;
                }
                let error = result.as_ref().err().map(ToString::to_string);
                if mode != RunMode::Reload || error.is_some() {
                    let executed = result
                        .as_ref()
                        .ok()
                        .filter(|o| !o.source.is_empty() && o.source.trim() == sql.trim())
                        .map(|o| o.executed.clone());
                    let original = if matches!(mode, RunMode::Page | RunMode::Jump(..)) {
                        executed.clone().unwrap_or_else(|| sql.clone())
                    } else {
                        sql.clone()
                    };
                    session.record(original, executed, error.clone(), elapsed);
                    if let Ok(o) = &result {
                        session.history[0].outcome = if o.previous.is_empty() {
                            if o.cols.is_empty() {
                                o.info.clone()
                            } else {
                                format!("{} rows", o.total)
                            }
                        } else {
                            format!("{} results", o.previous.len() + 1)
                        };
                    }
                    s.sync_history(&target, cx);
                }
                let command = mode == RunMode::Transaction;
                if changed {
                    s.invalidate(&target, (!command).then_some(id), cx);
                }
                if let Some(tab) = s.tabs.iter_mut().find(|t| t.id == id && t.target == target) {
                    match result {
                        Ok(_) if command => tab.log = true,
                        Err(_) if command => {}
                        Ok(mut data) => {
                            if mode == RunMode::Editor {
                                tab.install_results(std::mem::take(&mut data.previous));
                            }
                            tab.error.clear();
                            tab.error_sql.clear();
                            let same_grid = !data.source.is_empty()
                                && tab.data.source == data.source
                                && tab
                                    .data
                                    .cols
                                    .iter()
                                    .map(|c| &c.name)
                                    .eq(data.cols.iter().map(|c| &c.name));
                            if !same_grid {
                                tab.filter = None;
                                tab.hidden.clear();
                                tab.horizontal.set_offset(Point::default());
                            }
                            if !same_grid || tab.data.page != data.page {
                                tab.scroll.scroll_to_item(0, ScrollStrategy::Top);
                            }
                            tab.selected = tab.selected.filter(|_| same_grid).and_then(|(r, c)| {
                                let previous = tab.data.editable.as_ref()?;
                                let id = previous.ids.get(r)?;
                                let current = data.editable.as_ref()?;
                                current.ids.iter().position(|k| k == id).map(|row| (row, c))
                            });
                            if let RunMode::Jump(row, column) = mode {
                                tab.selected = data
                                    .rows
                                    .get(row)
                                    .and_then(|r| r.get(column))
                                    .map(|_| (row, column));
                            }
                            tab.messages = data.cols.is_empty();
                            tab.data = Arc::new(data);
                            if let Some(saved) = tab.resume_grid.take()
                                && saved.matches(&sql)
                            {
                                saved.apply(tab, cx);
                            }
                        }
                        Err(e) => {
                            if mode == RunMode::Editor {
                                tab.error = e.to_string();
                                if let Some(origin) = origin
                                    && tab.editor.read(cx).revision == origin.revision
                                    && let Some(range) =
                                        sql::diagnostic::range(&e, &sql, origin.dialect)
                                    && range.start >= origin.prefix
                                {
                                    let start = origin.start + range.start - origin.prefix;
                                    let end = start + range.len();
                                    tab.editor.update(cx, |f, cx| {
                                        f.diagnostic = Some(start..end);
                                        f.select_sql(start..start, cx);
                                    });
                                }
                                let prior = e
                                    .downcast::<db::BatchFailure>()
                                    .map(|failure| failure.completed)
                                    .unwrap_or_default();
                                tab.install_results(prior);
                                tab.data = Default::default();
                                tab.selected = None;
                                tab.filter = None;
                                tab.hidden.clear();
                            } else {
                                tab.error = e.to_string();
                            }
                            tab.error_sql = sql;
                            tab.messages = true;
                        }
                    }
                }
                if error.is_some() {
                    s.check_connections(Some(&target), cx);
                }
                s.locate_column(id, cx);
                if let RunMode::Jump(..) = mode
                    && s.tab().id == id
                    && error.is_none()
                    && let Some((row, col)) = s.tab().selected
                {
                    s.reveal_cell(row, col);
                }
                if command && let Some(e) = error {
                    s.toast(e, cx);
                }
                if s.tab().id != id || s.tab().stale || s.tab().structure {
                    s.load_active(cx);
                } else if !command {
                    s.clear_closed_filter(cx);
                }
            },
        );
        self.delay_refresh_overlay(cx);
    }

    // Fast refreshes only need the accent below the header. A timer from a
    // completed request must never reveal the overlay for its successor.
    pub(super) fn delay_refresh_overlay(&self, cx: &mut Cx) {
        let Some(Busy {
            operation: Operation::Refresh { .. },
            cancel,
        }) = self.active_busy()
        else {
            return;
        };
        let id = self.tab().id;
        let request = cancel.clone();
        cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(150))
                .await;
            let _ = view.update(cx, |s, cx| {
                if let Some(Busy {
                    operation: Operation::Refresh { show_overlay, .. },
                    cancel,
                }) = s.queries.get_mut(&id).or(s.busy.as_mut())
                    && Arc::ptr_eq(cancel, &request)
                {
                    *show_overlay = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn invalidate(&mut self, target: &Target, except: Option<usize>, cx: &Cx) {
        for tab in &mut self.tabs {
            if &tab.target != target
                || Some(tab.id) == except
                || tab.history
                || self.queries.contains_key(&tab.id)
            {
                continue;
            }
            tab.invalidate_model(cx);
            // Only source is safe to replay: it contains the final read-only
            // statement, even if the editor held a script with earlier writes.
            tab.stale =
                !tab.data.source.is_empty() || tab.table.as_ref().is_some_and(|n| !n.is_empty());
        }
    }
    pub(super) fn reload(&mut self, cx: &mut Cx) {
        self.refresh(RunMode::Reload, cx);
    }
    fn refresh(&mut self, mode: RunMode, cx: &mut Cx) {
        let tab = self.tab();
        if !tab.data.source.is_empty() {
            self.run(tab.data.source.clone(), tab.data.page.clone(), mode, cx)
        } else if tab.data.explain {
            self.run(tab.data.executed.clone(), self.first(), mode, cx);
        } else if let Some(t) = &tab.table
            && !t.is_empty()
        {
            self.run(select(t), self.first(), mode, cx)
        }
    }
    pub(super) fn repage(&mut self, page: Page, cx: &mut Cx) {
        if page == self.tab().data.page && !self.tab().stale && self.tab().error.is_empty() {
            return;
        }
        if !self.tab().data.source.is_empty() {
            self.run(self.tab().data.source.clone(), page, RunMode::Page, cx)
        } else {
            let t = self.tab_mut();
            Arc::make_mut(&mut t.data).refine(page);
            t.selected = None;
            t.scroll.scroll_to_item(0, ScrollStrategy::Top);
            cx.notify();
        }
    }
    pub(super) fn load_active(&mut self, cx: &mut Cx) {
        if self.active_busy().is_none() && self.tab().resume_connection {
            if self.session().is_none() {
                self.resume_target(self.tab().target.clone(), cx);
                return;
            }
            self.tab_mut().resume_connection = false;
        }
        if self.active_busy().is_some()
            || self.tab().row_draft.is_some()
            || self.tab().batch.is_some()
            || self.edit.is_some()
            || !self.profile().online
        {
            return;
        }
        if self.tab().structure {
            self.load_design(cx);
        } else if self.tab().stale {
            self.reload(cx);
        } else if self.tab().data.source.is_empty() && self.tab().table.is_some() {
            self.refresh(RunMode::Page, cx);
        } else {
            self.clear_closed_filter(cx);
        }
    }

    // A filter can be closed while its previous request is still in flight.
    // Never submit the contents of an open draft on completion or tab changes.
    fn clear_closed_filter(&mut self, cx: &mut Cx) {
        let tab = self.tab();
        if tab.filter.is_none() && !tab.data.page.filters.is_empty() && tab.error.is_empty() {
            self.apply_filter(cx);
        }
    }

    pub(super) fn activate(&mut self, i: usize, cx: &mut Cx) {
        self.dismiss_completion();
        if self.tabs.is_empty() {
            self.active = 0;
            self.selected_node = explorer::Node::Root;
            self.limit_input = None;
            self.editor_height = None;
            cx.notify();
            return;
        }
        self.active = i;
        self.tab_scroll.scroll_to_item(i);
        let tab = self.tab();
        if let Some(name) = tab.table.as_ref().filter(|n| !n.is_empty()) {
            let kind = if self
                .session()
                .is_some_and(|s| s.schema.views.contains(name))
            {
                "Views"
            } else {
                "Tables"
            };
            self.selected_node = explorer::Node::Object(tab.target.clone(), kind, name.clone());
        } else if let Some(name) = &tab.saved_name {
            self.selected_node =
                explorer::Node::Object(tab.target.clone(), "Queries", name.clone());
        }
        self.load_active(cx);
    }
    pub(super) fn query(&mut self, target: Target, title: String, sql: String, cx: &mut Cx) {
        self.serial += 1;
        let title = if title.is_empty() {
            self.query_number += 1;
            format!("Query {}", self.query_number)
        } else {
            title
        };
        self.tabs
            .push(Tab::new(self.serial, target, &title, &sql, None, cx));
        self.activate(self.tabs.len() - 1, cx);
    }
    pub(super) fn popup(&mut self, entries: menu::Entries) {
        if !entries.is_empty() {
            self.menu = Some(Menu {
                kind: MenuKind::Plain,
                highlighted: true,
                target: None,
                scroll: ScrollHandle::new(),
                breaks: vec![],
                child: None,
                title: None,
                anchor: menu::MenuAnchor::Control(Default::default()),
                entries,
                index: 0,
            })
        }
    }
    pub(super) fn action(&mut self, mut action: Action, w: &mut Window, cx: &mut Cx) {
        if self.update_dialog_open() && matches!(action, Submit | Cancel) {
            self.update_action(
                if matches!(action, Cancel) {
                    updates::Cmd::Close
                } else {
                    updates::Cmd::Primary
                },
                w,
                cx,
            );
            cx.notify();
            return;
        }
        self.resize_column = None;
        if self.tabs.is_empty()
            && matches!(
                action,
                Close(_)
                    | CloseOthers(_)
                    | RefreshTab(_)
                    | Switch(_)
                    | SqlEdit(_)
                    | SelectSql
                    | Run
                    | RunAll
                    | RunCurrent
                    | RunSelection
                    | Explain
                    | Save
                    | Format
                    | ViewSql
                    | Design(_)
                    | SchemaEdit(_)
                    | Refresh
            )
        {
            return;
        }
        if self.settings.profiles.is_empty()
            && matches!(
                action,
                PickProfile
                    | PickDb
                    | Info(_)
                    | Database(_)
                    | Run
                    | RunAll
                    | RunCurrent
                    | RunSelection
                    | Explain
                    | NewTable
                    | Import
                    | Export
                    | Save
                    | Transaction
                    | History
            )
        {
            action = NewConnection;
        }
        self.dismiss_completion();
        let previous_menu = self.menu.take();
        if !matches!(action, ApplyLimit | CancelLimit | Noop) {
            self.limit_input = None;
        }
        if self.tab().batch.is_some()
            && matches!(
                action,
                Inline(..)
                    | Edit(..)
                    | Delete(_)
                    | Use(_)
                    | Design(_)
                    | Messages(true)
                    | ToggleFilter
                    | ToggleSearch
                    | SelectResult(_)
                    | InspectRow
                    | ApplyFilter
                    | ClearFilter
                    | FilterValue(..)
                    | FilterNull(_)
                    | Filter(_)
                    | Sort(_)
                    | ExtendSort(_)
                    | SortBy(_)
                    | JumpRow(_)
                    | Limit(_)
                    | ApplyLimit
                    | Page(_)
                    | Refresh
                    | Hide(_)
                    | Export
                    | Related(..)
                    | Transaction
            )
        {
            self.toast("Apply or discard the batch first", cx);
            return;
        }
        if !self.before_grid_action(&action, w, cx) {
            return;
        }
        if let Some((id, label)) = self.row_write()
            && (matches!(action, Close(_) | CloseOthers(_))
                || matches!(action, Stop) && !self.queries.contains_key(&self.tab().id)
                || matches!(action, RefreshTab(i) if self.tabs[i].id == id)
                || self.tab().id == id
                    && matches!(action, Design(_) | PickCell(..) | Refresh | Messages(_)))
        {
            self.toast(label, cx);
            return;
        }
        let target = self.tab().target.clone();
        let profile = target.profile;
        let editor = self.tab().editor.clone();
        let out = &self.tab().data;
        if self.active_busy().is_some()
            && matches!(
                action,
                Inline(..)
                    | Edit(..)
                    | Delete(_)
                    | Filter(_)
                    | FilterValue(..)
                    | FilterNull(_)
                    | ApplyFilter
                    | Remove(_)
                    | SortMenu
                    | Columns
                    | PageMenu
                    | SelectResult(_)
                    | JumpRow(_)
                    | Related(..)
                    | GoToRow
                    | Export
                    | Use(_)
            )
        {
            self.toast(
                self.row_write().map_or(
                    "Wait for the running statement or press Stop",
                    |(_, label)| label,
                ),
                cx,
            );
            return;
        }
        if matches!(
            action,
            Table(..) | Switch(_) | RefreshTab(_) | Close(_) | Open(..) | History | TargetQuery(..)
        ) {
            self.focus.focus(w, cx)
        }
        let mut page = out.page.clone();
        match action {
            Batch(cmd) => {
                if let Err(e) = self.batch_action(cmd, w, cx) {
                    self.toast(e.to_string(), cx)
                }
            }
            SqlEdit(cmd) => self.editor_action(cmd, w, cx),
            Software(cmd) => self.update_action(cmd, w, cx),
            QuickOpen => self.quick_open(w, cx),
            PickObject(i) => self.pick_object(i, w, cx),
            Submit if matches!(self.dialog.as_ref().map(|d| &d.kind), Some(Form::Finder(_))) => {
                self.pick_object(self.dialog.as_ref().unwrap().page, w, cx)
            }
            AskAi(cmd) => self.assistant_action(cmd, w, cx),
            Inline(r, c) => self.begin_edit(Some(r), c, w, cx),
            Edit(r, c) => self.begin_edit(r, c, w, cx),
            CellChoices => self.cell_choices(),
            CellValue(value) => self.set_cell(value, w, cx),
            PickCell(r, c) => {
                self.focus.focus(w, cx);
                self.tab_mut().selected = Some((r, c));
            }
            Submenu(entries) => {
                self.menu = previous_menu;
                self.submenu(entries, w);
            }
            Explore(cmd) => {
                if let Err(e) = self.explore(cmd, w, cx) {
                    self.toast(e.to_string(), cx)
                }
            }
            TargetQuery(t, name, sql) => {
                if let Some(i) = self
                    .tabs
                    .iter()
                    .position(|tab| tab.target == t && tab.saved_name.as_ref() == Some(&name))
                {
                    self.activate(i, cx);
                } else {
                    let saved = (!name.is_empty()).then(|| name.clone());
                    self.query(t, name, sql, cx);
                    if let Some(name) = saved {
                        self.selected_node = explorer::Node::Object(
                            self.tab().target.clone(),
                            "Queries",
                            name.clone(),
                        );
                        self.tab_mut().saved_name = Some(name);
                    }
                }
                self.tab().editor.read(cx).focus.clone().focus(w, cx);
            }
            ClearSearch => self.search.update(cx, |f, cx| f.set(String::new(), cx)),
            NewQuery => {
                self.query(target, "".into(), "".into(), cx);
                self.tab().editor.read(cx).focus.clone().focus(w, cx);
            }
            Open(title, sql) => {
                self.query(target, title, sql, cx);
                self.tab().editor.read(cx).focus.clone().focus(w, cx);
            }
            History => {
                if let Some(i) = self
                    .tabs
                    .iter()
                    .position(|t| t.history && t.target == target)
                {
                    self.activate(i, cx)
                } else {
                    self.query(target, "Query History".into(), "".into(), cx);
                    let search = Field::new(cx, "", "Search SQL or errors", false);
                    cx.observe(&search, |_, _, cx| cx.notify()).detach();
                    self.tab_mut().editor = search;
                    self.tab_mut().history = true
                }
            }
            HistoryStatusMenu => self.popup(vec![
                ("All statuses".into(), HistoryFilter(None)),
                ("Success".into(), HistoryFilter(Some(false))),
                ("Failed".into(), HistoryFilter(Some(true))),
            ]),
            HistoryFilter(status) => {
                self.tab_mut().history_status = status;
                self.tab_mut().preview_executed = false;
            }
            HistoryPreview => self.tab_mut().preview_executed = !self.tab().preview_executed,
            HistoryKeep => self.toggle_history(&target, cx),
            HistoryClearMenu => self.popup(vec![
                (
                    "Clear all history for this database".into(),
                    HistoryRemove(None),
                ),
                ("Cancel".into(), Noop),
            ]),
            HistoryRemove(id) => {
                if let Some(session) = self.sessions.get_mut(&target) {
                    session.history.retain(|e| id.is_some_and(|id| e.id != id));
                    self.tab_mut().history_selection = None;
                    self.tab_mut().preview_executed = false;
                    self.sync_history(&target, cx);
                }
            }
            HistorySelect(id) => {
                self.focus.focus(w, cx);
                self.tab_mut().history_selection = Some(id);
                self.tab_mut().preview_executed = false;
            }
            Table(t, name, structure) => {
                if !self.sessions.contains_key(&t) && self.settings.profiles[t.profile].online {
                    self.open_session(t.clone(), Table(t, name, structure), w, cx);
                    return;
                }
                let i = self
                    .tabs
                    .iter()
                    .position(|tab| tab.table.as_ref() == Some(&name) && tab.target == t)
                    .unwrap_or_else(|| {
                        self.serial += 1;
                        self.tabs
                            .push(Tab::new(self.serial, t, &name, "", Some(name.clone()), cx));
                        self.tabs.len() - 1
                    });
                self.tabs[i].structure = structure && self.tabs[i].batch.is_none();
                self.activate(i, cx);
            }
            Design(v) => {
                self.focus.focus(w, cx);
                self.tab_mut().structure = v;
                self.load_active(cx);
            }
            NewTable => self.new_design(w, cx),
            SchemaEdit(cmd) => {
                if let design::Cmd::Include(name) | design::Cmd::KeyOrder(name, _) = &cmd
                    && let Some(mut menu) = previous_menu
                    && let Some(i) = menu.entries.iter().position(|(_, a)| matches!(
                        a, SchemaEdit(design::Cmd::Include(n) | design::Cmd::KeyOrder(n, _)) if n == name
                    ))
                {
                    menu.index = i;
                    menu.highlighted = true;
                    self.menu = Some(menu);
                }
                self.schema_edit(cmd, w, cx)
            }
            Panel(cmd) => self.panel_edit(cmd, w, cx),
            Save if self.tab().structure => self.schema_edit(design::Cmd::Apply, w, cx),
            ViewSql => {
                let sql = if out.executed.is_empty() {
                    self.tab().table.as_deref().map(select).unwrap_or_default()
                } else {
                    out.executed.clone()
                };
                self.query(target, String::new(), sql, cx);
                self.tab().editor.read(cx).focus.clone().focus(w, cx);
            }
            Switch(i) => self.activate(i, cx),
            Close(i) => self.confirm_close(i, false, w, cx),
            CloseOthers(i) => self.confirm_close(i, true, w, cx),
            RefreshTab(i) => {
                self.tabs[i].invalidate_model(cx);
                self.tabs[i].stale = true;
                self.activate(i, cx);
            }
            SelectSql => editor.update(cx, |f, cx| {
                f.focus.focus(w, cx);
                f.select_all();
                w.notify_text_selection_changed(&f.focus);
                cx.notify()
            }),
            Toggle(k) => {
                if !self.opened.remove(&k) {
                    self.opened.insert(k);
                }
            }
            ToggleGroup(k) => {
                if !self.settings.collapsed_groups.remove(&k) {
                    self.settings.collapsed_groups.insert(k);
                }
                self.persist_group_state(cx);
            }
            Collapse => self.collapse_all(cx),
            Sidebar => self.sidebar = !self.sidebar,
            ToggleTheme => {
                self.settings.dark = Some(!self.theme.dark);
                self.persist(cx)
            }
            Dense => {
                self.settings.dense = !self.settings.dense;
                self.persist(cx)
            }
            FontSize(n) => {
                self.settings.font = (self.settings.font + n as f32).clamp(11., 24.);
                self.persist(cx)
            }
            Connect(i) => {
                let p = &self.settings.profiles[i];
                if p.online {
                    if let Err(e) = self.disconnect(i, cx) {
                        self.toast(e.to_string(), cx)
                    } else {
                        self.opened.remove(&format!("p{i}"));
                    }
                } else {
                    let t = p.target(i, &p.databases[0]);
                    self.action(Use(t), w, cx)
                }
            }
            Use(t) => {
                if self.tab().target != t && self.tab_in_transaction(self.tab()) {
                    self.toast("Commit or roll back before changing databases", cx);
                    return;
                }
                if !self.sessions.contains_key(&t) {
                    self.open_session(t.clone(), Use(t), w, cx);
                    return;
                }
                self.reveal_tables(&t, cx);
                self.idle.target = t.clone();
                if self.tab().table.is_none() && !self.tab().history {
                    let tab = self.tab_mut();
                    if tab.target != t {
                        tab.private_db = None;
                        tab.resume_grid = None;
                        tab.resume_connection = false;
                        tab.saved_name = None;
                        tab.assistant = None;
                    }
                    tab.target = t;
                    tab.log = false;
                    tab.log_expanded = false;
                    tab.stale = false;
                    tab.data = Default::default();
                    tab.install_results(vec![]);
                    tab.filter = None;
                    tab.error.clear();
                    tab.error_sql.clear();
                    tab.selected = None;
                    tab.hidden.clear();
                    tab.messages = false;
                } else if self.tab().target == t && self.tab().table.is_some() {
                    self.load_active(cx);
                }
            }
            PickProfile => self.popup(
                self.settings
                    .profiles
                    .iter()
                    .enumerate()
                    .map(|(i, p)| (p.name.clone(), Use(p.target(i, &p.databases[0]))))
                    .collect(),
            ),
            PickDb => {
                let mut entries: Vec<_> = self
                    .profile()
                    .databases
                    .iter()
                    .map(|d| (d.clone(), Use(self.profile().target(profile, d))))
                    .collect();
                entries.push(("+  New Database".into(), Database(profile)));
                self.popup(entries)
            }
            PickSchema => {
                let mut entries: Vec<_> = self
                    .session()
                    .into_iter()
                    .flat_map(|s| &s.schemas)
                    .map(|name| {
                        (
                            name.clone(),
                            Use(Target {
                                schema: name.clone(),
                                ..target.clone()
                            }),
                        )
                    })
                    .collect();
                if self.profile().kind == "PostgreSQL" && self.profile().online {
                    entries.push(("+  New Schema".into(), NewSchema(target)));
                }
                self.popup(entries)
            }
            CompleteSql => {
                editor.read(cx).focus.clone().focus(w, cx);
                self.update_completion(true, cx);
            }
            Run | RunCurrent | RunAll | RunSelection | Explain => {
                let field = editor.read(cx);
                if matches!(action, RunSelection) && field.selection().trim().is_empty() {
                    self.toast("Select SQL in the editor first.", cx);
                    return;
                }
                let dialect = sql::Dialect::for_engine(&self.profile().kind);
                let range = match action {
                    RunAll => 0..field.value.len(),
                    _ if !matches!(action, RunCurrent) && !field.selection().is_empty() => {
                        field.range()
                    }
                    _ => {
                        sql::current_range(&field.value, field.cursor, dialect).unwrap_or_default()
                    }
                };
                let mut sql = field.value[range.clone()].to_owned();
                if sql.trim().is_empty() {
                    field.focus.clone().focus(w, cx);
                    self.toast("Enter a query first.", cx);
                    return;
                }
                if matches!(action, Explain) {
                    if sql::statements(&sql, dialect).len() != 1 {
                        self.toast("Explain accepts one statement", cx);
                        return;
                    }
                    sql = if self.profile().kind == "SQLite"
                        || self
                            .session()
                            .is_some_and(|s| matches!(s.db, Some(Database::Local(_))))
                    {
                        format!("EXPLAIN QUERY PLAN {sql}")
                    } else {
                        format!("EXPLAIN {sql}")
                    }
                }
                let mut request = self.first();
                if !out.source.is_empty() && sql.trim() == out.source.trim() {
                    request.filters.clone_from(&out.page.filters);
                    request.sort.clone_from(&out.page.sort);
                }
                let origin = EditorOrigin {
                    revision: field.revision,
                    start: range.start,
                    prefix: sql.len() - range.len(),
                    dialect,
                };
                self.run_at(sql, request, RunMode::Editor, Some(origin), cx)
            }
            RunMenu => self.popup(vec![
                ("Run Current Statement".into(), RunCurrent),
                ("Run All".into(), RunAll),
                (
                    "Run Selection".into(),
                    if editor.read(cx).selection().trim().is_empty() {
                        Noop
                    } else {
                        RunSelection
                    },
                ),
                ("Explain Query Plan".into(), Explain),
                ("Format SQL".into(), Format),
            ]),
            Stop => {
                if let Some(busy) = self.active_busy() {
                    busy.cancel.store(true, Ordering::Relaxed)
                }
            }
            Format => editor.update(cx, |f, cx| {
                let sql = sqlformat::format(
                    &f.value,
                    &sqlformat::QueryParams::None,
                    sqlformat::FormatOptions {
                        uppercase: true,
                        indent: sqlformat::Indent::Spaces(4),
                        ..Default::default()
                    },
                );
                f.replace_all(&sql, w, cx)
            }),
            Transaction => self.popup(if self.tab_in_transaction(self.tab()) {
                vec![
                    ("Commit".into(), Sql("COMMIT;".into())),
                    ("Roll Back".into(), Sql("ROLLBACK;".into())),
                ]
            } else {
                vec![("Start Transaction".into(), Sql("BEGIN;".into()))]
            }),
            Sql(sql) => self.run(sql, self.first(), RunMode::Transaction, cx),
            Refresh => {
                if self.active_busy().is_none() {
                    self.tab_mut().invalidate_model(cx);
                }
                if self.tab().structure {
                    self.tab_mut().stale = true;
                    self.load_active(cx);
                } else {
                    self.refresh(RunMode::Page, cx);
                }
            }
            Page(index) => {
                page.index = index;
                self.repage(page, cx)
            }
            Related(name, sql) => {
                self.query(target, name, sql.clone(), cx);
                self.run(sql, self.first(), RunMode::RelatedRow, cx);
                self.focus.focus(w, cx);
            }
            CopyInspected(r, i) => {
                if let Some(value) = out.rows.get(r).and_then(|row| row.get(i)) {
                    self.action(Copy(value.as_deref().unwrap_or("NULL").into()), w, cx);
                }
            }
            InspectRow => {
                self.focus.focus(w, cx);
                let tab = self.tab_mut();
                tab.inspect = !tab.inspect;
                if tab.inspect && tab.selected.is_none() && !tab.data.rows.is_empty() {
                    tab.selected = (0..tab.data.cols.len())
                        .find(|i| !tab.hidden.contains(i))
                        .map(|i| (0, i));
                }
            }
            JumpRow(index) => {
                if index >= out.total || page.size == 0 {
                    return;
                }
                self.focus.focus(w, cx);
                let column = self
                    .tab()
                    .selected
                    .map(|(_, i)| i)
                    .or_else(|| (0..out.cols.len()).find(|i| !self.tab().hidden.contains(i)))
                    .unwrap_or(0);
                let row = index % page.size;
                page.index = index / page.size;
                if page.index != out.page.index && !out.source.is_empty() {
                    self.run(out.source.clone(), page, RunMode::Jump(row, column), cx);
                } else {
                    self.repage(page, cx);
                    self.tab_mut().selected = Some((row, column));
                    self.reveal_cell(row, column);
                }
            }
            Limit(0) | GoToRow => {
                let (kind, current) = if matches!(action, GoToRow) {
                    (
                        grid::NumberKind::Row,
                        page.index * page.size + self.tab().selected.map_or(0, |(r, _)| r) + 1,
                    )
                } else {
                    (grid::NumberKind::Size, page.size)
                };
                let input = Field::new(cx, &current.to_string(), "", false);
                input.update(cx, |f, cx| {
                    f.select_all();
                    f.focus.focus(w, cx);
                });
                self.limit_input = Some((input, kind));
            }
            CancelLimit => {
                self.limit_input = None;
                self.focus.focus(w, cx);
            }
            ApplyLimit => {
                if let Some((input, kind)) = &self.limit_input {
                    let n = input.read(cx).value.trim().parse::<usize>().unwrap_or(0);
                    let is_row = matches!(kind, grid::NumberKind::Row);
                    let max = if is_row { out.total } else { 10_000 };
                    if (1..=max).contains(&n) {
                        self.focus.focus(w, cx);
                        self.action(if is_row { JumpRow(n - 1) } else { Limit(n) }, w, cx);
                    } else {
                        input.read(cx).focus.clone().focus(w, cx);
                        self.toast(
                            if is_row {
                                format!("Enter a row from 1 to {max}")
                            } else {
                                "Enter a page size from 1 to 10,000".into()
                            },
                            cx,
                        );
                    }
                }
            }
            Limit(n) => {
                self.settings.limit = n;
                self.persist(cx);
                page.index = 0;
                page.size = n;
                self.repage(page, cx)
            }
            PageMenu => {
                let mut presets = vec![
                    20,
                    25,
                    50,
                    100,
                    200,
                    250,
                    500,
                    1000,
                    2000,
                    5000,
                    10000,
                    page.size.max(1),
                ];
                presets.sort_unstable();
                presets.dedup();
                let mut items: Vec<_> = presets
                    .into_iter()
                    .map(|n| (format!("{n} per page"), Limit(n)))
                    .collect();
                items.push(("Custom…".into(), Limit(0)));
                self.popup(items)
            }
            Filter(field) => self.open_filter(field, Op::Contains, String::new(), w, cx),
            FilterValue(i, value) => {
                let op = if value.is_empty() {
                    Op::Empty
                } else {
                    Op::Equals
                };
                self.open_filter(Some(i), op, value, w, cx);
                self.apply_filter(cx);
            }
            FilterNull(i) => {
                self.open_filter(Some(i), Op::Null, String::new(), w, cx);
                self.apply_filter(cx);
            }
            OperatorMenu => self.popup(
                Op::ALL
                    .into_iter()
                    .map(|op| (op.label().into(), SetOperator(op)))
                    .collect(),
            ),
            SetOperator(op) => {
                if let Some(f) = self.tab_mut().filter.as_mut() {
                    f.op = op;
                    if op.needs_value() {
                        f.input.read(cx).focus.clone().focus(w, cx);
                    } else {
                        self.focus.focus(w, cx);
                    }
                }
            }
            PinFilter(join) => {
                if let Some(f) = self.tab_mut().filter.as_mut()
                    && let Some(term) = f.draft(cx)
                {
                    f.pinned.push(term);
                    f.join = join;
                    f.op = Op::Contains;
                    f.input.update(cx, |input, cx| {
                        input.set(String::new(), cx);
                        input.focus.focus(w, cx);
                    });
                }
            }
            ToggleFilterJoin(i) => {
                if let Some(f) = self.tab_mut().filter.as_mut()
                    && i > 0
                {
                    if let Some(term) = f.pinned.get_mut(i) {
                        term.join.toggle();
                    } else if i == f.pinned.len() {
                        f.join.toggle();
                    }
                }
            }
            UnpinFilter(i) => {
                if let Some(f) = self.tab_mut().filter.as_mut()
                    && i < f.pinned.len()
                {
                    f.pinned.remove(i);
                    if let Some(first) = f.pinned.first_mut() {
                        first.join = FilterJoin::And;
                    } else {
                        f.join = FilterJoin::And;
                    }
                }
            }
            FilterMenu => {
                let mut items = vec![("All columns".to_string(), FilterField(None))];
                items.extend(
                    out.cols
                        .iter()
                        .enumerate()
                        .map(|(i, c)| (c.name.clone(), FilterField(Some(i)))),
                );
                self.popup(items)
            }
            FilterField(field) => {
                if let Some(f) = self.tab_mut().filter.as_mut() {
                    f.field = field;
                    if field.is_none() {
                        f.op = Op::Contains;
                    }
                    if f.op.needs_value() {
                        f.input.read(cx).focus.clone().focus(w, cx);
                    } else {
                        self.focus.focus(w, cx);
                    }
                }
            }
            ToggleSearch | ToggleFilter => {
                let by_column = matches!(action, ToggleFilter);
                if self
                    .tab()
                    .filter
                    .as_ref()
                    .is_some_and(|f| !by_column || f.field.is_some())
                {
                    self.action(ClearFilter, w, cx);
                } else {
                    let first = (0..out.cols.len()).find(|i| !self.tab().hidden.contains(i));
                    self.open_filter(
                        if by_column { first } else { None },
                        Op::Contains,
                        String::new(),
                        w,
                        cx,
                    );
                }
            }
            ApplyFilter => self.apply_filter(cx),
            ClearFilter => {
                self.focus.focus(w, cx);
                self.tab_mut().filter = None;
                self.apply_filter(cx)
            }
            SortMenu => {
                let mut items = Vec::new();
                for (i, col) in out.cols.iter().enumerate() {
                    for desc in [false, true] {
                        items.push((col.name.clone(), SortBy(Some((i, desc)))));
                    }
                }
                items.push(("Clear Sort".into(), SortBy(None)));
                self.popup(items);
                if let Some(menu) = &mut self.menu {
                    menu.kind = MenuKind::Sort;
                    menu.index = page
                        .sort
                        .first()
                        .map_or(0, |&(i, desc)| 2 * i + usize::from(desc));
                }
            }
            ExtendSort(i) => {
                if let Some(j) = page.sort.iter().position(|(c, _)| *c == i) {
                    if page.sort[j].1 {
                        page.sort.remove(j);
                    } else {
                        page.sort[j].1 = true;
                    }
                } else {
                    page.sort.push((i, false));
                }
                page.index = 0;
                self.repage(page, cx);
            }
            Sort(i) => {
                let sort = match page.sort.first() {
                    Some(&(c, true)) if c == i => None,
                    Some(&(c, false)) if c == i => Some((i, true)),
                    _ => Some((i, false)),
                };
                self.action(SortBy(sort), w, cx);
            }
            SortBy(sort) => {
                page.sort = sort.into_iter().collect();
                page.index = 0;
                self.repage(page, cx);
            }
            Columns => {
                let mut items: Vec<_> = out
                    .cols
                    .iter()
                    .enumerate()
                    .map(|(i, c)| (c.name.clone(), Hide(i)))
                    .collect();
                items.push(("Show All".into(), ResetColumns));
                items.push(("Reset Column Widths".into(), ResetWidths));
                self.popup(items);
                if let Some(menu) = &mut self.menu {
                    menu.kind = MenuKind::Columns;
                }
            }
            Hide(i) => {
                let tab = self.tab_mut();
                if !tab.hidden.remove(&i) && tab.hidden.len() + 1 < tab.data.cols.len() {
                    tab.hidden.insert(i);
                    if let Some((r, c)) = tab.selected
                        && c == i
                    {
                        tab.selected = (0..tab.data.cols.len())
                            .find(|n| !tab.hidden.contains(n))
                            .map(|n| (r, n));
                    }
                }
                if let Some(mut menu) = previous_menu.filter(|m| m.kind == MenuKind::Columns) {
                    menu.index = i;
                    self.menu = Some(menu);
                }
            }
            ResetColumns => self.tab_mut().hidden.clear(),
            ResetWidths => self.reset_widths(cx),
            Log => {
                self.tab_mut().log = !self.tab().log;
                self.tab_mut().log_expanded = false;
            }
            ExpandLog => self.tab_mut().log_expanded = !self.tab().log_expanded,
            Full => {
                self.tab_mut().expanded = !self.tab().expanded;
                if self.tab().table.is_some() {
                    self.sidebar = !self.tab().expanded;
                }
            }
            SelectResult(i) => {
                self.focus.focus(w, cx);
                self.tab_mut().choose_result(i);
            }
            Messages(v) => self.tab_mut().messages = v,
            Copy(v) => {
                cx.write_to_clipboard(ClipboardItem::new_string(v));
                self.toast("Copied", cx)
            }

            Noop => {}
            other => self.panel_action(other, w, cx),
        }
        self.restore_row_draft(w, cx);
        cx.notify();
    }
    fn refresh_focused(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.edit.is_some() || self.limit_input.is_some() {
            return;
        }
        if self.dialog.is_some() {
            if self
                .menu
                .as_ref()
                .is_none_or(|m| m.kind == MenuKind::Models)
            {
                self.refresh_models(w, cx);
            }
            return;
        }
        let tab = self.tab();
        let action = if let Some(menu) = &self.menu {
            // A context menu may refer to a different tab or object than the active one.
            menu.entries
                .iter()
                .find_map(|(_, a)| a.is_refresh().then(|| a.clone()))
                .unwrap_or(Noop)
        } else if self.sidebar && self.tree_focus.is_focused(w) {
            self.node_refresh(&self.focused_node)
        } else if self.sidebar && self.search.read(cx).focus.is_focused(w) {
            if self.session().is_none() {
                return;
            }
            self.node_refresh(&explorer::Node::Database(tab.target.clone()))
        } else if self.active_busy().is_some()
            || tab.history
            || (!tab.structure && !self.focus.is_focused(w))
            || !tab.can_refresh()
            || tab.structure && tab.designer.as_ref().is_some_and(|d| d.dirty(cx))
        {
            return;
        } else if tab.structure && tab.designer.is_some() {
            SchemaEdit(design::Cmd::Reload)
        } else {
            Refresh
        };
        if !matches!(action, Noop) {
            self.action(action, w, cx);
        }
    }

    pub(super) fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Cx) {
        let k = &e.keystroke;
        let cmd = k.modifiers.platform || k.modifiers.control;
        if cmd && k.key == "r" && !k.modifiers.shift && !k.modifiers.alt {
            cx.stop_propagation();
            if !e.is_held {
                self.refresh_focused(w, cx);
            }
            return;
        }
        if !cmd
            && self.menu.is_none()
            && self.dialog.is_none()
            && self.edit.is_none()
            && self.focus.is_focused(w)
            && !self.tab().structure
            && !self.tab().messages
            && !self.tab().history
            && self.resize_key(&k.key, k.modifiers.shift, w, cx)
        {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let selected = self
            .tab()
            .selected
            .filter(|_| self.focus.is_focused(w) && !self.tab().messages && !self.tab().structure);
        let action = if let Some(menu) = &mut self.menu {
            if menu.child.is_some() && matches!(k.key.as_str(), "escape" | "left") {
                menu.child = None;
                cx.notify();
                cx.stop_propagation();
                return;
            }
            let menu = if let Some(child) = menu.child.as_deref_mut() {
                child
            } else {
                menu
            };
            let n = menu.entries.len();
            match k.key.as_str() {
                "home" | "end" if matches!(menu.kind, MenuKind::Plain | MenuKind::Models) => {
                    let home = k.key == "home";
                    menu.index = if home { n - 1 } else { 0 };
                    menu.step(home);
                    Noop
                }
                "left" | "right" if menu.kind == MenuKind::Sort && menu.index < n - 1 => {
                    menu.index = menu.index / 2 * 2 + usize::from(k.key == "right");
                    Noop
                }
                "up" | "down" if menu.kind == MenuKind::Sort => {
                    let rows = n / 2 + 1;
                    let delta = if k.key == "up" { rows - 1 } else { 1 };
                    let row = (menu.index / 2 + delta) % rows;
                    menu.index = (2 * row + menu.index % 2).min(n - 1);
                    Noop
                }
                "up" => {
                    menu.step(false);
                    Noop
                }
                "down" => {
                    menu.step(true);
                    Noop
                }
                "right" if menu.highlighted && matches!(menu.entries[menu.index].1, Submenu(_)) => {
                    menu.entries[menu.index].1.clone()
                }
                "left" | "right" if menu.highlighted => match &menu.entries[menu.index].1 {
                    SchemaEdit(design::Cmd::Include(name) | design::Cmd::KeyOrder(name, _)) => {
                        SchemaEdit(design::Cmd::KeyOrder(name.clone(), Some(k.key == "right")))
                    }
                    _ => Noop,
                },
                "left" | "right" => Noop,
                "enter" | "space" if menu.highlighted => menu.entries[menu.index].1.clone(),
                "enter" | "space" => Noop,
                _ => {
                    self.menu = None;
                    Noop
                }
            }
        } else if self
            .limit_input
            .as_ref()
            .is_some_and(|(f, _)| f.read(cx).focus.is_focused(w))
        {
            match k.key.as_str() {
                "enter" => ApplyLimit,
                "escape" | "tab" => CancelLimit,
                _ => return,
            }
        } else if let Some(edit) = &self.edit {
            match k.key.as_str() {
                "escape" => Cancel,
                "enter" => Submit,
                "s" if cmd => Submit,
                "tab" => {
                    let next = edit.move_focus(k.modifiers.shift);
                    self.focus_cell(next, w, cx);
                    cx.stop_propagation();
                    return;
                }
                "j" | "t" if cmd => NewQuery,
                "w" if cmd => Close(self.active),
                _ => return,
            }
        } else if self.creating_schema() {
            cx.stop_propagation();
            return;
        } else if let Some(dialog) = &mut self.dialog {
            match k.key.as_str() {
                "up" | "down" if matches!(dialog.kind, Form::Finder(_)) => {
                    if let Form::Finder(f) = &dialog.kind {
                        let n = f.matches.len().max(1);
                        dialog.page = (dialog.page + if k.key == "up" { n - 1 } else { 1 }) % n;
                    }
                    Noop
                }
                "escape" => Cancel,
                "enter" => Submit,
                "s" if cmd
                    && !matches!(
                        dialog.kind,
                        Form::RestoreWorkspace { .. } | Form::SoftwareUpdate
                    ) =>
                {
                    Submit
                }
                "tab" => {
                    let order = dialog.tab_order();
                    let n = order.len();
                    if n > 0 {
                        let idx = order
                            .iter()
                            .position(|&i| dialog.fields[i].1.read(cx).focus.is_focused(w));
                        let next =
                            idx.map_or(0, |i| (i + if k.modifiers.shift { n - 1 } else { 1 }) % n);
                        dialog.fields[order[next]]
                            .1
                            .read(cx)
                            .focus
                            .clone()
                            .focus(w, cx);
                    }
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                _ => return,
            }
        } else if self.tab().filter.as_ref().is_some_and(|f| {
            f.input.read(cx).focus.is_focused(w)
                || (!f.op.needs_value()
                    && self.focus.is_focused(w)
                    && !self.tab().structure
                    && !self.tab().messages
                    && f.changed(&self.tab().data.page.filters, cx))
        }) && matches!(k.key.as_str(), "enter" | "escape")
        {
            if k.key == "escape" {
                ClearFilter
            } else {
                ApplyFilter
            }
        } else if self.tab().structure && k.key == "escape" {
            SchemaEdit(design::Cmd::Select(None))
        } else if self.tab().structure && k.modifiers.alt && matches!(k.key.as_str(), "up" | "down")
        {
            SchemaEdit(design::Cmd::Move(if k.key == "up" { -1 } else { 1 }))
        } else if cmd {
            match k.key.as_str() {
                "f" if !self.tab().structure && !self.tab().data.cols.is_empty() => Filter(None),
                "g" if self.tab().data.total > 0
                    && !self.tab().messages
                    && !self.tab().structure =>
                {
                    GoToRow
                }
                "p" => QuickOpen,
                "j" | "t" => NewQuery,
                "h" if k.modifiers.shift => History,
                "enter" if self.tab().table.is_none() && !self.tab().history => {
                    if k.modifiers.shift { RunAll } else { Run }
                }
                "s" => Save,
                "w" => Close(self.active),
                "b" => Sidebar,
                "," => Preferences,
                "k" => {
                    self.sidebar = true;
                    self.search.read(cx).focus.clone().focus(w, cx);
                    cx.notify();
                    return;
                }
                "c" if selected.is_some() => {
                    let (r, c) = selected.unwrap();
                    Copy(self.tab().data.visible(r, c))
                }
                "q" => {
                    cx.quit();
                    return;
                }
                _ => return,
            }
        } else {
            match k.key.as_str() {
                "space" if selected.is_some() => InspectRow,
                "escape" if self.tab().inspect && self.focus.is_focused(w) => InspectRow,
                "escape" => {
                    self.search.update(cx, |f, cx| f.set(String::new(), cx));
                    self.focus.focus(w, cx);
                    self.tab_mut().selected = None;
                    Noop
                }
                "enter"
                    if let explorer::Node::Connection(i) = self.selected_node
                        && self.settings.profiles.get(i).is_some_and(|p| !p.online) =>
                {
                    Connect(i)
                }
                "up" | "down" | "left" | "right" if selected.is_some() => {
                    let tab = self.tab();
                    let (r, c) = selected.unwrap();
                    let cell = match k.key.as_str() {
                        "up" => (r.saturating_sub(1), c),
                        "down" => ((r + 1).min(tab.data.rows.len() - 1), c),
                        "left" => (
                            r,
                            (0..c).rev().find(|i| !tab.hidden.contains(i)).unwrap_or(c),
                        ),
                        _ => (
                            r,
                            (c + 1..tab.data.cols.len())
                                .find(|i| !tab.hidden.contains(i))
                                .unwrap_or(c),
                        ),
                    };
                    self.reveal_cell(cell.0, cell.1);
                    PickCell(cell.0, cell.1)
                }
                "enter" if selected.is_some() => {
                    let (r, c) = selected.unwrap();
                    Inline(r, c)
                }
                _ => return,
            }
        };
        if !matches!(action, Noop) {
            self.action(action, w, cx)
        }
        cx.notify();
        cx.stop_propagation();
    }
}
