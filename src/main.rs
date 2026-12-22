mod db;
mod grid;
mod input;
mod panels;
#[cfg(test)]
mod tests;
mod ui;
mod workspace;
use db::{Output, Page, Schema, ident, literal, select};
use gpui::prelude::*;
use gpui::*;
use input::Field;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use ui::{Theme, btn, col, context, dot, field_box, gap, hit, icon, primary, row, vline};

type Cx<'a> = Context<'a, Workspace>;
type Input = Entity<Field>;

#[derive(Clone, Debug, Default, Hash, PartialEq, Eq, Serialize, Deserialize)]
struct Target {
    profile: usize,
    db: String,
    analytics: bool,
}
impl Target {
    fn new(profile: usize, db: &str) -> Self {
        Self {
            profile,
            db: db.into(),
            analytics: false,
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
    #[serde(skip)]
    online: bool,
}
const PROVIDERS: [(&str, &str, &str); 6] = [
    ("MySQL", "3306", "root"),
    ("PostgreSQL", "5432", "postgres"),
    ("MariaDB", "3306", "root"),
    ("SQLite", "", ""),
    ("MongoDB", "27017", ""),
    ("Redis", "6379", "default"),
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
            databases: dbs.iter().map(|s| s.to_string()).collect(),
            online: false,
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    profiles: Vec<Profile>,
    groups: Vec<String>,
    empty: HashSet<String>,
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
            profiles: vec![
                Profile::new(0, "Local MySQL", &["shop_db", "analytics", "staging"]),
                Profile::new(1, "Production", &["commerce", "reporting"]),
                Profile::new(3, "Local SQLite", &["demo"]),
            ],
            groups: vec![],
            empty: HashSet::new(),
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
            .join("workspace.json"),
        )
    }
    fn load() -> Self {
        let mut settings: Self = Self::path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if settings.profiles.is_empty() || settings.profiles.iter().any(|p| p.databases.is_empty())
        {
            settings = Self::default()
        }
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
    db: Option<rusqlite::Connection>,
    schema: Schema,
    transaction: bool,
    history: Vec<Log>,
}
struct Log {
    sql: String,
    info: String,
    error: bool,
}
struct Tab {
    id: usize,
    target: Target,
    title: String,
    table: Option<String>,
    editor: Input,
    history: bool,
    structure: bool,
    data: Output,
    error: String,
    messages: bool,
    selected: Option<(usize, usize)>,
    hidden: HashSet<usize>,
    scroll: UniformListScrollHandle,
    log: bool,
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
            table,
            editor: Field::new(cx, sql, "Enter SQL and press ⌘ Enter to run", true),
            history: false,
            structure: false,
            data: Output::default(),
            error: String::new(),
            messages: false,
            selected: None,
            hidden: HashSet::new(),
            scroll: Default::default(),
            log: false,
            expanded: false,
        }
    }
}
struct Workspace {
    logos: ui::ProviderLogos,
    settings: Settings,
    focus: FocusHandle,
    search: Input,
    history_search: Input,
    sessions: HashMap<Target, Session>,
    tabs: Vec<Tab>,
    active: usize,
    serial: usize,
    query_number: usize,
    sidebar: bool,
    opened: HashSet<String>,
    selected_node: String,
    editor_height: Option<f32>,
    drag: Option<Drag>,
    menu: Option<Menu>,
    dialog: Option<Dialog>,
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
    Column(String, f32, f32),
}
#[derive(Clone)]
enum Change {
    Add,
    Rename(String),
    Index,
}
#[derive(Clone)]
enum Action {
    Alter(Change),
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
    Confirm(String, String),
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
    Delete(usize),
    Refresh,
    Design(bool),
    Log,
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
    ViewSql,
    Dump(Target, Option<String>),
    ExportAs(bool, bool),
    Provider(usize),
    Submit,
    Cancel,
    Check,
    FontSize(i32),
    Dense,
    OptionToggle,
    AddColumn,
    DropColumn(usize),
    Preview,
    Noop,
}
use crate::Action::*;
struct Menu {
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
}
#[derive(Clone)]
enum Form {
    Alter(String, Change),
    Providers,
    Profile(Option<usize>, String),
    Database(usize),
    Group,
    Prefs,
    Save,
    Filter(Option<usize>),
    PageSize,
    Confirm(String),
    Rename(Target, String),
    Row(Option<usize>),
    NewTable,
    Info,
    Export,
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
