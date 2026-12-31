use super::*;

pub(super) type Entries = Vec<(String, Action)>;
#[derive(Clone, Copy)]
pub(super) enum MenuAnchor {
    Point(Point<Pixels>),
    Control(Bounds<Pixels>),
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TargetMenu {
    Editor,
    Tab(usize),
    Column(usize),
    Cell(usize, usize),
}

pub fn context<E: InteractiveElement>(el: E, target: TargetMenu, cx: &Cx) -> E {
    el.on_mouse_down(
        MouseButton::Right,
        cx.listener(move |s, _, w, cx| {
            cx.stop_propagation();
            s.open_context(target, w, cx);
        }),
    )
}
fn entry(name: &str, action: Action) -> (String, Action) {
    (name.to_owned(), action)
}
fn enabled(condition: bool, action: Action) -> Action {
    if condition { action } else { Noop }
}

impl Action {
    pub(super) fn is_refresh(&self) -> bool {
        matches!(
            self,
            Refresh | RefreshTab(_) | Explore(explorer::Cmd::Refresh(..))
        )
    }
}

impl Menu {
    pub fn index_keys(&self) -> bool {
        self.entries.iter().any(|(_, a)| {
            matches!(
                a,
                SchemaEdit(design::Cmd::Include(_) | design::Cmd::KeyOrder(_, _))
            )
        })
    }

    pub fn panel_bounds(&self, child: bool, width: f32, height: f32) -> Bounds<Pixels> {
        let margin = 8.;
        let gap = 4.;
        let wide = self.index_keys() || self.kind == MenuKind::Models;
        let w = (if wide { 312_f32 } else { 232_f32 }).min((width - 2. * margin).max(0.));
        let mut h = self.panel_height(child, height);
        let (x, y) = match self.anchor {
            MenuAnchor::Point(pos) => (
                f32::from(pos.x),
                f32::from(pos.y) + if self.title.is_some() { gap } else { 0. },
            ),
            MenuAnchor::Control(rect) => {
                let left = f32::from(rect.left());
                let x = if left + w <= width - margin {
                    left
                } else {
                    f32::from(rect.right()) - w
                };
                let top = f32::from(rect.top()) - gap;
                let bottom = f32::from(rect.bottom()) + gap;
                let above = top - margin;
                let below = height - margin - bottom;
                // Scroll on the roomier side instead of covering the trigger.
                let y = if h > below && above > below {
                    h = h.min(above.max(0.));
                    top - h
                } else {
                    h = h.min(below.max(0.));
                    bottom
                };
                (x, y)
            }
        };
        Bounds::new(
            point(
                px(x.min(width - w - margin).max(margin)),
                px(y.min(height - h - margin).max(margin)),
            ),
            size(px(w), px(h)),
        )
    }

    pub fn item_symbol(&self, i: usize, parent: Option<&Menu>) -> Option<&'static str> {
        let (label, action) = &self.entries[i];
        let icon = symbol(label, action);
        if icon.is_some() || (i != 0 && !self.section_before(i)) {
            return icon;
        }
        // Reuse the parent icon only when the whole section lacks a visual cue.
        let end = self
            .breaks
            .iter()
            .copied()
            .find(|&b| b > i)
            .unwrap_or(self.entries.len());
        if self.entries[i + 1..end]
            .iter()
            .any(|(label, action)| symbol(label, action).is_some())
        {
            return None;
        }
        match action {
            Copy(_) => Some("copy"),
            Explore(explorer::Cmd::Open(..)) => Some("square-terminal"),
            _ => parent
                .and_then(|m| m.entries.get(m.index))
                .and_then(|(label, action)| symbol(label, action))
                .or(Some("arrow-right")),
        }
    }

    // Separators never take a keyboard position or become an action.
    pub fn section_before(&self, i: usize) -> bool {
        if i == 0 {
            return false;
        }
        if self.kind != MenuKind::Plain {
            return matches!(self.entries[i].1, SortBy(None) | ResetColumns);
        }
        self.breaks.contains(&i)
    }
    pub fn row_height(&self, child: bool) -> f32 {
        if self.title.is_some() || child {
            25.
        } else {
            27.
        }
    }
    pub fn panel_height(&self, child: bool, height: f32) -> f32 {
        let count = if self.kind == MenuKind::Sort {
            self.entries.len() / 2 + 1
        } else {
            self.entries.len()
        };
        let head = if self.title.is_some() || self.kind != MenuKind::Plain {
            27.
        } else {
            0.
        };
        let rules = (1..self.entries.len())
            .filter(|&i| self.section_before(i))
            .count();
        (count as f32 * self.row_height(child) + 12. + head + rules as f32 * 9.).min(height - 16.)
    }
    pub fn step(&mut self, forward: bool) {
        let n = self.entries.len();
        if !self.highlighted {
            self.index = if forward { n - 1 } else { 0 };
        }
        self.highlighted = true;
        for _ in 0..n {
            self.index = (self.index + if forward { 1 } else { n - 1 }) % n;
            if !matches!(self.entries[self.index].1, Noop) {
                break;
            }
        }
        let item = self.index
            + usize::from(self.title.is_some() || self.kind == MenuKind::Models)
            + self.breaks.iter().filter(|&&i| i <= self.index).count();
        self.scroll.scroll_to_item(item);
    }
}
fn symbol(label: &str, a: &Action) -> Option<&'static str> {
    match a {
        Remove(Removal::Group(_) | Removal::TableGroup(..)) => Some("folder-minus"),
        Remove(Removal::Empty(..) | Removal::Tables(_, _, true)) => Some("eraser"),
        Remove(_) => Some("trash"),
        Delete(_) => Some("trash"),
        Related(..) => Some("link-horizontal"),
        Table(_, _, true) => Some("table-properties"),
        Table(..) | Explore(explorer::Cmd::Open(_, _, false)) => Some("table-2"),
        Profile(_) | Rename(..) => Some("pencil"),
        Connect(_) => Some(if label == "Disconnect" {
            "unplug"
        } else {
            "plug"
        }),
        NewConnection | Explore(explorer::Cmd::ConnectIn(_)) => Some("plug"),
        Group | Explore(explorer::Cmd::Members(..)) => Some(if label.starts_with("New") {
            "folder-plus"
        } else {
            "list-checks"
        }),
        Explore(explorer::Cmd::Index(..)) => Some("key-round"),
        Explore(explorer::Cmd::Design(_)) => Some("plus"),
        Explore(explorer::Cmd::Transfer(_, _, true)) => Some("file-up"),
        Explore(explorer::Cmd::Transfer(_, _, false) | explorer::Cmd::SaveSql(..)) | Export => {
            Some("file-down")
        }
        Explore(explorer::Cmd::Json(..)) => Some("file-braces"),
        Explore(explorer::Cmd::Dump(..) | explorer::Cmd::Move(..)) => None,
        Collapse => Some("chevrons-down-up"),
        Explore(explorer::Cmd::Clear) => Some("x"),
        Submenu(_) => Some(match label {
            "Column Options" => "columns-3",
            "Copy" => "copy",
            "Move to Group" => "folder-input",
            _ => "database-backup",
        }),
        _ => match label {
            "Run Selection" => "play",
            "Query History" => "rotate-ccw-clock",
            "Format SQL" => "text-align-start",
            "New Query" | "Open Query" => "square-terminal",
            "Open Tab" => "panel-left",
            "Close Tab" => "x",
            "Copy SQL" | "Copy Value" => "copy",
            "Sort Ascending" => "arrow-up",
            "Add to Sort" => "arrow-down",
            "Filter by Column" | "Filter by Value" => "list-filter",
            "Hide Column" => "columns-3",
            "Refresh" => "refresh-cw",
            "Inspect Row" => "table-properties",
            "Edit Row" => "square-pen",
            "Add Row" => "plus",
            "New Database…" | "Open Database" => "database",
            "New Schema…" | "Open Schema" => "layers",
            _ => return None,
        }
        .into(),
    }
}
pub fn shortcut(label: &str) -> Option<&'static str> {
    match label {
        "Save Query…" => Some("⌘ S"),
        "Query History" => Some("⇧ ⌘ H"),
        "Run All" => Some("⇧ ⌘ Enter"),
        "Select All" => Some("⌘ A"),
        "Complete SQL" => Some("Ctrl Space"),
        "Copy Value" => Some("⌘ C"),
        "Go to Row…" => Some("⌘ G"),
        "Close Tab" => Some("⌘ W"),
        _ => None,
    }
}
pub(super) fn sections(groups: Vec<Entries>) -> (Entries, Vec<usize>) {
    let mut breaks = vec![];
    let mut entries = vec![];
    for section in groups.into_iter().filter(|s| !s.is_empty()) {
        if !entries.is_empty() {
            breaks.push(entries.len());
        }
        entries.extend(section);
    }
    (entries, breaks)
}
impl Workspace {
    pub(super) fn grouped_menu(&mut self, w: &Window, title: String, groups: Vec<Entries>) {
        let (entries, breaks) = sections(groups);
        self.popup(entries);
        if let Some(menu) = self.menu.as_mut() {
            menu.anchor = MenuAnchor::Point(w.mouse_position());
            menu.title = Some(title);
            menu.breaks = breaks;
            menu.highlighted = false;
        }
    }
    pub(super) fn open_context(&mut self, target: TargetMenu, w: &mut Window, cx: &mut Cx) {
        use TargetMenu::*;
        let idle = self.active_busy().is_none();
        if let Cell(r, i) = target {
            if self.edit.is_some() {
                return;
            }
            self.action(PickCell(r, i), w, cx);
        }
        let tab = self.tab();
        let out = &tab.data;
        let column_groups = |i: usize| {
            vec![
                vec![
                    entry("Sort Ascending", enabled(idle, SortBy(Some((i, false))))),
                    entry("Sort Descending", enabled(idle, SortBy(Some((i, true))))),
                    entry(
                        if out.page.sort.iter().any(|(j, _)| *j == i) {
                            "Cycle Sort Direction"
                        } else {
                            "Add to Sort"
                        },
                        enabled(idle, ExtendSort(i)),
                    ),
                    entry(
                        "Clear Sort",
                        enabled(idle && !out.page.sort.is_empty(), SortBy(None)),
                    ),
                ],
                vec![
                    entry("Filter by Column", enabled(idle, Filter(Some(i)))),
                    entry("Copy Column Name", Copy(out.cols[i].name.clone())),
                ],
                vec![
                    entry(
                        "Hide Column",
                        enabled(tab.hidden.len() + 1 < out.cols.len(), Hide(i)),
                    ),
                    entry(
                        "Show All Columns",
                        enabled(!tab.hidden.is_empty(), ResetColumns),
                    ),
                    entry("Reset Column Widths", ResetWidths),
                ],
                vec![entry(
                    "Refresh",
                    enabled(idle && tab.can_refresh(), Refresh),
                )],
            ]
        };
        let (title, groups) = match target {
            Editor => {
                let f = tab.editor.read(cx);
                let selected = f.selection();
                let text = if selected.is_empty() {
                    &f.value
                } else {
                    selected
                };
                let ready = idle && !f.value.trim().is_empty() && self.profile().online;
                (
                    tab.title.clone(),
                    vec![
                        vec![
                            entry(
                                "Run Selection",
                                enabled(ready && !selected.trim().is_empty(), RunSelection),
                            ),
                            entry("Run Current Statement", enabled(ready, RunCurrent)),
                            entry("Run All", enabled(ready, RunAll)),
                            entry("Explain", enabled(ready, Explain)),
                        ],
                        vec![
                            entry("Find…", SqlEdit(editor::Cmd::Find(false))),
                            entry("Replace…", SqlEdit(editor::Cmd::Find(true))),
                            entry("SQL Snippets…", SqlEdit(editor::Cmd::Snippets)),
                            entry("Complete SQL", CompleteSql),
                            entry("Format SQL", enabled(!f.value.trim().is_empty(), Format)),
                            entry("Save Query…", Save),
                            entry("Query History", History),
                        ],
                        vec![
                            entry("Copy SQL", enabled(!text.is_empty(), Copy(text.to_owned()))),
                            entry("Select All", SelectSql),
                        ],
                    ],
                )
            }
            Tab(i) => {
                let t = &self.tabs[i];
                let table = t.table.as_deref();
                let kind = if t.history {
                    "History"
                } else if table.is_some() {
                    "Table tab"
                } else {
                    "Query tab"
                };
                let mut open = vec![entry("Open Tab", Switch(i))];
                if let Some(n) = table.filter(|n| !n.is_empty()) {
                    let sql = if t.data.executed.is_empty() {
                        select(n)
                    } else {
                        t.data.executed.clone()
                    };
                    open.push(entry(
                        "View SQL",
                        TargetQuery(t.target.clone(), String::new(), sql),
                    ));
                    if self
                        .sessions
                        .get(&t.target)
                        .is_some_and(|s| s.schema.tables.iter().any(|v| v == n))
                    {
                        open.push(entry(
                            "Design Table…",
                            Table(t.target.clone(), n.into(), true),
                        ));
                    }
                    open.push(entry("Refresh", enabled(idle, RefreshTab(i))));
                } else if !t.history && table.is_none() {
                    open.push(entry(
                        "Duplicate Query",
                        TargetQuery(
                            t.target.clone(),
                            String::new(),
                            t.editor.read(cx).value.clone(),
                        ),
                    ));
                }
                open.push(entry(
                    "New Query",
                    TargetQuery(t.target.clone(), String::new(), String::new()),
                ));
                open.push(entry("Copy Name", Copy(t.title.clone())));
                (
                    format!("{kind} · {}", t.title),
                    vec![
                        open,
                        vec![
                            entry("Close Tab", Close(i)),
                            entry(
                                "Close Other Tabs",
                                enabled(self.tabs.len() > 1, CloseOthers(i)),
                            ),
                        ],
                    ],
                )
            }
            Column(i) => (format!("Column · {}", out.cols[i].name), column_groups(i)),
            Cell(r, i) => {
                let row = &out.rows[r];
                let editable = idle && out.editable.is_some();
                let name = &out.cols[i].name;
                let mut groups = vec![
                    vec![
                        entry(
                            if tab.inspect {
                                "Close Inspector"
                            } else {
                                "Inspect Row"
                            },
                            InspectRow,
                        ),
                        entry("Go to Row…", enabled(idle, GoToRow)),
                        entry("Edit Row", enabled(editable, Inline(r, i))),
                        entry(
                            "Add Row",
                            enabled(
                                idle && out.editable.as_ref().is_some_and(|p| p.insert),
                                Edit(None, 0),
                            ),
                        ),
                    ],
                    vec![
                        entry(
                            "Copy Value",
                            Copy(row[i].clone().unwrap_or_else(|| "NULL".into())),
                        ),
                        entry(
                            "Copy Row",
                            Copy(
                                row.iter()
                                    .map(|v| v.as_deref().unwrap_or("NULL"))
                                    .collect::<Vec<_>>()
                                    .join("\t"),
                            ),
                        ),
                        entry("Copy Row as JSON", Copy(out.row_json(r))),
                    ],
                    vec![
                        entry(
                            "Filter by Value",
                            enabled(
                                idle,
                                if row[i].is_none() {
                                    FilterNull(i)
                                } else {
                                    FilterValue(i, out.visible(r, i))
                                },
                            ),
                        ),
                        entry("Column Options", Submenu(column_groups(i))),
                        entry("Export Results…", enabled(idle, Export)),
                    ],
                ];
                if let Some(name) = &tab.table {
                    let links = self
                        .session()
                        .and_then(|s| s.schema.references.get(name))
                        .or_else(|| out.grid_metadata.as_ref().map(|m| &m.references));
                    if let Some(links) = links {
                        let mut related = Vec::new();
                        for link in links {
                            if let Some(sql) = link.lookup(out, r, i) {
                                let fields = link
                                    .columns
                                    .iter()
                                    .map(|(_, parent)| parent.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ");
                                related.push((
                                    format!("Open {} ({fields})", link.table),
                                    enabled(idle, Related(link.table.clone(), sql)),
                                ));
                            }
                        }
                        if !related.is_empty() {
                            groups.insert(1, related);
                        }
                    }
                }
                if editable && tab.table.is_some() {
                    groups.push(vec![entry("Delete Row…", Delete(r))]);
                }
                (format!("Cell · {name}"), groups)
            }
        };
        self.grouped_menu(w, title, groups);
        if let Some(m) = self.menu.as_mut() {
            m.target = Some(target);
        }
        cx.notify();
    }

    pub(super) fn close_tabs(&mut self, ids: &[usize], cx: &mut Cx) {
        let current = self.tab().id;
        let next = self
            .tabs
            .iter()
            .take(self.active)
            .filter(|t| !ids.contains(&t.id))
            .count();
        let target = self.tab().target.clone();
        self.tabs.retain(|t| !ids.contains(&t.id));
        if self.tabs.is_empty() {
            self.idle.target = target;
            self.activate(0, cx);
        } else {
            let i = self
                .tabs
                .iter()
                .position(|t| t.id == current)
                .unwrap_or_else(|| next.min(self.tabs.len() - 1));
            self.activate(i, cx);
        }
    }
    pub(super) fn confirm_close(&mut self, i: usize, others: bool, w: &mut Window, cx: &mut Cx) {
        let mut ids = vec![];
        let mut dirty = 0;
        for (j, t) in self.tabs.iter().enumerate() {
            if (j != i) != others {
                continue;
            }
            ids.push(t.id);
            let sql = &t.editor.read(cx).value;
            let saved = t
                .saved_name
                .as_ref()
                .and_then(|n| self.settings.saved.get(&t.target.key())?.get(n));
            if t.pending_rows()
                || t.designer.as_ref().is_some_and(|d| d.dirty(cx))
                || (!t.history
                    && t.table.is_none()
                    && saved.map_or_else(|| !sql.trim().is_empty(), |original| original != sql))
            {
                dirty += 1;
            }
        }
        if self.tabs.iter().any(|t| {
            ids.contains(&t.id) && (self.queries.contains_key(&t.id) || self.tab_in_transaction(t))
        }) {
            self.toast(
                "Stop running queries and finish transactions before closing",
                cx,
            );
            return;
        }
        if dirty == 0 {
            self.close_tabs(&ids, cx);
            return;
        }
        let mut d = if !others && !self.tabs[i].pending_rows() && self.tabs[i].designer.is_some() {
            Dialog::new(Form::CloseDraft(i), "Close Tab", "Discard")
        } else {
            Dialog::new(
                Form::CloseTabs(ids),
                if others {
                    "Close Other Tabs"
                } else {
                    "Close Tab"
                },
                "Discard",
            )
        };
        d.info = if dirty == 1 {
            "Discard unsaved changes in one tab?".into()
        } else {
            format!("Discard unsaved changes in {dirty} tabs?")
        };
        self.show_dialog(d, w, cx);
    }
}
impl Tab {
    pub fn can_refresh(&self) -> bool {
        self.data.explain
            || !self.data.source.is_empty()
            || self.table.as_ref().is_some_and(|n| !n.is_empty())
    }
}
