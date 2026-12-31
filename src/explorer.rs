use super::*;
use anyhow::{Context as _, Result, ensure};
use db::DumpMode;

type Entries = Vec<(String, Action)>;
#[derive(Clone, PartialEq, Eq)]
pub enum Node {
    Root,
    Connection(usize),
    Database(Target),
    Schema(Target),
    Folder(Target, &'static str),
    Object(Target, &'static str, String),
    Group(Option<Target>, String),
}
#[derive(Clone)]
pub enum Cmd {
    Design(Target),
    Index(Target, String),
    Info(Target),
    ConnectIn(String),
    Refresh(Node, Vec<Target>),
    CopyDdl(Target, String),
    Dump(Target, Option<Vec<String>>, DumpMode),
    Json(Target, Option<Vec<String>>),
    SaveSql(String, String),
    Transfer(Target, Option<String>, bool),
    Members(Option<Target>, Option<String>, Vec<String>, bool),
    Check(Option<String>),
    Move(Option<Target>, Vec<String>, String),
    Open(Option<Target>, Vec<String>, bool),
    Clear,
}
#[derive(Default)]
pub struct Selection {
    scope: Option<Target>,
    names: Vec<String>,
    multi: bool,
}
impl Selection {
    pub fn active(&self) -> bool {
        self.multi && !self.names.is_empty()
    }
}
#[derive(Clone)]
pub struct Members {
    pub scope: Option<Target>,
    pub original: Option<String>,
    pub names: Vec<String>,
    pub selected: Vec<String>,
    pub select_only: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ConnectionItem {
    Group(usize),
    Profile { index: usize, row: usize },
}

impl ConnectionItem {
    pub(super) fn row(self) -> usize {
        match self {
            Self::Group(index) => index,
            Self::Profile { row, .. } => row,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TableKind {
    Root,
    Group,
    Table,
}

pub(super) struct TableItem {
    pub target: Target,
    pub kind: TableKind,
    pub name: String,
    pub row: usize,
}

impl TableItem {
    pub fn can_drop_on(&self, dest: &Self) -> bool {
        self.target == dest.target
            && (self.kind != dest.kind || self.name != dest.name)
            && (self.kind == TableKind::Table
                || self.kind == TableKind::Group && dest.kind == TableKind::Group)
    }
}

impl Workspace {
    // Profile indices are part of Target and must stay stable across a move.
    pub(super) fn sidebar_profiles(&self) -> Vec<usize> {
        // Count hidden members too so opening a group mid-drag doesn't
        // change row comparisons or the visual order of a multi-selection.
        let groups: HashMap<_, _> = self.settings.groups.iter().zip(1..).collect();
        let mut order: Vec<_> = (0..self.settings.profiles.len()).collect();
        order.sort_by_key(|&i| {
            let p = &self.settings.profiles[i];
            (
                groups.get(&p.group).copied().unwrap_or(0),
                p.sidebar_position.unwrap_or(usize::MAX),
            )
        });
        order
    }

    pub(super) fn drop_connection(
        &mut self,
        source: ConnectionItem,
        destination: Option<ConnectionItem>,
        after: bool,
        cx: &mut Cx,
    ) {
        use ConnectionItem::{Group, Profile};
        if Some(source) == destination {
            return;
        }
        match source {
            Group(from) => {
                let Some(Group(to)) = destination else {
                    return;
                };
                let groups = &mut self.settings.groups;
                if from >= groups.len() || to >= groups.len() {
                    return;
                }
                let at = to + usize::from(after) - usize::from(from < to);
                if at == from {
                    return;
                }
                let name = groups.remove(from);
                groups.insert(at, name);
            }
            Profile { index: from, .. } => {
                let profiles = &self.settings.profiles;
                let Some(source) = profiles.get(from) else {
                    return;
                };
                let mut order = self.sidebar_profiles();
                let multi = self.selection.active() && self.chosen(None, &source.name);
                let moving: Vec<_> = order
                    .iter()
                    .copied()
                    .filter(|&i| i == from || multi && self.chosen(None, &profiles[i].name))
                    .collect();
                order.retain(|i| !moving.contains(i));
                let (group, at) = match destination {
                    None => (String::new(), order.len()),
                    Some(Group(i)) => {
                        let Some(name) = self.settings.groups.get(i) else {
                            return;
                        };
                        (name.clone(), order.len())
                    }
                    Some(Profile { index, .. }) => {
                        let Some(at) = order.iter().position(|&i| i == index) else {
                            return;
                        };
                        (profiles[index].group.clone(), at + usize::from(after))
                    }
                };
                order.splice(at..at, moving.iter().copied());
                for (pos, i) in order.into_iter().enumerate() {
                    self.settings.profiles[i].sidebar_position = Some(pos);
                }
                for i in moving {
                    self.settings.profiles[i].group = group.clone();
                }
                self.expand_connection_group(from);
                self.selected_node = Node::Connection(from);
                self.selection = Default::default();
            }
        }
        self.persist(cx);
        cx.notify();
    }
}

impl Workspace {
    pub(super) fn drop_table_item(
        &mut self,
        source: &TableItem,
        dest: &TableItem,
        after: bool,
        cx: &mut Cx,
    ) {
        use TableKind::*;
        let t = &source.target;
        if !source.can_drop_on(dest) || !self.sessions.contains_key(t) {
            return;
        }
        let key = t.key();
        if source.kind == Group {
            let mut names: Vec<_> = self
                .ordered_table_groups(&key)
                .into_iter()
                .map(|(n, _)| n.clone())
                .collect();
            let (Some(from), Some(to)) = (
                names.iter().position(|n| n == &source.name),
                names.iter().position(|n| n == &dest.name),
            ) else {
                return;
            };
            let name = names.remove(from);
            names.insert(to, name);
            self.settings.table_order.entry(key).or_default().groups = names;
        } else {
            // Resolve by name against the full tree, even when search hides siblings.
            let rows = self.group_tables(t, "");
            let multi = self.selection.active() && self.chosen(Some(t), &source.name);
            let moving: Vec<String> = rows
                .iter()
                .flat_map(|(_, names)| names)
                .copied()
                .filter(|n| **n == source.name || multi && self.chosen(Some(t), n))
                .cloned()
                .collect();
            if !moving.contains(&source.name) || dest.kind == Table && moving.contains(&dest.name) {
                return;
            }
            let Some((group, siblings)) = rows.iter().find(|(g, names)| match dest.kind {
                Root => g.is_empty(),
                Group => *g == dest.name,
                Table => names.contains(&&dest.name),
            }) else {
                return;
            };
            let group = group.to_string();
            let ungrouped = group
                .is_empty()
                .then(|| siblings.iter().copied().cloned().collect());
            let moving_set: HashSet<_> = moving.iter().collect();
            let groups = self.settings.table_groups.entry(key.clone()).or_default();
            let order = self.settings.table_order.entry(key.clone()).or_default();
            if let Some(names) = ungrouped {
                order.ungrouped = names;
            }
            for members in groups
                .values_mut()
                .chain(std::iter::once(&mut order.ungrouped))
            {
                members.retain(|n| !moving_set.contains(n));
            }
            let members = if group.is_empty() {
                &mut order.ungrouped
            } else {
                self.settings
                    .collapsed_groups
                    .remove(&group_key(Some(t), &group));
                groups.get_mut(&group).expect("validated table group")
            };
            let at = if dest.kind == Table {
                members
                    .iter()
                    .position(|n| *n == dest.name)
                    .expect("drop anchor is not in the moving selection")
                    + usize::from(after)
            } else {
                members.len()
            };
            members.splice(at..at, moving);
            self.opened.insert(format!("{key}Tables"));
            self.selected_node = Node::Object(t.clone(), "Tables", source.name.clone());
            self.selection = Default::default();
        }
        self.persist(cx);
        cx.notify();
    }

    pub(super) fn node_context<E: InteractiveElement + ParentElement>(
        &self,
        el: E,
        node: Node,
        cx: &Cx,
    ) -> E {
        let el = match self.busy.as_ref().map(|busy| &busy.operation) {
            Some(Operation::RefreshSidebar(source)) if source == &node => {
                el.child(ui::spinner(self.theme).debug_selector(|| "sidebar-refresh".into()))
            }
            _ => el,
        };
        let focused = node.clone();
        el.capture_any_mouse_down(cx.listener(move |s, e: &MouseDownEvent, w, cx| {
            if matches!(e.button, MouseButton::Left | MouseButton::Right) {
                s.focused_node = focused.clone();
                s.tree_focus.focus(w, cx);
            }
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |s, _, w, cx| {
                cx.stop_propagation();
                s.open_node(node.clone(), w);
                cx.notify();
            }),
        )
    }
}
fn entry(label: &str, a: Action) -> (String, Action) {
    (label.into(), a)
}
fn enabled(condition: bool, a: Action) -> Action {
    if condition { a } else { Noop }
}
fn dump(t: &Target, names: Option<Vec<String>>) -> (String, Action) {
    let modes = [
        ("Structure and Data", DumpMode::Full),
        ("Structure Only", DumpMode::Schema),
        ("Data Only", DumpMode::Data),
    ];
    entry(
        "Dump SQL",
        enabled(
            names.as_ref().is_none_or(|v| !v.is_empty()),
            Submenu(vec![
                modes
                    .into_iter()
                    .map(|(label, mode)| {
                        entry(label, Explore(Cmd::Dump(t.clone(), names.clone(), mode)))
                    })
                    .collect(),
            ]),
        ),
    )
}
fn file_stem(name: &str) -> String {
    name.replace(['/', '\\', ':', '\0'], "_")
}
fn table_group_key(target: &str, name: &str) -> String {
    format!("{target}table-group:{name}")
}
pub fn group_key(scope: Option<&Target>, name: &str) -> String {
    scope.map_or_else(
        || format!("group:{name}"),
        |t| table_group_key(&t.key(), name),
    )
}

impl Workspace {
    // Loading a branch should not retarget the active editor, even if the
    // user switches tabs before the catalog arrives.
    pub(super) fn load_branch(&mut self, target: Target, cx: &mut Cx) {
        let tab_id = self.tab().id;
        self.with_database(
            target.clone(),
            Operation::Connect {
                target: target.clone(),
                tab_id,
            },
            cx,
            |_, _| Ok(()),
            move |s, result, cx| {
                match result {
                    Ok(()) => {
                        s.opened.extend([target.database_key(), target.key()]);
                        if s.tabs.is_empty() {
                            s.idle.target = target;
                        }
                    }
                    Err(e) => s.toast(e.to_string(), cx),
                }
                if s.tab().id != tab_id {
                    s.load_active(cx);
                }
            },
        );
    }

    pub(super) fn group_expanded(&self, key: &str) -> bool {
        !self.settings.collapsed_groups.contains(key)
    }

    pub(super) fn persist_group_state(&mut self, cx: &mut Cx) {
        if let Err(e) = self.store.save_group_state(&self.settings) {
            self.toast(e.to_string(), cx);
        }
    }

    pub(super) fn collapse_all(&mut self, cx: &mut Cx) {
        self.opened.clear();
        let s = &mut self.settings;
        let before = s.collapsed_groups.len();
        s.collapsed_groups
            .extend(s.groups.iter().map(|g| group_key(None, g)));
        for (target, groups) in &s.table_groups {
            s.collapsed_groups
                .extend(groups.keys().map(|g| table_group_key(target, g)));
        }
        if s.collapsed_groups.len() != before {
            self.persist_group_state(cx);
        }
    }

    fn expand_connection_group(&mut self, index: usize) -> bool {
        let Some(profile) = self.settings.profiles.get(index) else {
            return false;
        };
        !profile.group.is_empty()
            && self
                .settings
                .collapsed_groups
                .remove(&group_key(None, &profile.group))
    }

    pub(super) fn reveal_connection_group(&mut self, index: usize, cx: &mut Cx) {
        if self.expand_connection_group(index) {
            self.persist_group_state(cx);
        }
    }

    pub(super) fn reveal_tables(&mut self, t: &Target, cx: &mut Cx) {
        self.reveal_connection_group(t.profile, cx);
        self.expand_table_path(t);
    }

    pub(super) fn expand_table_path(&mut self, t: &Target) {
        self.opened.extend([
            format!("p{}", t.profile),
            t.database_key(),
            t.key(),
            format!("{}Tables", t.key()),
        ]);
    }

    pub(super) fn chosen(&self, scope: Option<&Target>, name: &str) -> bool {
        self.selection.scope.as_ref() == scope && self.selection.names.iter().any(|n| n == name)
    }
    fn member_names(&self, scope: Option<&Target>) -> Vec<String> {
        match scope {
            Some(t) => self
                .sessions
                .get(t)
                .map(|s| s.schema.tables.clone())
                .unwrap_or_default(),
            None => self
                .settings
                .profiles
                .iter()
                .map(|p| p.name.clone())
                .collect(),
        }
    }
    pub(super) fn node_selected(&self, node: &Node) -> bool {
        if self.selection.active() {
            return match node {
                Node::Connection(i) => self.chosen(None, &self.settings.profiles[*i].name),
                Node::Object(t, "Tables", name) => self.chosen(Some(t), name),
                _ => false,
            };
        }
        match (&self.selected_node, node) {
            (Node::Database(a), Node::Database(b)) => a.same_database(b),
            _ => self.selected_node == *node,
        }
    }

    pub(super) fn click_node(
        &mut self,
        node: &Node,
        branch_key: Option<&str>,
        event: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        match node {
            Node::Connection(i) => {
                let name = self.settings.profiles[*i].name.clone();
                if self.pick_node(None, &name, event, cx) {
                    return;
                }
                if self.tabs.is_empty() {
                    let p = &self.settings.profiles[*i];
                    self.idle.target = p.target(*i, &p.databases[0]);
                }
            }
            Node::Object(t, "Tables", name) => {
                if self.pick_node(Some(t.clone()), name, event, cx) {
                    return;
                }
            }
            _ => {
                self.selection = Selection::default();
                if let Node::Database(t) | Node::Schema(t) = node
                    && self.tabs.is_empty()
                    && self.sessions.contains_key(t)
                {
                    self.idle.target = t.clone();
                }
            }
        }
        self.selected_node = node.clone();
        cx.notify();
        if event.click_count != 2 {
            return;
        }
        if let Some(key) = branch_key {
            self.toggle_node(node, key.to_owned(), w, cx);
            return;
        }
        let action = match node {
            Node::Connection(i) if !self.settings.profiles[*i].online => Connect(*i),
            Node::Object(t, "Queries", name) => TargetQuery(
                t.clone(),
                name.clone(),
                self.settings.saved[&t.key()][name].clone(),
            ),
            Node::Object(t, "Indexes", name) => Explore(Cmd::Index(t.clone(), name.clone())),
            Node::Object(t, _, name) => Table(t.clone(), name.clone(), false),
            _ => return,
        };
        self.action(action, w, cx);
    }

    pub(super) fn toggle_node(&mut self, node: &Node, key: String, w: &mut Window, cx: &mut Cx) {
        let action = match node {
            Node::Group(..) => ToggleGroup(key),
            Node::Database(t) | Node::Schema(t) => {
                if !self.sessions.contains_key(t) {
                    self.load_branch(t.clone(), cx);
                    return;
                }
                if self.tabs.is_empty() {
                    self.idle.target = t.clone();
                }
                Toggle(key)
            }
            Node::Connection(_) | Node::Folder(..) => Toggle(key),
            _ => return,
        };
        self.action(action, w, cx);
    }

    fn pick_node(
        &mut self,
        scope: Option<Target>,
        name: &str,
        e: &MouseDownEvent,
        cx: &mut Cx,
    ) -> bool {
        let multi = e.modifiers.platform || e.modifiers.control;
        let range = e.modifiers.shift;
        if self.selection.scope != scope || !(multi || range) {
            self.selection = Selection {
                scope: scope.clone(),
                names: vec![],
                multi: false,
            };
        }
        self.selection.multi = multi || range;
        if range && let Some(first) = self.selection.names.first() {
            let order = self.visible_members(scope.as_ref(), cx);
            if let (Some(a), Some(b)) = (
                order.iter().position(|n| n == first),
                order.iter().position(|n| n == name),
            ) {
                let mut names = order[a.min(b)..=a.max(b)].to_vec();
                if a > b {
                    names.reverse()
                }
                self.selection.names = names;
                cx.notify();
                return true;
            }
        }
        if let Some(i) = self.selection.names.iter().position(|n| n == name) {
            self.selection.names.remove(i);
        } else {
            self.selection.names.push(name.into());
        }
        cx.notify();
        multi || range
    }
    fn visible_members(&self, t: Option<&Target>, cx: &Cx) -> Vec<String> {
        let filter = self.search.read(cx).value.to_lowercase();
        let mut list = vec![];
        if let Some(t) = t {
            for (group, names) in self.group_tables(t, &filter) {
                if group.is_empty()
                    || !filter.is_empty()
                    || self.group_expanded(&group_key(Some(t), group))
                {
                    list.extend(names.into_iter().cloned());
                }
            }
        } else {
            let order = self.sidebar_profiles();
            for g in std::iter::once("").chain(self.settings.groups.iter().map(String::as_str)) {
                if g.is_empty() || !filter.is_empty() || self.group_expanded(&group_key(None, g)) {
                    list.extend(
                        order
                            .iter()
                            .map(|&i| &self.settings.profiles[i])
                            .filter(|p| {
                                p.group == g
                                    && (p.online || p.name.to_lowercase().contains(&filter))
                            })
                            .map(|p| p.name.clone()),
                    );
                }
            }
        }
        list
    }
    fn ordered_table_groups<'a>(&'a self, key: &str) -> Vec<(&'a String, &'a Vec<String>)> {
        let Some(groups) = self.settings.table_groups.get(key) else {
            return vec![];
        };
        let mut result: Vec<_> = groups.iter().collect();
        if let Some(order) = self.settings.table_order.get(key) {
            let positions: HashMap<_, _> = order.groups.iter().zip(0..).collect();
            result.sort_by_key(|(name, _)| positions.get(*name).copied().unwrap_or(usize::MAX));
        }
        result
    }

    pub(super) fn group_tables<'a>(
        &'a self,
        t: &Target,
        filter: &str,
    ) -> Vec<(&'a str, Vec<&'a String>)> {
        let key = t.key();
        let tables = &self.sessions[t].schema.tables;
        let matches = |name: &&String| filter.is_empty() || name.to_lowercase().contains(filter);
        let groups = self.ordered_table_groups(&key);
        let order = self.settings.table_order.get(&key);
        if groups.is_empty() && order.is_none() {
            return vec![("", tables.iter().filter(matches).collect())];
        }
        // Never show stale names or lose new tables when the catalog changes.
        let mut remaining: HashSet<_> = tables.iter().filter(matches).collect();
        let mut out = vec![("", vec![])];
        for (group, members) in groups {
            let names = members.iter().filter_map(|n| remaining.take(n)).collect();
            out.push((group.as_str(), names));
        }
        if let Some(order) = order {
            out[0]
                .1
                .extend(order.ungrouped.iter().filter_map(|n| remaining.take(n)));
        }
        out[0]
            .1
            .extend(tables.iter().filter(|n| remaining.contains(*n)));
        out
    }
    fn move_menu(&self, scope: Option<Target>, names: Vec<String>) -> (String, Action) {
        let groups = match &scope {
            Some(t) => self
                .ordered_table_groups(&t.key())
                .into_iter()
                .map(|(name, _)| name.clone())
                .collect(),
            None => self.settings.groups.clone(),
        };
        let mut items = vec![entry(
            "New Group…",
            Explore(Cmd::Members(scope.clone(), None, names.clone(), false)),
        )];
        for name in groups {
            items.push(entry(
                &name,
                Explore(Cmd::Move(scope.clone(), names.clone(), name.clone())),
            ));
        }
        items.push(entry(
            "Ungroup",
            Explore(Cmd::Move(scope, names, String::new())),
        ));
        entry("Move to Group", Submenu(vec![items]))
    }
    // Resolve the current sessions at invocation time, including multi-selection.
    pub(super) fn node_refresh(&self, node: &Node) -> Action {
        let targets = match node {
            Node::Root | Node::Object(_, "Queries", _) => return Noop,
            Node::Connection(i) => {
                let Some(p) = self.settings.profiles.get(*i) else {
                    return Noop;
                };
                let multi = self.selection.names.len() > 1 && self.chosen(None, &p.name);
                if !multi && !p.online {
                    return Noop;
                }
                self.sessions
                    .keys()
                    .filter(|t| {
                        if multi {
                            self.chosen(None, &self.settings.profiles[t.profile].name)
                        } else {
                            t.profile == *i
                        }
                    })
                    .cloned()
                    .collect()
            }
            Node::Group(None, group) => self
                .sessions
                .keys()
                .filter(|t| self.settings.profiles[t.profile].group == *group)
                .cloned()
                .collect(),
            Node::Database(t)
            | Node::Schema(t)
            | Node::Folder(t, _)
            | Node::Object(t, ..)
            | Node::Group(Some(t), _) => vec![t.clone()],
        };
        Explore(Cmd::Refresh(node.clone(), targets))
    }

    fn batch_menu(
        &self,
        source: Node,
        scope: Option<Target>,
        names: Vec<String>,
        group: Option<String>,
    ) -> Entries {
        let mut entries = vec![];
        let active = !names.is_empty();
        if let Some(g) = &group {
            let k = group_key(scope.as_ref(), g);
            if scope.is_none() {
                entries.push(entry("New Connection…", Explore(Cmd::ConnectIn(g.clone()))));
            }
            entries.push(entry(
                if self.group_expanded(&k) {
                    "Collapse Group"
                } else {
                    "Expand Group"
                },
                ToggleGroup(k),
            ));
        }
        if scope.is_some() {
            entries.push(entry(
                "Open All Tables",
                enabled(
                    active,
                    Explore(Cmd::Open(scope.clone(), names.clone(), false)),
                ),
            ));
        }
        entries.push(entry(
            if scope.is_some() {
                "Query Tables"
            } else {
                "Open Query Tabs"
            },
            enabled(
                active,
                Explore(Cmd::Open(scope.clone(), names.clone(), true)),
            ),
        ));
        entries.push(entry("Copy Names", enabled(active, Copy(names.join("\n")))));
        entries.push(if group.is_some() {
            entry(
                "Manage Group…",
                Explore(Cmd::Members(
                    scope.clone(),
                    group.clone(),
                    names.clone(),
                    false,
                )),
            )
        } else {
            self.move_menu(scope.clone(), names.clone())
        });
        if let Some(t) = scope {
            entries.push(entry(
                "Export JSON",
                enabled(active, Explore(Cmd::Json(t.clone(), Some(names.clone())))),
            ));
            entries.push(dump(&t, Some(names.clone())));
            entries.push(entry("Refresh", self.node_refresh(&source)));
            if let Some(group) = &group {
                entries.push(entry(
                    "Remove Group…",
                    Remove(Removal::TableGroup(t.clone(), group.clone())),
                ));
            }
            entries.push(entry(
                "Empty Tables…",
                enabled(
                    active,
                    Remove(Removal::Tables(t.clone(), names.clone(), true)),
                ),
            ));
            entries.push(entry(
                "Delete Tables…",
                enabled(active, Remove(Removal::Tables(t, names, false))),
            ));
        } else {
            entries.push(entry("Refresh", self.node_refresh(&source)));
            if let Some(g) = &group {
                entries.push(entry("Remove Group…", Remove(Removal::Group(g.clone()))));
            }
        }
        if group.is_none() {
            entries.push(entry("Clear Selection", Explore(Cmd::Clear)));
        }
        entries
    }
    pub(super) fn open_node(&mut self, node: Node, w: &Window) {
        let source = node.clone();
        let (title, entries) = match node {
            Node::Root => {
                let mut v = vec![
                    entry("New Connection…", NewConnection),
                    entry("New Connection Group…", Group),
                ];
                if self.profile().online {
                    v.push(entry(
                        "New Table Group…",
                        Explore(Cmd::Members(
                            Some(self.tab().target.clone()),
                            None,
                            vec![],
                            false,
                        )),
                    ));
                }
                v.push(entry("Collapse All", Collapse));
                ("Connections".into(), v)
            }
            Node::Group(scope, g) => {
                let names = if let Some(t) = &scope {
                    self.group_tables(t, "")
                        .into_iter()
                        .find(|(n, _)| *n == g)
                        .map(|(_, ns)| ns.into_iter().cloned().collect())
                        .unwrap_or_default()
                } else {
                    self.settings
                        .profiles
                        .iter()
                        .filter(|p| p.group == g)
                        .map(|p| p.name.clone())
                        .collect()
                };
                (g.clone(), self.batch_menu(source, scope, names, Some(g)))
            }
            Node::Connection(i) => {
                let p = &self.settings.profiles[i];
                if self.chosen(None, &p.name) && self.selection.names.len() > 1 {
                    (
                        format!("{} connections", self.selection.names.len()),
                        self.batch_menu(source, None, self.selection.names.clone(), None),
                    )
                } else {
                    let target = p.target(i, &p.databases[0]);
                    let mut items = vec![
                        entry(
                            if p.online {
                                "Disconnect"
                            } else {
                                "Open Connection"
                            },
                            Connect(i),
                        ),
                        entry("Edit Connection…", Profile(i)),
                        entry("Duplicate Connection…", Duplicate(i)),
                        entry("Connection Info", Info(i)),
                    ];
                    if p.online {
                        items.extend([
                            entry(
                                "New Query",
                                TargetQuery(target.clone(), "".into(), "".into()),
                            ),
                            entry("New Database…", Database(i)),
                            entry(
                                "Dump Database",
                                Submenu(vec![
                                    p.databases
                                        .iter()
                                        .map(|db| {
                                            entry(
                                                db,
                                                Explore(Cmd::Dump(
                                                    p.target(i, db),
                                                    None,
                                                    DumpMode::Full,
                                                )),
                                            )
                                        })
                                        .collect(),
                                ]),
                            ),
                        ]);
                    }
                    items.push(entry("Copy Name", Copy(p.name.clone())));
                    items.push(self.move_menu(None, vec![p.name.clone()]));
                    items.push(entry("Refresh", self.node_refresh(&source)));
                    items.push(entry(
                        "Remove Connection…",
                        enabled(true, Remove(Removal::Connection(i))),
                    ));
                    (p.name.clone(), items)
                }
            }
            Node::Database(t) | Node::Schema(t) => {
                let profile = &self.settings.profiles[t.profile];
                let schema = matches!(source, Node::Schema(_));
                let pg_database = !schema && profile.kind == "PostgreSQL";
                let title = if schema {
                    t.schema.clone()
                } else {
                    t.db.clone()
                };
                let mut items = vec![
                    entry(
                        if schema {
                            "Open Schema"
                        } else {
                            "Open Database"
                        },
                        Use(t.clone()),
                    ),
                    entry(
                        "New Query",
                        TargetQuery(t.clone(), String::new(), String::new()),
                    ),
                ];
                if pg_database {
                    items.push(entry("New Schema…", NewSchema(t.clone())));
                } else {
                    items.extend([
                        entry("New Table…", Explore(Cmd::Design(t.clone()))),
                        entry(
                            "New Group…",
                            Explore(Cmd::Members(Some(t.clone()), None, vec![], false)),
                        ),
                    ]);
                }
                if !schema {
                    if !pg_database {
                        items.push(entry("New Database…", Database(t.profile)));
                    }
                    items.push(entry("Connection Info", Explore(Cmd::Info(t.clone()))));
                }
                if !pg_database {
                    items.extend([
                        entry("Import…", Explore(Cmd::Transfer(t.clone(), None, true))),
                        entry("Export JSON", Explore(Cmd::Json(t.clone(), None))),
                        dump(&t, None),
                    ]);
                }
                items.push(entry("Copy Name", Copy(title.clone())));
                items.push(entry("Refresh", self.node_refresh(&source)));
                if !schema {
                    let can_delete = profile.kind != "SQLite"
                        && profile.databases.len() > 1
                        && !self.has_transaction(t.profile, Some(&t.db));
                    items.push(entry(
                        "Delete Database…",
                        enabled(can_delete, Remove(Removal::Database(t))),
                    ));
                }
                (title, items)
            }
            Node::Folder(t, kind) => {
                let k = format!("{}{kind}", t.key());
                let mut items = vec![entry(
                    if self.opened.contains(&k) {
                        "Collapse"
                    } else {
                        "Expand"
                    },
                    Toggle(k),
                )];
                let tables = &self.sessions[&t].schema.tables;
                let example = tables
                    .first()
                    .map_or_else(|| "table_name".into(), |n| ident(n));
                match kind {
                    "Tables" => items.extend([
                        entry("New Table…", Explore(Cmd::Design(t.clone()))),
                        entry(
                            "Select Tables…",
                            enabled(
                                !tables.is_empty(),
                                Explore(Cmd::Members(Some(t.clone()), None, vec![], true)),
                            ),
                        ),
                        entry(
                            "New Group…",
                            Explore(Cmd::Members(Some(t.clone()), None, vec![], false)),
                        ),
                        entry("Import…", Explore(Cmd::Transfer(t.clone(), None, true))),
                        entry(
                            "Export JSON",
                            enabled(!tables.is_empty(), Explore(Cmd::Json(t.clone(), None))),
                        ),
                        dump(&t, Some(tables.clone())),
                    ]),
                    "Views" => items.push(entry(
                        "New View",
                        TargetQuery(
                            t.clone(),
                            "".into(),
                            format!("CREATE VIEW view_name AS\nSELECT * FROM {example};"),
                        ),
                    )),
                    "Indexes" => items.push(entry(
                        "New Index",
                        TargetQuery(
                            t.clone(),
                            "".into(),
                            format!("CREATE INDEX index_name ON {example} (column_name);"),
                        ),
                    )),
                    _ => items.push(entry(
                        "New Query",
                        TargetQuery(t.clone(), "".into(), "".into()),
                    )),
                }
                items.push(entry("Refresh", self.node_refresh(&source)));
                (kind.into(), items)
            }
            Node::Object(t, kind, name) => {
                if kind == "Tables"
                    && self.chosen(Some(&t), &name)
                    && self.selection.names.len() > 1
                {
                    (
                        format!("{} tables", self.selection.names.len()),
                        self.batch_menu(source, Some(t), self.selection.names.clone(), None),
                    )
                } else {
                    let items = self.object_entries(source, t, kind, &name);
                    (name, items)
                }
            }
        };
        let category = |(label, a): &(String, Action)| match a {
            Remove(_) => 3,
            Explore(Cmd::Transfer(..) | Cmd::Json(..) | Cmd::SaveSql(..)) => 2,
            Submenu(_) if label.starts_with("Dump") => 2,
            Rename(..) | DuplicateTable(..) | Explore(Cmd::Members(..)) => 1,
            Submenu(_) if label == "Move to Group" => 1,
            Explore(Cmd::Refresh(..) | Cmd::Clear) | Collapse => 4,
            _ => 0,
        };
        let groups = entries
            .chunk_by(|a, b| category(a) == category(b))
            .map(|chunk| chunk.to_vec())
            .collect();
        self.grouped_menu(w, title, groups);
    }
    fn object_entries(&self, source: Node, t: Target, kind: &str, n: &str) -> Entries {
        let name = n.to_owned();
        if kind == "Queries" {
            let sql = self.settings.saved[&t.key()][n].clone();
            return vec![
                entry(
                    "Open Query",
                    TargetQuery(t.clone(), name.clone(), sql.clone()),
                ),
                entry(
                    "Duplicate Query",
                    TargetQuery(t.clone(), "".into(), sql.clone()),
                ),
                entry("Copy SQL", Copy(sql.clone())),
                entry("Export SQL", Explore(Cmd::SaveSql(name.clone(), sql))),
                entry("Delete Query…", Remove(Removal::Query(t, name))),
            ];
        }
        let ddl = self.sessions[&t].schema.ddl.get(n).cloned();
        let copy_ddl = match &ddl {
            Some(sql) if !sql.is_empty() => Copy(sql.clone()),
            _ if kind == "Tables" => Explore(Cmd::CopyDdl(t.clone(), name.clone())),
            _ => Noop,
        };
        let mut copy = vec![
            entry("Copy Name", Copy(name.clone())),
            entry("Copy DDL", copy_ddl),
        ];
        let mut v = vec![];
        let table = kind == "Tables";
        let index = kind == "Indexes";
        if index {
            v.push(entry(
                "Open Index",
                Explore(Cmd::Index(t.clone(), name.clone())),
            ));
        } else {
            v.push(entry(
                if table { "Open Table" } else { "Open View" },
                Table(t.clone(), name.clone(), false),
            ));
            copy.push(entry("Copy SELECT", Copy(select(n))));
        }
        if table {
            v.push(entry("Design Table…", Table(t.clone(), name.clone(), true)));
        } else if !index || ddl.as_ref().is_some_and(|v| !v.is_empty()) {
            v.push(entry(
                "View Definition",
                TargetQuery(t.clone(), "".into(), ddl.unwrap_or_default()),
            ));
        }
        if !index {
            v.push(entry(
                if table { "Query Table" } else { "Query View" },
                TargetQuery(t.clone(), "".into(), select(n)),
            ));
        }
        if table {
            v.push(entry("New Table…", Explore(Cmd::Design(t.clone()))));
        }
        v.push(entry("Copy", Submenu(vec![copy])));
        if table {
            v.extend([
                entry("Rename…", Rename(t.clone(), name.clone())),
                entry("Duplicate Table…", DuplicateTable(t.clone(), name.clone())),
                self.move_menu(Some(t.clone()), vec![name.clone()]),
                entry(
                    "Import Data…",
                    Explore(Cmd::Transfer(t.clone(), Some(name.clone()), true)),
                ),
            ]);
        }
        if !index {
            v.push(entry(
                "Export Data…",
                Explore(Cmd::Transfer(t.clone(), Some(name.clone()), false)),
            ));
        }
        if table {
            v.push(dump(&t, Some(vec![name.clone()])));
        }
        v.push(entry("Refresh", self.node_refresh(&source)));
        if table {
            v.push(entry(
                "Empty Table…",
                Remove(Removal::Empty(t.clone(), name.clone())),
            ));
        }
        let removal = match kind {
            "Views" => Removal::View(t, name),
            "Indexes" => Removal::Index(t, name),
            _ => Removal::Table(t, name),
        };
        v.push((format!("{}…", removal.title()), Remove(removal)));
        v
    }

    pub(super) fn has_transaction(&self, profile: usize, db: Option<&str>) -> bool {
        self.sessions
            .iter()
            .any(|(t, s)| t.profile == profile && db.is_none_or(|n| t.db == n) && s.transaction)
            || self.tabs.iter().any(|t| {
                t.target.profile == profile
                    && db.is_none_or(|n| t.target.db == n)
                    && t.private_transaction
            })
    }
    fn refresh_targets(
        &mut self,
        source: Node,
        mut targets: Vec<Target>,
        initial_view: (usize, bool),
        cx: &mut Cx,
    ) {
        let Some(t) = targets.pop() else {
            self.toast("Refreshed", cx);
            return;
        };
        self.with_database(
            t.clone(),
            Operation::RefreshSidebar(source.clone()),
            cx,
            |db, cancel| {
                let schema = db.catalog()?;
                ensure!(!cancel.load(Ordering::Relaxed), "Refresh cancelled");
                Ok(schema)
            },
            move |s, result, cx| {
                match result {
                    Ok(schema) => {
                        s.update_catalog(&t, schema);
                        if !targets.is_empty() {
                            s.refresh_targets(source, targets, initial_view, cx);
                            return;
                        }
                        s.toast("Refreshed", cx);
                    }
                    Err(e) => s.toast(e.to_string(), cx),
                }
                // Catalog reads do not invalidate tab contents. Resume only navigation
                // that was waiting for the sidebar to release the connection.
                if (s.tab().id, s.tab().structure) != initial_view {
                    s.load_active(cx);
                }
            },
        );
    }
    pub(super) fn explore(&mut self, cmd: Cmd, w: &mut Window, cx: &mut Cx) -> Result<()> {
        // A schema can be visible before its catalog has ever been loaded.
        if let Cmd::Design(t)
        | Cmd::Members(Some(t), ..)
        | Cmd::Transfer(t, ..)
        | Cmd::Json(t, _)
        | Cmd::Dump(t, ..) = &cmd
            && !self.sessions.contains_key(t)
        {
            self.open_session(t.clone(), Explore(cmd), w, cx);
            return Ok(());
        }
        match cmd {
            Cmd::Clear => {
                self.selection = Selection::default();
                self.selected_node = Node::Root;
            }
            Cmd::Design(t) => {
                self.reveal_tables(&t, cx);
                self.design_in(t, w, cx);
            }
            Cmd::Info(t) => {
                self.panel_action(Info(t.profile), w, cx);
                if let Some(d) = &self.dialog {
                    d.fields[0].1.update(cx, |f, cx| f.set(t.db, cx));
                }
            }
            Cmd::Index(t, name) => {
                ensure!(self.busy.is_none(), "Wait for the query to finish");
                let session = self.sessions.get(&t).context("Connect first")?;
                let sql = match session.db.as_ref().context("Database busy")? {
                    Database::Local(_) => format!(
                        "SELECT name AS column_name, CASE WHEN desc THEN 'DESC' ELSE 'ASC' END AS direction, coll AS collation\nFROM pragma_index_xinfo({}) WHERE key=1 ORDER BY seqno;",
                        literal(&name)
                    ),
                    Database::Remote(server) if server.dialect == server::Dialect::Postgres => {
                        format!(
                            "SELECT pg_get_indexdef(i.indexrelid, k.pos, true) AS column_name,
 CASE WHEN k.pos > i.indnkeyatts THEN 'INCLUDE'
      WHEN pg_index_column_has_property(i.indexrelid, k.pos, 'desc') THEN 'DESC'
      WHEN pg_index_column_has_property(i.indexrelid, k.pos, 'asc') THEN 'ASC' END AS direction,
 am.amname AS method, i.indisunique AS is_unique, tbl.relname AS table_name
FROM pg_catalog.pg_index i
JOIN pg_catalog.pg_class idx ON idx.oid=i.indexrelid
JOIN pg_catalog.pg_class tbl ON tbl.oid=i.indrelid
JOIN pg_catalog.pg_namespace n ON n.oid=idx.relnamespace
JOIN pg_catalog.pg_am am ON am.oid=idx.relam
CROSS JOIN LATERAL generate_series(1,i.indnatts) AS k(pos)
WHERE n.nspname={} AND idx.relname={} ORDER BY k.pos;",
                            literal(t.schema_name(&self.settings.profiles[t.profile])),
                            literal(&name)
                        )
                    }
                    Database::Remote(_) => {
                        let (table, index) = session
                            .schema
                            .mysql_indexes
                            .get(&name)
                            .context("Refresh the index list")?;
                        format!("SELECT column_name, CASE collation WHEN 'D' THEN 'DESC' WHEN 'A' THEN 'ASC' END AS direction,
 index_type AS method, (non_unique=0) AS is_unique, table_name
FROM information_schema.statistics
WHERE table_schema={} AND table_name={} AND index_name={} ORDER BY seq_in_index;",
                            literal(&t.db),literal(table),literal(index))
                    }
                };
                self.query(t, name, sql, cx);
                self.action(RunAll, w, cx);
            }
            Cmd::ConnectIn(g) => {
                let mut d = Dialog::new(Form::Providers, "New Connection", "");
                d.info = g;
                self.show_dialog(d, w, cx);
            }
            Cmd::Refresh(source, mut targets) => {
                ensure!(self.busy.is_none(), "Wait for the query to finish");
                if let Some(i) = targets.iter().position(|t| !self.sessions.contains_key(t)) {
                    let t = targets.remove(i);
                    self.open_session(t, Explore(Cmd::Refresh(source, targets)), w, cx);
                } else {
                    self.refresh_targets(
                        source,
                        targets,
                        (self.tab().id, self.tab().structure),
                        cx,
                    );
                }
            }
            Cmd::CopyDdl(t, name) => {
                self.read_session(
                    t,
                    cx,
                    move |db| {
                        let model = db.model(&name)?;
                        server::preview(&model, &model, false)
                    },
                    |s, result, cx| {
                        match result {
                            Ok(sql) => {
                                cx.write_to_clipboard(ClipboardItem::new_string(sql));
                                s.toast("Copied", cx);
                            }
                            Err(e) => s.toast(e.to_string(), cx),
                        }
                        s.load_active(cx);
                    },
                );
            }
            Cmd::Dump(t, names, mode) => {
                let db = self.sessions[&t].db.as_ref().context("Database busy")?;
                let sql = db.dump(names.as_deref(), mode)?;
                let stem = names
                    .as_ref()
                    .filter(|v| v.len() == 1)
                    .map_or(&t.db, |v| &v[0]);
                self.save_file(&format!("{}.sql", file_stem(stem)), sql.into_bytes(), cx);
            }
            Cmd::SaveSql(name, sql) => {
                self.save_file(&format!("{}.sql", file_stem(&name)), sql.into_bytes(), cx)
            }
            Cmd::Json(t, names) => {
                let s = &self.sessions[&t];
                let db = s.db.as_ref().context("Database busy")?;
                let names = names.as_ref().unwrap_or(&s.schema.tables);
                ensure!(!names.is_empty(), "No tables to export");
                let mut bytes = vec![b'{'];
                for name in names {
                    let out = db.all_rows(name)?;
                    if bytes.len() > 1 {
                        bytes.push(b',');
                    }
                    serde_json::to_writer(&mut bytes, name)?;
                    bytes.push(b':');
                    bytes.extend(out.export(true, &(0..out.cols.len()).collect::<Vec<_>>())?);
                    ensure!(bytes.len() < 64 * 1024 * 1024, "Export exceeds 64 MB");
                }
                bytes.push(b'}');
                self.save_file(&format!("{}.json", file_stem(&t.db)), bytes, cx);
            }
            Cmd::Transfer(t, name, importing) => {
                let db = self.sessions[&t].db.as_ref().context("Database busy")?;
                let mut d = self.transfer_dialog(importing, cx);
                d.fields[1].1.update(cx, |f, cx| f.set("CSV".into(), cx));
                let transfer = d.transfer.as_mut().unwrap();
                if let Some(n) = &name {
                    d.fields[0].1.update(cx, |f, cx| f.set(n.clone(), cx));
                    if importing {
                        d.title = "Import Data".into();
                        d.button = "Append Rows".into();
                        transfer.columns = db.columns(n)?;
                    } else {
                        transfer.source = db.all_rows(n)?;
                    }
                }
                transfer.scope = Some(t);
                transfer.table = name;
                self.show_dialog(d, w, cx);
            }
            Cmd::Open(scope, names, query) => {
                if let Some(t) = scope {
                    for name in names {
                        if query {
                            self.query(t.clone(), String::new(), select(&name), cx);
                        } else {
                            self.action(Table(t.clone(), name, false), w, cx);
                        }
                    }
                } else {
                    for (i, name) in self
                        .settings
                        .profiles
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| names.contains(&p.name))
                        .map(|(i, p)| (i, p.databases[0].clone()))
                        .collect::<Vec<_>>()
                    {
                        if !self.settings.profiles[i].online {
                            self.action(Connect(i), w, cx);
                        }
                        self.query(
                            self.settings.profiles[i].target(i, &name),
                            String::new(),
                            String::new(),
                            cx,
                        );
                    }
                }
            }
            Cmd::Members(scope, original, mut selected, select_only) => {
                let names = self.member_names(scope.as_ref());
                if select_only && self.selection.scope == scope {
                    selected = self.selection.names.clone();
                }
                selected.retain(|n| names.contains(n));
                let (title, button) = if select_only {
                    ("Select Tables", "Select")
                } else if original.is_some() {
                    ("Manage Group", "Save Changes")
                } else if scope.is_some() {
                    ("New Table Group", "Create Group")
                } else {
                    ("New Connection Group", "Create Group")
                };
                let form = Members {
                    scope,
                    original: original.clone(),
                    names,
                    selected,
                    select_only,
                };
                let mut d = Dialog::new(Form::Members(form), title, button);
                if !select_only {
                    d.field("Group name", original.as_deref().unwrap_or(""), cx);
                }
                self.show_dialog(d, w, cx);
            }
            Cmd::Check(n) => {
                if let Some(Dialog {
                    kind: Form::Members(m),
                    ..
                }) = &mut self.dialog
                {
                    if let Some(n) = n {
                        if let Some(i) = m.selected.iter().position(|s| s == &n) {
                            m.selected.remove(i);
                        } else {
                            m.selected.push(n);
                        }
                    } else if m.selected.len() == m.names.len() {
                        m.selected.clear();
                    } else {
                        m.selected = m.names.clone();
                    }
                }
            }
            Cmd::Move(scope, names, g) => {
                self.assign_members(scope.as_ref(), None, &names, &g);
                self.selection = Selection::default();
                self.persist(cx);
            }
        }
        Ok(())
    }
    fn assign_members(
        &mut self,
        scope: Option<&Target>,
        original: Option<&str>,
        names: &[String],
        name: &str,
    ) {
        let collapsed = original.is_some_and(|old| {
            self.settings
                .collapsed_groups
                .remove(&group_key(scope, old))
        });
        if !name.is_empty() {
            let key = group_key(scope, name);
            if collapsed {
                self.settings.collapsed_groups.insert(key);
            } else {
                self.settings.collapsed_groups.remove(&key);
            }
        }
        if let Some(t) = scope {
            self.expand_connection_group(t.profile);
            self.expand_table_path(t);
            let key = t.key();
            if let Some(order) = self.settings.table_order.get_mut(&key) {
                if let Some(old) = original
                    && let Some(slot) = order.groups.iter_mut().find(|g| *g == old)
                {
                    *slot = name.into();
                }
                if !name.is_empty() {
                    order.ungrouped.retain(|n| !names.contains(n));
                }
            }
            let groups = self.settings.table_groups.entry(key).or_default();
            if let Some(old) = original {
                groups.remove(old);
            }
            for ns in groups.values_mut() {
                ns.retain(|n| !names.contains(n));
            }
            if !name.is_empty() {
                groups
                    .entry(name.into())
                    .or_default()
                    .extend_from_slice(names);
            }
        } else {
            if let Some(old) = original
                && let Some(group) = self.settings.groups.iter_mut().find(|g| g.as_str() == old)
            {
                *group = name.into();
            }
            if !name.is_empty() && !self.settings.groups.iter().any(|g| g == name) {
                self.settings.groups.push(name.into());
            }
            for p in &mut self.settings.profiles {
                if names.contains(&p.name) {
                    p.group = name.into();
                } else if original == Some(&p.group) {
                    p.group.clear();
                }
            }
        }
    }
    pub(super) fn save_members(&mut self, m: &Members, name: &str, cx: &mut Cx) -> Result<()> {
        if m.select_only {
            ensure!(!m.selected.is_empty(), "Select at least one table");
            if let Some(t) = &m.scope {
                let before = self.settings.collapsed_groups.len();
                self.expand_connection_group(t.profile);
                self.expand_table_path(t);
                if let Some(groups) = self.settings.table_groups.get(&t.key()) {
                    for (g, ns) in groups {
                        if ns.iter().any(|n| m.selected.contains(n)) {
                            self.settings
                                .collapsed_groups
                                .remove(&group_key(Some(t), g));
                        }
                    }
                }
                if self.settings.collapsed_groups.len() != before {
                    self.persist_group_state(cx);
                }
            }
            self.selection = Selection {
                scope: m.scope.clone(),
                names: m.selected.clone(),
                multi: true,
            };
        } else {
            ensure!(!name.is_empty(), "Enter a group name");
            let conflict =
                |n: &String| Some(n) != m.original.as_ref() && n.eq_ignore_ascii_case(name);
            let exists = if let Some(t) = &m.scope {
                self.settings
                    .table_groups
                    .get(&t.key())
                    .is_some_and(|g| g.keys().any(conflict))
            } else {
                self.settings.groups.iter().any(conflict)
            };
            ensure!(!exists, "Group already exists");
            self.assign_members(m.scope.as_ref(), m.original.as_deref(), &m.selected, name);
            self.selection = Selection::default();
            self.persist(cx);
        }
        Ok(())
    }
    pub(super) fn rename_member(&mut self, t: &Target, old: &str, name: &str, cx: &mut Cx) {
        if old == name {
            return;
        }
        if self.selection.scope.as_ref() == Some(t) {
            self.selection = Selection::default();
        }
        let key = t.key();
        let grouped = self
            .settings
            .table_groups
            .get_mut(&key)
            .into_iter()
            .flat_map(|groups| groups.values_mut().flatten());
        let ungrouped = self
            .settings
            .table_order
            .get_mut(&key)
            .into_iter()
            .flat_map(|order| &mut order.ungrouped);
        if let Some(n) = grouped.chain(ungrouped).find(|n| *n == old) {
            *n = name.into();
            self.persist(cx);
        }
    }
}
