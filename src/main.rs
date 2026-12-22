mod db;
mod driver;
#[cfg(test)]
mod driver_integration;
#[cfg(test)]
#[path = "../tests/fixtures/mod.rs"]
mod fixtures;
mod server;
use driver::Database;
mod design;
mod dialogs;
mod explorer;
mod grid;
mod history;
use history::Entry;
mod input;
mod menu;
mod panels;
mod removal;
mod row_edit;
use removal::Removal;
mod schema;
#[cfg(test)]
mod tests;
mod transfer;
mod ui;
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
    options: HashMap<String, String>,
    #[serde(skip)]
    online: bool,
    #[serde(skip)]
    password: String,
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
            options: Default::default(),
            databases: dbs.iter().map(|s| s.to_string()).collect(),
            online: false,
            password: String::new(),
            #[cfg(test)]
            fixture: false,
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    profiles: Vec<Profile>,
    groups: Vec<String>,
    table_groups: HashMap<String, std::collections::BTreeMap<String, Vec<String>>>,
    saved: HashMap<String, std::collections::BTreeMap<String, String>>,
    dark: Option<bool>,
    dense: bool,
    font: f32,
    sidebar: f32,
    limit: usize,
    widths: HashMap<String, f32>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            profiles: vec![],
            groups: vec![],
            table_groups: Default::default(),
            saved: HashMap::new(),
            dark: None,
            dense: false,
            font: 14.,
            sidebar: 266.,
            limit: 1000,
            widths: HashMap::new(),
        }
    }
}
impl Settings {
    fn path() -> Option<PathBuf> {
        let home =
            PathBuf::from(std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?);
        Some(
            home.join(if cfg!(target_os = "macos") {
                "Library/Application Support/LumaDB"
            } else {
                ".config/lumadb"
            })
            .join("connections.json"),
        )
    }
    #[cfg(not(test))]
    fn load() -> Self {
        let Some(path) = Self::path() else {
            return Self::default();
        };
        let read = |p: PathBuf| {
            std::fs::read(p)
                .ok()
                .and_then(|b| serde_json::from_slice::<Self>(&b).ok())
        };
        let mut settings = read(path.clone()).unwrap_or_else(|| {
            // Keep the old workspace intact. Only import appearance and page settings.
            let old = read(path.with_file_name("workspace.json")).unwrap_or_default();
            Self {
                font: old.font,
                dark: old.dark,
                dense: old.dense,
                sidebar: old.sidebar,
                limit: old.limit,
                ..Default::default()
            }
        });
        settings.profiles.retain(|p| {
            !p.databases.is_empty() && PROVIDERS.iter().any(|(name, _, _)| *name == p.kind)
        });
        settings.limit = settings.limit.clamp(1, 10000);
        settings
    }
    fn save(&self) -> anyhow::Result<()> {
        if cfg!(test) {
            return Ok(());
        }
        let path = Self::path().ok_or_else(|| anyhow::anyhow!("Home directory unavailable"))?;
        std::fs::create_dir_all(path.parent().unwrap())?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }
}
#[derive(Default)]
struct Session {
    db: Option<Database>,
    version: String,
    details: Vec<(&'static str, String)>,
    schemas: Vec<String>,
    databases: Vec<String>,
    schema: Schema,
    transaction: bool,
    history: Vec<Entry>,
}
struct Tab {
    id: usize,
    target: Target,
    title: String,
    saved_name: Option<String>,
    table: Option<String>,
    editor: Input,
    history: bool,
    history_status: Option<bool>,
    history_selection: Option<usize>,
    stale: bool,
    structure: bool,
    designer: Option<design::Designer>,
    data: Output,
    error: String,
    error_sql: String,
    messages: bool,
    selected: Option<(usize, usize)>,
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
        cx: &mut App,
    ) -> Self {
        Self {
            id,
            target,
            title: title.into(),
            saved_name: None,
            table,
            editor: Field::new(cx, sql, "Enter SQL and press ⌘ Enter to run", true),
            history: false,
            history_status: None,
            history_selection: None,
            stale: false,
            structure: false,
            designer: None,
            data: Output::default(),
            error: String::new(),
            error_sql: String::new(),
            messages: false,
            selected: None,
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
struct Workspace {
    logos: ui::ProviderLogos,
    settings: Settings,
    focus: FocusHandle,
    search: Input,
    sessions: HashMap<Target, Session>,
    tabs: Vec<Tab>,
    active: usize,
    serial: usize,
    query_number: usize,
    sidebar: bool,
    opened: HashSet<String>,
    selection: explorer::Selection,
    selected_node: String,
    viewport_height: f32,
    editor_height: Option<f32>,
    limit_input: Option<Input>,
    drag: Option<Drag>,
    resize_column: Option<usize>,
    menu: Option<Menu>,
    grid_menu_anchors: std::rc::Rc<std::cell::Cell<[Point<Pixels>; 2]>>,
    dialog: Option<Dialog>,
    edit: Option<row_edit::Draft>,
    busy: Option<Arc<AtomicBool>>,
    notice: String,
    notice_id: usize,
    theme: Theme,
    tab_scroll: ScrollHandle,
}
#[derive(Clone)]
enum Drag {
    Sidebar,
    Split,
    Rows,
    DesignerWidth(usize, f32, f32),
    DesignerRow(usize, f32),
    Dialog(Point<Pixels>),
    Column(String, f32, f32),
}
#[derive(Clone)]
enum Action {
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
    RunSelection,
    SelectSql,
    RefreshTab(usize),
    CloseOthers(usize),
    RunAll,
    HistoryStatusMenu,
    HistoryFilter(Option<bool>),
    HistorySelect(usize),
    Stop,
    Transaction,
    Sql(String),
    Open(String, String),
    Toggle(String),
    Switch(usize),
    Close(usize),
    Table(Target, String, bool),
    Use(Target),
    Connect(usize),
    Profile(usize),
    Duplicate(usize),
    Database(usize),
    Group,
    Info(usize),
    Rename(Target, String),
    Remove(Removal),
    Copy(String),
    Filter(Option<usize>),
    ClearFilter,
    SortMenu,
    Sort(usize),
    Page(usize),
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
    pos: Point<Pixels>,
    entries: Vec<(String, Action)>,
    index: usize,
}
struct Dialog {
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
    Members(explorer::Members),
    CloseDraft(usize),
    CloseTabs(Vec<usize>),
    Providers,
    Profile(Option<usize>, String),
    Database(usize),
    Prefs,
    Save,
    Confirm(usize, String),
    Remove(Removal),
    Rename(Target, String),

    Info(usize),
    Export,
    Import,
    DuplicateTable(Target, String),
}
fn main() {
    gpui_platform::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx| {
            let bounds = Bounds::centered(None, size(px(1326.), px(802.)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(800.), px(510.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("LumaDB".into()),
                        appears_transparent: cfg!(target_os = "macos"),
                        traffic_light_position: Some(point(px(20.), px(20.))),
                    }),
                    ..Default::default()
                },
                |w, cx| cx.new(|cx| Workspace::new(w, cx)),
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        })
}
