#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod ai;
mod assist;
mod batch;
mod db;
mod driver;
#[cfg(test)]
mod driver_integration;
#[cfg(test)]
#[path = "../tests/fixtures/mod.rs"]
mod fixtures;
mod server;
mod sql;
mod storage;
mod tunnel;
use driver::Database;
mod design;
mod dialogs;
mod editor;
mod explorer;
mod filters;
mod finder;
mod grid;
use filters::{FilterJoin, Op, Predicate};
mod history;
use history::Entry;
mod input;
mod menu;
mod panels;
mod reconnect;
mod recovery;
mod removal;
mod results;
mod row_edit;
use removal::Removal;
mod schema;
mod temporal;
#[cfg(test)]
mod tests;
mod transfer;
mod ui;
mod updates;
mod workspace;
use db::{Output, Page, Schema, ident, literal, select};
use gpui::prelude::*;
use gpui::*;
use input::Field;
use serde::{Deserialize, Serialize};
use std::time::Instant;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use ui::{Theme, btn, col, dot, field_box, gap, hit, icon, primary, row, vline};

type Cx<'a> = Context<'a, Workspace>;
type Input = Entity<Field>;

static IO: std::sync::LazyLock<tokio::runtime::Runtime> = std::sync::LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
});

#[derive(Clone, Debug, Default, Hash, PartialEq, Eq, Serialize, Deserialize)]
struct Target {
    profile: usize,
    db: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    schema: String,
}
impl Target {
    fn new(profile: usize, db: &str) -> Self {
        Self {
            profile,
            db: db.into(),
            schema: String::new(),
        }
    }
    fn schema_name<'a>(&'a self, p: &'a Profile) -> &'a str {
        if self.schema.is_empty() {
            p.opt("Schema", "public")
        } else {
            &self.schema
        }
    }
    fn same_database(&self, other: &Self) -> bool {
        self.profile == other.profile && self.db == other.db
    }
    fn database_key(&self) -> String {
        Self::new(self.profile, &self.db).key()
    }
    fn key(&self) -> String {
        serde_json::to_string(self).unwrap()
    }
}
#[derive(Serialize, Deserialize, Clone)]
struct Profile {
    name: String,
    kind: String,
    host: String,
    port: String,
    user: String,
    databases: Vec<String>,
    group: String,
    #[serde(default)]
    sidebar_position: Option<usize>,
    #[serde(default)]
    options: HashMap<String, String>,
    #[serde(skip)]
    online: bool,
    #[serde(skip)]
    password: String,
    #[serde(skip)]
    ssh: tunnel::Ssh,
    #[cfg(test)]
    #[serde(skip)]
    fixture: bool,
}
const PROVIDERS: [(&str, &str, &str); 3] = [
    ("MySQL", "3306", "root"),
    ("PostgreSQL", "5432", "postgres"),
    ("SQLite", "", ""),
];
impl Profile {
    fn new(idx: usize, name: &str, dbs: &[&str]) -> Self {
        let (kind, port, user) = PROVIDERS[idx];
        Self {
            name: name.into(),
            kind: kind.into(),
            host: "localhost".into(),
            port: port.into(),
            user: user.into(),
            group: String::new(),
            sidebar_position: None,
            options: Default::default(),
            databases: dbs.iter().map(|s| s.to_string()).collect(),
            online: false,
            password: String::new(),
            ssh: Default::default(),
            #[cfg(test)]
            fixture: false,
        }
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
struct TableOrder {
    groups: Vec<String>,
    ungrouped: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    #[serde(skip)]
    ai: ai::Config,
    updates: updates::Options,
    snippets: std::collections::BTreeMap<String, String>,
    profiles: Vec<Profile>,
    groups: Vec<String>,
    collapsed_groups: std::collections::BTreeSet<String>,
    table_order: HashMap<String, TableOrder>,
    table_groups: HashMap<String, std::collections::BTreeMap<String, Vec<String>>>,
    saved: HashMap<String, std::collections::BTreeMap<String, String>>,
    dark: Option<bool>,
    dense: bool,
    font: f32,
    sidebar: f32,
    limit: usize,
    widths: HashMap<String, f32>,
}
impl Settings {
    const DEFAULT_FONT: f32 = 13.;
    const DEFAULT_SIDEBAR: f32 = 236.;

    fn row_height(&self) -> f32 {
        if self.dense { 24. } else { 28. }
    }

    fn design_row_height(&self) -> f32 {
        self.row_height() + 2.
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ai: Default::default(),
            updates: Default::default(),
            snippets: Default::default(),
            profiles: vec![],
            groups: vec![],
            collapsed_groups: Default::default(),
            table_order: Default::default(),
            table_groups: Default::default(),
            saved: HashMap::new(),
            dark: None,
            dense: false,
            font: Self::DEFAULT_FONT,
            sidebar: Self::DEFAULT_SIDEBAR,
            limit: 1000,
            widths: HashMap::new(),
        }
    }
}
#[derive(Default)]
struct Session {
    transaction_owner: Option<usize>,
    db: Option<Database>,
    version: String,
    details: Vec<(&'static str, String)>,
    schemas: Vec<String>,
    databases: Vec<String>,
    schema: Arc<Schema>,
    transaction: bool,
    history: Vec<Entry>,
    history_revision: Option<i64>,
}
struct Tab {
    private_db: Option<Database>,
    private_transaction: bool,
    seek_column: Option<String>,
    resume_grid: Option<recovery::Grid>,
    resume_connection: bool,
    id: usize,
    target: Target,
    title: String,
    saved_name: Option<String>,
    table: Option<String>,
    editor: Input,
    assistant: Option<ai::query::Assistant>,
    find: Option<editor::FindBar>,
    history: bool,
    history_status: Option<bool>,
    history_selection: Option<usize>,
    preview_executed: bool,
    stale: bool,
    structure: bool,
    designer: Option<design::Designer>,
    structure_error: String,
    data: Arc<Output>,
    row_draft: Option<row_edit::Draft>,
    batch: Option<batch::Draft>,
    results: Vec<results::ResultView>,
    result_index: usize,
    error: String,
    error_sql: String,
    messages: bool,
    selected: Option<(usize, usize)>,
    inspect: bool,
    hidden: HashSet<usize>,
    scroll: UniformListScrollHandle,
    horizontal: ScrollHandle,
    filter: Option<grid::GridFilter>,
    log: bool,
    log_expanded: bool,
    expanded: bool,
}
impl Tab {
    fn new(
        id: usize,
        target: Target,
        title: &str,
        sql: &str,
        table: Option<String>,
        cx: &mut Cx,
    ) -> Self {
        let editor = Field::new(cx, sql, "Enter SQL and press ⌘ Enter to run", true);
        if table.is_none() {
            cx.subscribe(&editor, |s, editor, _: &input::ValueChanged, cx| {
                if let Some(tab) = s.tabs.iter_mut().find(|t| t.editor == editor) {
                    if tab
                        .assistant
                        .as_ref()
                        .is_some_and(|a| a.stale_summary(editor.read(cx).revision))
                    {
                        tab.assistant = None;
                    }
                    tab.rescan(false, cx)
                }
            })
            .detach();
            cx.observe(&editor, move |s, editor, cx| {
                if s.tab().editor == editor && !s.tab().history {
                    s.update_completion(false, cx);
                }
            })
            .detach();
        }
        Self {
            id,
            target,
            title: title.into(),
            saved_name: None,
            table,
            editor,
            resume_grid: None,
            private_db: None,
            private_transaction: false,
            seek_column: None,
            resume_connection: false,
            assistant: None,
            find: None,
            history: false,
            history_status: None,
            history_selection: None,
            preview_executed: false,
            stale: false,
            structure: false,
            designer: None,
            structure_error: String::new(),
            data: Default::default(),
            row_draft: None,
            batch: None,
            results: vec![],
            result_index: 0,
            error: String::new(),
            error_sql: String::new(),
            messages: false,
            selected: None,
            inspect: false,
            hidden: HashSet::new(),
            scroll: Default::default(),
            horizontal: Default::default(),
            filter: None,
            log: false,
            log_expanded: false,
            expanded: false,
        }
    }
}
enum Operation {
    Restore(Target),
    Connect {
        target: Target,
        tab_id: usize,
    },
    Query(usize),
    Refresh {
        tab_id: usize,
        label: &'static str,
        show_overlay: bool,
    },
    Write {
        tab_id: usize,
        label: &'static str,
    },
    CreateSchema,
    RefreshSidebar(explorer::Node),
    Metadata,
}

struct Busy {
    operation: Operation,
    cancel: Arc<AtomicBool>,
}

struct Workspace {
    updates: updates::Manager,
    recovery: recovery::Autosave,
    logos: ui::ProviderLogos,
    settings: Settings,
    store: storage::Store,
    idle: Tab,
    focus: FocusHandle,
    tree_focus: FocusHandle,
    focused_node: explorer::Node,
    search: Input,
    sessions: HashMap<Target, Session>,
    tabs: Vec<Tab>,
    active: usize,
    serial: usize,
    query_number: usize,
    sidebar: bool,
    opened: HashSet<String>,
    selection: explorer::Selection,
    selected_node: explorer::Node,
    editor_height: Option<f32>,
    limit_input: Option<(Input, grid::NumberKind)>,
    drag: Option<Drag>,
    resize_column: Option<usize>,
    menu: Option<Menu>,
    completion: Option<sql::Completion>,
    completion_task: Option<Task<()>>,
    dialog: Option<Dialog>,
    closing_dialog: Option<dialogs::ClosingDialog>,
    edit: Option<row_edit::Draft>,
    busy: Option<Busy>,
    queries: HashMap<usize, Busy>,
    notice: String,
    notice_id: usize,
    theme: Theme,
    tab_scroll: ScrollHandle,
    sidebar_scroll: ScrollHandle,
}
#[derive(Clone)]
enum Drag {
    Sidebar,
    Split,
    Rows(f32),
    Horizontal(ScrollHandle, Pixels),
    DesignerWidth(usize, f32, f32),
    DesignerRow(usize, f32),
    Dialog(Point<Pixels>),
    Column(String, f32, f32),
}
#[derive(Clone)]
enum Action {
    SqlEdit(editor::Cmd),
    Software(updates::Cmd),
    Batch(batch::Cmd),
    QuickOpen,
    PickObject(usize),
    AskAi(ai::query::Cmd),
    SchemaEdit(design::Cmd),
    Panel(dialogs::Cmd),
    TargetQuery(Target, String, String),
    ClearSearch,
    NewQuery,
    NewConnection,
    Preferences,
    ToggleTheme,
    History,
    NewTable,
    Import,
    Export,
    Save,
    Format,
    Explain,
    Run,
    RunCurrent,
    CompleteSql,
    RunSelection,
    SelectSql,
    RefreshTab(usize),
    CloseOthers(usize),
    RunAll,
    HistoryStatusMenu,
    HistoryFilter(Option<bool>),
    HistorySelect(usize),
    HistoryKeep,
    HistoryClearMenu,
    HistoryRemove(Option<usize>),
    HistoryPreview,
    Stop,
    Transaction,
    Sql(String),
    Open(String, String),
    Toggle(String),
    ToggleGroup(String),
    Switch(usize),
    Close(usize),
    Table(Target, String, bool),
    Use(Target),
    Connect(usize),
    Profile(usize),
    Duplicate(usize),
    Database(usize),
    NewSchema(Target),
    Group,
    Info(usize),
    Rename(Target, String),
    Remove(Removal),
    Copy(String),
    Filter(Option<usize>),
    ClearFilter,
    SortMenu,
    Sort(usize),
    ExtendSort(usize),
    Page(usize),
    GoToRow,
    JumpRow(usize),
    InspectRow,
    CopyInspected(usize, usize),
    Related(String, String),
    Limit(usize),
    Hide(usize),
    ResetColumns,
    Edit(Option<usize>, usize),
    Inline(usize, usize),
    PickCell(usize, usize),
    CellChoices,
    CellValue(Option<String>),
    ToggleSearch,
    ToggleFilter,
    FilterMenu,
    OperatorMenu,
    SetOperator(Op),
    PinFilter(FilterJoin),
    ToggleFilterJoin(usize),
    UnpinFilter(usize),
    FilterNull(usize),
    FilterField(Option<usize>),
    FilterValue(usize, String),
    ApplyFilter,
    SortBy(Option<(usize, bool)>),
    ResetWidths,
    Delete(usize),
    Refresh,
    Design(bool),
    Log,
    ExpandLog,
    Full,
    Messages(bool),
    SelectResult(usize),
    Sidebar,
    Collapse,
    RunMenu,
    PickProfile,
    PickDb,
    PickSchema,
    Columns,
    PageMenu,
    ApplyLimit,
    CancelLimit,
    ViewSql,
    Explore(explorer::Cmd),
    Submenu(Vec<menu::Entries>),
    DuplicateTable(Target, String),
    Provider(usize),
    Submit,
    Cancel,
    Check,
    FontSize(i32),
    Dense,
    OptionToggle,
    Noop,
}
use crate::Action::*;
#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuKind {
    Plain,
    Models,
    Sort,
    Columns,
}
struct Menu {
    highlighted: bool,
    target: Option<menu::TargetMenu>,
    scroll: ScrollHandle,
    breaks: Vec<usize>,
    child: Option<Box<Menu>>,
    title: Option<String>,
    kind: MenuKind,
    anchor: menu::MenuAnchor,
    entries: Vec<(String, Action)>,
    index: usize,
}
struct Dialog {
    opacity: std::rc::Rc<std::cell::Cell<f32>>,
    kind: Form,
    title: String,
    button: String,
    fields: Vec<(String, Input)>,
    info: String,
    error: String,
    option: bool,
    page: usize,
    advanced: bool,
    offset: Point<Pixels>,
    focused: Option<usize>,
    transfer: Option<transfer::Transfer>,
}
#[derive(Clone)]
enum Form {
    Snippets,
    Snippet(Option<String>),
    DeleteSnippet(String),
    SoftwareUpdate,
    RestoreWorkspace { tabs: usize, targets: Vec<Target> },
    BatchValue(Vec<String>),
    BatchDelete,
    Finder(finder::Finder),
    Members(explorer::Members),
    CloseDraft(usize),
    CloseTabs(Vec<usize>),
    Providers,
    Profile(Option<usize>, String),
    Database(usize),
    Schema(Target),
    Prefs(ai::Models),
    Save,
    Confirm(usize, String),
    Remove { object: Removal, context: String },
    Rename(Target, String),

    Info(usize),
    Export,
    Import,
    DuplicateTable(Target, String, Option<dialogs::DuplicateSource>),
}
fn main() {
    let handoff = updates::Handoff::take();
    gpui_platform::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| {
            let bounds = Bounds::centered(None, size(px(1326.), px(802.)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(800.), px(510.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("LumaDB".into()),
                        appears_transparent: cfg!(target_os = "macos"),
                        traffic_light_position: Some(point(px(16.), px(14.))),
                    }),
                    ..Default::default()
                },
                move |w, cx| {
                    cx.new(|cx| {
                        let mut app = Workspace::new(w, cx);
                        app.start_updates(handoff, w, cx);
                        app
                    })
                },
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        })
}
