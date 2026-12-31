use super::*;
use anyhow::{Context as _, Result, ensure};
use std::time::Duration;

const DIALOG_FADE: Duration = Duration::from_millis(130);

pub(super) struct ClosingDialog {
    pub dialog: Dialog,
    _cleanup: Task<()>,
}

#[derive(Clone)]
pub(super) enum DuplicateSource {
    Local(Arc<[String]>),
    Remote(Arc<schema::Model>),
}

#[derive(Clone)]
pub enum Cmd {
    Category(usize),
    ToggleAi,
    AiModels(bool),
    Appearance(Option<bool>),
    FontMenu,
    Density,
    Advanced,
    Password(usize),
    GroupInput,
    Options(usize, Vec<String>),
    Set(usize, String),
    ChooseFile,
    ChooseDatabaseFile,
    ChooseIdentity,
    Include(Option<usize>),
}
use Cmd::*;
fn collations(charset: &str) -> &'static [&'static str] {
    match charset {
        "utf8" => &["utf8_general_ci", "utf8_unicode_ci", "utf8_bin"],
        "latin1" => &["latin1_swedish_ci", "latin1_bin"],
        "ascii" => &["ascii_general_ci", "ascii_bin"],
        "binary" => &["binary"],
        _ => &["utf8mb4_unicode_ci", "utf8mb4_general_ci", "utf8mb4_bin"],
    }
}
pub fn database_options(p: &Profile) -> Vec<(&'static str, &str)> {
    match p.kind.as_str() {
        "PostgreSQL" => vec![
            ("Owner", &p.user),
            ("Collation Order", ""),
            ("Character Classification", ""),
            ("Template", "template1"),
            ("Tablespace", ""),
            ("Encoding", ""),
            ("Connection Limit", "-1"),
        ],
        "MySQL" => {
            let charset = p
                .options
                .get("Character Set")
                .map_or("utf8mb4", String::as_str);
            vec![
                ("Character Set", charset),
                ("Collation", collations(charset)[0]),
            ]
        }
        _ => vec![],
    }
}
#[track_caller]
pub fn secondary(p: Theme, label: &str, a: Action, cx: &Cx) -> Stateful<Div> {
    btn(p, "", label, a, cx)
        .justify_center()
        .min_w(px(66.))
        .px(px(14.))
        .border_1()
        .border_color(p.line)
        .bg(p.input)
        .h(px(27.))
        .font_weight(FontWeight::MEDIUM)
}
pub fn muted(p: Theme, s: impl Into<String>) -> Div {
    div()
        .text_size(px(12.))
        .text_color(p.dim)
        .whitespace_normal()
        .child(s.into())
}
pub fn box_view(p: Theme) -> Div {
    col()
        .bg(p.alt)
        .border_1()
        .border_color(p.line)
        .rounded(px(9.))
        .overflow_hidden()
}
fn drag(d: Div, cx: &Cx) -> Div {
    d.on_mouse_down(
        MouseButton::Left,
        cx.listener(|s, e: &MouseDownEvent, _, _| {
            if let Some(d) = &s.dialog {
                s.drag = Some(Drag::Dialog(e.position - d.offset));
            }
        }),
    )
}
#[track_caller]
fn control(p: Theme, label: &str, a: Action, cx: &Cx) -> Stateful<Div> {
    let id = match &a {
        Panel(Options(index, _)) => ElementId::from(("option", *index)),
        _ => std::panic::Location::caller().into(),
    };
    hit(
        row()
            .id(id)
            .hover(move |s| s.border_color(p.blue))
            .h(px(26.))
            .min_w(px(92.))
            .gap(px(6.))
            .px(px(10.))
            .bg(p.input)
            .border_1()
            .border_color(p.line)
            .rounded(px(6.))
            .child(div().truncate().child(label.to_string()))
            .child(gap())
            .child(icon("chevron-down", 14., p.dim)),
        a,
        cx,
    )
}
pub fn steps(p: Theme, names: &[&str], current: usize, wide: bool) -> Div {
    let mut r = row()
        .gap(px(8.))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM);
    for (i, name) in names.iter().enumerate() {
        let c = if current == i { p.blue } else { p.dim };
        if i > 0 {
            r = r.child(if wide {
                div().mx(px(5.)).w(px(30.)).h(px(1.)).bg(p.line)
            } else {
                div().mx(px(4.)).child(icon("chevron-right", 12., p.dim))
            });
        }
        r = r
            .child(
                row()
                    .justify_center()
                    .rounded_full()
                    .size(px(21.))
                    .bg(if current == i { rgb(0x127bf4) } else { p.strip })
                    .text_size(px(11.))
                    .text_color(if current == i { rgb(0xffffff) } else { p.dim })
                    .when_else(
                        i < current,
                        |r| r.child(icon("check", 12., p.blue)),
                        |r| r.child((i + 1).to_string()),
                    ),
            )
            .child(div().text_color(c).child(name.to_string()));
    }
    r
}
impl Dialog {
    pub fn tab_order(&self) -> Vec<usize> {
        match &self.kind {
            Form::BatchValue(_) if self.option => vec![],
            Form::BatchValue(_) => vec![1],
            Form::Profile(_, kind) => {
                let mut order = vec![0];
                if self.fields[2].0 == "New group name" {
                    order.push(2);
                }
                if kind == "SQLite" {
                    order.extend([3, 1]);
                    if self.advanced {
                        order.push(5);
                    }
                    return order;
                }
                if self.page == 1 {
                    return vec![11, 12, 13, 14, 15];
                }
                order.extend([3, 4, 5, 6]);
                order.push(1);
                if kind == "PostgreSQL" {
                    order.push(7);
                }
                if self.advanced && kind != "SQLite" {
                    order.push(9);
                }
                order
            }
            Form::Prefs(_) if self.page != ai::PAGE || !self.option => vec![],
            Form::Info(_) => vec![],
            Form::Database(_) => self
                .fields
                .iter()
                .enumerate()
                .filter(|(_, f)| {
                    matches!(
                        f.0.as_str(),
                        "Database Name"
                            | "Connection Limit"
                            | "Owner"
                            | "Tablespace"
                            | "Collation Order"
                            | "Character Classification"
                            | "Encoding"
                    )
                })
                .map(|(i, _)| i)
                .collect(),
            Form::Export | Form::Import => match self.page {
                0 | 1
                    if matches!(self.kind, Form::Import)
                        && self.transfer.as_ref().is_some_and(|t| t.table.is_some()) =>
                {
                    vec![]
                }
                0 => vec![0],
                1 => (4..self.fields.len()).collect(),
                _ => vec![],
            },
            _ => (0..self.fields.len()).collect(),
        }
    }
    pub fn val<'a>(&'a self, i: usize, cx: &'a App) -> &'a str {
        &self.fields[i].1.read(cx).value
    }
    pub fn labeled(&self, i: usize, body: impl IntoElement) -> Div {
        col()
            .flex_1()
            .gap(px(5.))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.fields[i].0.clone()),
            )
            .child(body)
    }
    pub fn input(&self, i: usize, p: Theme, cx: &Cx) -> Div {
        let f = &self.fields[i].1;
        let password = matches!(self.kind, Form::Profile(..)) && matches!(i, 6 | 15)
            || matches!(self.kind, Form::Prefs(_)) && i == ai::KEY;
        let box_element = row()
            .h(px(28.))
            .px(px(9.))
            .bg(p.input)
            .border_1()
            .border_color(p.line)
            .rounded(px(7.))
            .id(("dialog-field", i))
            .when(self.focused == Some(i), |s| {
                s.border_color(p.blue).shadow(vec![BoxShadow {
                    inset: false,
                    color: p.selected.into(),
                    offset: Default::default(),
                    blur_radius: px(0.),
                    spread_radius: px(3.),
                }])
            })
            .child(gap().h_full().child(f.clone()))
            .when(password, |r| {
                let masked = f.read(cx).masked;
                let hint = match (matches!(self.kind, Form::Prefs(_)), masked) {
                    (true, true) => "Show API key",
                    (true, false) => "Hide API key",
                    (false, true) => "Show password",
                    (false, false) => "Hide password",
                };
                r.child(
                    ui::icon_btn(
                        p,
                        if masked { "eye" } else { "eye-off" },
                        hint,
                        Panel(Password(i)),
                        cx,
                    )
                    .debug_selector(|| format!("toggle-secret-{i}")),
                )
            });
        self.labeled(i, div().child(box_element))
    }
    pub fn combo(&self, i: usize, options: &[&str], p: Theme, cx: &Cx) -> Div {
        self.labeled(
            i,
            control(
                p,
                self.val(i, cx),
                Panel(Options(i, options.iter().map(|s| s.to_string()).collect())),
                cx,
            ),
        )
    }
}
impl Workspace {
    pub(super) fn panel_edit(&mut self, cmd: Cmd, w: &mut Window, cx: &mut Cx) {
        let Some(d) = self.dialog.as_mut() else {
            return;
        };
        match cmd {
            Category(i) => {
                d.page = i;
                d.error.clear();
                self.focus.focus(w, cx);
            }
            ToggleAi => {
                if let Form::Prefs(models) = &mut d.kind {
                    d.option = !d.option;
                    d.error.clear();
                    *models = Default::default();
                    self.focus.focus(w, cx);
                }
            }
            AiModels(reload) => self.ai_models(reload, cx),
            Appearance(a) => {
                self.settings.dark = a;
                self.persist(cx);
            }
            FontMenu => self.popup(
                [12, 13, 14, 15, 16, 18]
                    .into_iter()
                    .map(|n| (format!("{n} px"), FontSize(n - self.settings.font as i32)))
                    .collect(),
            ),
            Density => self.popup(vec![
                (
                    "Standard".into(),
                    if self.settings.dense { Dense } else { Noop },
                ),
                (
                    "Compact".into(),
                    if self.settings.dense { Noop } else { Dense },
                ),
            ]),
            Advanced => d.advanced = !d.advanced,
            GroupInput => {
                let adding = d.fields[2].0 != "New group name";
                d.fields[2].0 = if adding {
                    "New group name"
                } else {
                    "Connection group"
                }
                .into();
                d.fields[2].1.update(cx, |f, cx| {
                    f.set(String::new(), cx);
                    if adding {
                        f.focus.focus(w, cx);
                    }
                });
            }
            Password(i) => d.fields[i].1.update(cx, |f, cx| {
                f.masked = !f.masked;
                cx.notify();
            }),
            Options(i, opts) => self.popup(
                opts.into_iter()
                    .map(|v| (v.clone(), Panel(Set(i, v))))
                    .collect(),
            ),
            Set(i, v) => {
                let v = if matches!(d.kind, Form::Profile(..)) && i == 2 && v == "Ungrouped" {
                    String::new()
                } else {
                    v
                };
                d.fields[i].1.update(cx, |f, cx| f.set(v.clone(), cx));
                if matches!(d.kind, Form::Database(_)) && d.fields[i].0 == "Character Set" {
                    d.fields[2]
                        .1
                        .update(cx, |f, cx| f.set(collations(&v)[0].into(), cx));
                }
                if let Some(t) = d.transfer.as_mut() {
                    if i >= 4 {
                        t.skip.remove(&(i - 4));
                        d.error.clear();
                    } else {
                        t.changed = true;
                    }
                }
            }
            ChooseDatabaseFile | ChooseIdentity => {
                let identity = matches!(cmd, ChooseIdentity);
                let index = if identity { 14 } else { 3 };
                let token = d.fields[index].1.clone();
                let picker = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some(
                        if identity {
                            "Choose SSH private key"
                        } else {
                            "Choose database file"
                        }
                        .into(),
                    ),
                });
                cx.spawn(async move |view, cx| {
                    let Ok(Ok(Some(paths))) = picker.await else {
                        return;
                    };
                    if let Some(name) = paths.first().and_then(|p| p.to_str()) {
                        let _ = view.update(cx, |s, cx| {
                            if let Some(d) = &s.dialog
                                && d.fields.get(index).is_some_and(|(_, f)| *f == token)
                            {
                                token.update(cx, |f, cx| f.set(name.to_owned(), cx));
                            }
                        });
                    }
                })
                .detach();
            }
            ChooseFile => self.choose_file(cx),
            Include(i) => {
                if let Some(t) = &mut d.transfer {
                    if let Some(i) = i {
                        if !t.skip.remove(&i) {
                            t.skip.insert(i);
                        }
                    } else {
                        t.skip.clear();
                    }
                }
            }
        }
    }
    pub(super) fn duplicate_sql(
        &self,
        t: &Target,
        old: &str,
        source: &DuplicateSource,
        name: &str,
        rows: bool,
    ) -> Result<String> {
        let fields = match source {
            DuplicateSource::Remote(model) => {
                return Ok(server::Server::duplicate_sql(model, name, rows));
            }
            DuplicateSource::Local(fields) => fields,
        };
        let session = self.sessions.get(t).context("Connect first")?;
        let ddl = session.schema.ddl.get(old).context("Table missing")?;
        let start = ddl.find('(').context("No column definitions")?;
        ensure!(
            !ddl.to_uppercase().contains("VIRTUAL TABLE"),
            "Cannot duplicate a virtual table"
        );
        let mut sql = format!("CREATE TABLE {} {};", ident(name), &ddl[start..]);
        if rows {
            let names = fields
                .iter()
                .map(|s| ident(s))
                .collect::<Vec<_>>()
                .join(", ");
            sql.push_str(&format!(
                "\nINSERT INTO {} ({names}) SELECT {names} FROM {};",
                ident(name),
                ident(old)
            ));
        }
        Ok(sql)
    }
    fn preferences(&self, d: &Dialog, cx: &Cx) -> Div {
        let p = self.theme;
        let categories = [
            ("Appearance", "sun"),
            ("SQL Editor", "square-terminal"),
            ("Data Grid", "table-2"),
            ("Shortcuts", "keyboard"),
            ("AI", "zap"),
            ("About", "info"),
        ];
        let sidebar_width = px(192.);
        let mut side = col()
            .w(sidebar_width)
            .rounded_l(px(16.))
            .h_full()
            .flex_none()
            .bg(if p.dark { p.bg } else { p.head })
            .border_r_1()
            .border_color(p.line.opacity(0.65))
            .px(px(8.))
            .child(drag(
                row()
                    .h(px(36.))
                    .pt(px(6.))
                    .gap(px(8.))
                    .px(px(8.))
                    .child(hit(
                        dot(rgb(0xff6059), 12.)
                            .id("prefs-close")
                            .tooltip(ui::tip(p, "Close settings"))
                            .debug_selector(|| "prefs-close".into()),
                        Cancel,
                        cx,
                    ))
                    .child(dot(p.line, 12.))
                    .child(dot(p.line, 12.)),
                cx,
            ));
        let groups = [
            ("General", &[0, 3, updates::PAGE][..]),
            ("Workspace", &[1, 2, ai::PAGE][..]),
        ];
        for (index, (group, pages)) in groups.into_iter().enumerate() {
            side = side.child(
                row()
                    .debug_selector(move || format!("prefs-group-{group}"))
                    .when(index > 0, |r| r.mt(px(16.)))
                    .h(px(28.))
                    .px(px(8.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.ink.opacity(0.62))
                    .child(group),
            );
            for &i in pages {
                let (name, symbol) = categories[i];
                let selected = d.page == i;
                // Keep adjacent hit areas continuous while separating their highlights.
                let label = row()
                    .w_full()
                    .h(px(30.))
                    .px(px(8.))
                    .gap(px(8.))
                    .rounded(px(10.))
                    .text_size(px(13.5))
                    .when_else(
                        selected,
                        |r| r.bg(p.ink.opacity(0.10)),
                        |r| r.group_hover("pref-item", move |s| s.bg(p.ink.opacity(0.055))),
                    )
                    .child(icon(symbol, 16., p.ink).debug_selector(|| format!("pref-icon-{i}")))
                    .child(name);
                side = side.child(hit(
                    row()
                        .id(("pref", i))
                        .debug_selector(|| format!("pref-{i}"))
                        .group("pref-item")
                        .py(px(2.))
                        .child(label),
                    Panel(Category(i)),
                    cx,
                ));
            }
        }
        let mut body = col().flex_1().p(px(18.)).gap(px(12.));
        let setting = |name: &'static str, control: Stateful<Div>| {
            box_view(p).bg(p.bg).child(
                row()
                    .h(px(38.))
                    .px(px(13.))
                    .child(name)
                    .child(gap())
                    .child(control),
            )
        };
        match d.page {
            0 => {
                let mut cards = row().gap(px(7.));
                for (theme, label, symbol) in [
                    (None, "System", "monitor"),
                    (Some(false), "Light", "sun"),
                    (Some(true), "Dark", "moon"),
                ] {
                    let selected = self.settings.dark == theme;
                    let color = if selected { p.blue } else { p.ink };
                    let dark = theme == Some(true);
                    let light = theme == Some(false);
                    let edge = if dark {
                        (0x975399, 0x173e94)
                    } else {
                        (0xfbb0d4, 0x377dff)
                    };
                    let mut mini = row()
                        .w_full()
                        .h(px(80.))
                        .rounded(px(8.))
                        .pt(px(13.))
                        .px(px(13.))
                        .bg(linear_gradient(
                            135.,
                            linear_color_stop(rgb(edge.0), 0.),
                            linear_color_stop(rgb(edge.1), 1.),
                        ))
                        .child(
                            row()
                                .items_start()
                                .justify_center()
                                .h_full()
                                .w(px(37.))
                                .rounded_tl(px(5.))
                                .pt(px(6.))
                                .gap(px(2.))
                                .bg(rgb(if dark { 0x2b3045 } else { 0xe1e6f4 }))
                                .child(dot(rgb(0xff675f), 4.))
                                .child(dot(rgb(0xffb01e), 4.))
                                .child(dot(rgb(0x21c789), 4.)),
                        );
                    let mut content = col()
                        .flex_1()
                        .h_full()
                        .rounded_tr(px(5.))
                        .p(px(8.))
                        .pt(px(10.))
                        .gap(px(6.))
                        .bg(rgb(if light { 0xffffff } else { 0x1e2130 }));
                    for size in [48., 67., 55.] {
                        content = content.child(div().w(px(size)).h(px(4.)).rounded_full().bg(
                            rgb(if size == 48. {
                                0x6597f1
                            } else if light {
                                0xd3dae6
                            } else {
                                0x5d6476
                            }),
                        ));
                    }
                    mini = mini.child(content);
                    cards = cards.child(hit(
                        col()
                            .debug_selector(move || format!("scheme-{label}"))
                            .flex_1()
                            .items_center()
                            .gap(px(5.))
                            .child(
                                div()
                                    .w_full()
                                    .p(px(2.))
                                    .border_2()
                                    .id(label)
                                    .border_color(if selected { p.blue } else { p.bar })
                                    .hover(|s| if selected { s } else { s.border_color(p.dim) })
                                    .rounded(px(12.))
                                    .child(mini),
                            )
                            .child(
                                row()
                                    .gap(px(6.))
                                    .text_color(color)
                                    .text_size(px(12.))
                                    .child(icon(symbol, 14., color))
                                    .child(label)
                                    .when(selected, |r| r.child(icon("check", 14., color))),
                            ),
                        Panel(Appearance(theme)),
                        cx,
                    ));
                }
                body = body.child("Color scheme").child(cards);
            }
            1 => {
                body = body
                    .child(setting(
                        "Editor font size",
                        control(
                            p,
                            &format!("{} px", self.settings.font),
                            Panel(FontMenu),
                            cx,
                        ),
                    ))
                    .child("Preview")
                    .child(box_view(p).bg(p.bg).p(px(16.)).child(ui::sql_code(
                        p,
                        "SELECT id, name\nFROM items\nORDER BY name ASC\nLIMIT 50;",
                        self.settings.font,
                    )))
                    .child(muted(p, "Applies to the editor and SQL previews."));
            }
            2 => {
                let dense = self.settings.dense;
                let mut grid = box_view(p);
                for (i, name) in ["Name", "Alpha", "Bravo", "Charlie"].iter().enumerate() {
                    grid = grid.child(
                        row()
                            .h(px(self.settings.row_height()))
                            .border_b_1()
                            .border_color(p.grid)
                            .bg(if i == 0 { p.head } else { p.bg })
                            .child(
                                row()
                                    .w(px(72.))
                                    .h_full()
                                    .pl(px(12.))
                                    .mr(px(14.))
                                    .border_r_1()
                                    .border_color(p.grid)
                                    .child(if i == 0 { "ID".into() } else { i.to_string() }),
                            )
                            .child(*name),
                    );
                }
                body = body
                    .child(setting(
                        "Row height",
                        control(
                            p,
                            if dense { "Compact" } else { "Standard" },
                            Panel(Density),
                            cx,
                        ),
                    ))
                    .child("Preview")
                    .child(grid);
            }
            ai::PAGE => body = self.ai_settings(d, cx),
            updates::PAGE => body = self.about(cx),
            _ => {
                let mut list = box_view(p).bg(p.bg);
                for (label, key) in [
                    ("Run query", "⌘ Enter"),
                    ("Refresh", ui::REFRESH_KEY),
                    ("New query", "⌘ J"),
                    ("Find / Replace in SQL", "⌘ F / ⌥ ⌘ F"),
                    ("Next / Previous match", "Enter / ⇧ Enter"),
                    ("Add next occurrence", "⌘ D"),
                    ("Add or remove cursor", "⌥ Click"),
                    ("Jump to matching bracket", "⇧ ⌘ \\"),
                    ("Expand SQL snippet", "Tab"),
                    ("Save query or review changes", "⌘ S"),
                    ("Search objects", "⌘ K"),
                    ("Quick open", "⌘ P"),
                    ("Preferences", "⌘ ,"),
                    ("Move focused column grip", "⌥ ↑ / ↓"),
                    ("Cancel editing", "Esc"),
                ] {
                    list = list.child(
                        row()
                            .px(px(14.))
                            .h(px(34.))
                            .border_b_1()
                            .border_color(p.grid)
                            .child(label)
                            .child(gap())
                            .child(
                                div()
                                    .rounded(px(4.))
                                    .px(px(6.))
                                    .bg(p.head)
                                    .border_1()
                                    .border_color(p.line)
                                    .text_size(px(12.))
                                    .child(key),
                            ),
                    );
                }
                body = body.min_h_0().child(
                    col()
                        .id("shortcut-scroll")
                        .overflow_y_scroll()
                        .child(list.flex_none()),
                );
            }
        }
        row()
            .w(sidebar_width + px(532.))
            .h(px(410.))
            .bg(p.bar)
            .rounded(px(16.))
            .child(side)
            .child(
                col()
                    .h_full()
                    .flex_1()
                    .child(drag(
                        row()
                            .h(px(43.))
                            .border_b_1()
                            .border_color(p.line)
                            .px(px(22.))
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(categories[d.page].0),
                        cx,
                    ))
                    .child(body)
                    .child(
                        row()
                            .h(px(46.))
                            .border_t_1()
                            .border_color(p.line)
                            .px(px(22.))
                            .gap(px(8.))
                            .child(icon("settings-2", 14., p.dim))
                            .child(muted(
                                p,
                                if d.page == ai::PAGE {
                                    "Click Done to save AI settings"
                                } else {
                                    "Changes apply immediately"
                                },
                            ))
                            .child(gap())
                            .child(
                                primary("Done", Submit, cx)
                                    .debug_selector(|| "prefs-done".into())
                                    .min_w(px(66.)),
                            ),
                    ),
            )
    }

    fn connection_status(&self, d: &Dialog, cx: &Cx) -> Div {
        let p = self.theme;
        let status = row().flex_none().mx(px(22.)).mb(px(14.)).gap(px(9.));
        if d.error.is_empty() {
            return status
                .debug_selector(|| "profile-form-info".into())
                .child(if d.info == "Connecting…" {
                    ui::spinner(p)
                } else {
                    icon("info", 14., p.dim)
                })
                .child(muted(p, &d.info).flex_1().min_w_0());
        }
        let color = if p.dark { rgb(0xffafab) } else { rgb(0xb42331) };
        status
            .debug_selector(|| "connection-error".into())
            .items_start()
            .pl(px(12.))
            .pr(px(8.))
            .py(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(color.opacity(0.22))
            .bg(if p.dark { rgb(0x412a31) } else { rgb(0xffeded) })
            .child(icon("circle-exclamation-point", 16., color).mt(px(4.)))
            .child(
                col()
                    .flex_1()
                    .my(px(3.))
                    .max_h(px(90.))
                    .id("connection-error-scroll")
                    .overflow_y_scroll()
                    .child(
                        div()
                            .debug_selector(|| "connection-error-text".into())
                            .flex_none()
                            .whitespace_normal()
                            .text_size(px(12.5))
                            .line_height(px(18.))
                            .text_color(color)
                            .child(d.error.clone()),
                    ),
            )
            .child(
                ui::icon_btn(
                    p,
                    "copy",
                    "Copy connection error",
                    Copy(d.error.clone()),
                    cx,
                )
                .debug_selector(|| "copy-connection-error".into()),
            )
    }
    fn connection(&self, d: &Dialog, height: f32, cx: &Cx) -> Div {
        let p = self.theme;
        let details = matches!(d.kind, Form::Profile(..));
        let tabbed = matches!(&d.kind, Form::Profile(_, kind) if kind != "SQLite");
        let edit = matches!(d.kind, Form::Profile(Some(_), _));
        let header = drag(
            row()
                .h(px(51.))
                .rounded_t(px(16.))
                .flex_none()
                .px(px(28.))
                .gap(px(9.))
                .bg(p.bar)
                .border_b_1()
                .border_color(p.line)
                .child(icon("plug", 17., p.blue))
                .child(
                    div()
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(if edit {
                            "Edit Connection"
                        } else {
                            "New Connection"
                        }),
                )
                .child(gap())
                .when(!edit, |r| {
                    r.child(steps(
                        p,
                        &["Database", "Details"],
                        usize::from(details),
                        true,
                    ))
                    .child(vline(p))
                })
                .child(ui::icon_btn(p, "x", "Close", Cancel, cx)),
            cx,
        );
        let mut footer = row()
            .debug_selector(|| "connection-footer".into())
            .flex_none()
            .h(px(54.))
            .rounded_b(px(16.))
            .bg(p.bar)
            .border_t_1()
            .border_color(p.line)
            .px(px(28.))
            .gap(px(9.));
        let mut body = col().flex_none().px(px(22.)).py(px(14.)).gap(px(10.));
        if let Form::Profile(_, kind) = &d.kind {
            let v = |i| d.val(i, cx);
            let file = kind == "SQLite";
            let endpoint = if file {
                v(3).to_string()
            } else {
                format!("{}@{}:{}", v(5), v(3), v(4))
            };
            let section = |name: &'static str| {
                row()
                    .gap(px(12.))
                    .mt(px(3.))
                    .text_color(p.dim)
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name)
                    .child(gap().h(px(1.)).bg(p.grid))
            };
            let pair = || row().gap(px(20.));
            body = body
                .child(
                    row()
                        .pb(px(15.))
                        .border_b_1()
                        .border_color(p.grid)
                        .gap(px(12.))
                        .child(self.logo(kind, 32., true))
                        .child(
                            col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_size(px(16.))
                                        .child(kind.clone()),
                                )
                                .child(muted(p, endpoint).font_family("Menlo").text_size(px(11.5))),
                        )
                        .child(gap())
                        .when(!edit, |r| {
                            r.child(
                                btn(p, "", "Change engine", NewConnection, cx).text_color(p.blue),
                            )
                        }),
                )
                .child(pair().child(d.input(0, p, cx)).child({
                    let adding = d.fields[2].0 == "New group name";
                    let options = std::iter::once("Ungrouped".to_string())
                        .chain(self.settings.groups.iter().cloned())
                        .collect();
                    row()
                        .flex_1()
                        .gap(px(4.))
                        .child(if adding {
                            d.input(2, p, cx)
                        } else {
                            d.labeled(
                                2,
                                control(
                                    p,
                                    if v(2).is_empty() { "Ungrouped" } else { v(2) },
                                    Panel(Options(2, options)),
                                    cx,
                                ),
                            )
                        })
                        .child(
                            ui::icon_btn(
                                p,
                                if adding { "x" } else { "folder-plus" },
                                if adding {
                                    "Cancel new group"
                                } else {
                                    "New connection group"
                                },
                                Panel(GroupInput),
                                cx,
                            )
                            .mt(px(22.)),
                        )
                }));
            if !file {
                let tab = |index, label| {
                    hit(
                        ui::tab(p, ("connection-tab", index), d.page == index)
                            .debug_selector(|| format!("connection-tab-{index}"))
                            .child(label),
                        Panel(Category(index)),
                        cx,
                    )
                };
                // Reserve the taller page's scroll extent so switching at the
                // bottom of a short window doesn't clamp the scroll position.
                body = body.min_h(px(484.)).child(
                    row()
                        .h(px(30.))
                        .border_b_1()
                        .border_color(p.line)
                        .child(tab(0, "General"))
                        .child(tab(1, "SSH Tunnel"))
                        .when(v(10) == "On", |r| r.child(dot(p.green, 7.))),
                );
            }
            if !file && d.page == 1 {
                let toggle = |i: usize, label: &'static str| {
                    let on = v(i) == "On";
                    hit(
                        row()
                            .gap(px(8.))
                            .child(ui::checkbox(p, on, false))
                            .child(label),
                        Panel(Set(i, if on { "Off" } else { "On" }.into())),
                        cx,
                    )
                };
                let key_file = row()
                    .gap(px(8.))
                    .child(d.input(14, p, cx))
                    .child(btn(p, "folder-open", "Browse", Panel(ChooseIdentity), cx).mt(px(22.)));
                let host_hint = "By default the host key must be in ~/.ssh/known_hosts. Changed keys are rejected.";
                body = body
                    .child(toggle(10, "Use SSH tunnel"))
                    .child(muted(
                        p,
                        "The database host on General is resolved from the SSH server.",
                    ))
                    .child(
                        pair()
                            .child(d.input(11, p, cx).flex_grow(3.))
                            .child(d.input(12, p, cx)),
                    )
                    .child(
                        pair()
                            .child(d.input(13, p, cx))
                            .child(d.input(15, p, cx).flex_grow(1.7)),
                    )
                    .child(key_file)
                    .child(toggle(16, "Trust and remember previously unknown hosts"))
                    .child(muted(p, host_hint));
            } else if file {
                body = body
                    .child(section("Local database"))
                    .child(row().gap(px(8.)).child(d.input(3, p, cx)).child(
                        btn(p, "folder-open", "Browse", Panel(ChooseDatabaseFile), cx).mt(px(22.)),
                    ))
                    .child(pair().child(d.input(1, p, cx)).child(d.combo(
                        4,
                        &["Read / Write", "Read Only", "Create if Missing"],
                        p,
                        cx,
                    )))
                    .child(hit(
                        row()
                            .gap(px(8.))
                            .text_color(p.blue)
                            .child(icon("sliders-horizontal", 14., p.blue))
                            .child("Advanced")
                            .child(gap())
                            .child(muted(p, format!("Timeout {}s", v(5))))
                            .child(icon(
                                if d.advanced {
                                    "chevron-up"
                                } else {
                                    "chevron-down"
                                },
                                13.,
                                p.blue,
                            )),
                        Panel(Advanced),
                        cx,
                    ))
                    .when(d.advanced, |r| r.child(d.input(5, p, cx)));
            } else {
                body = body
                    .child(section("Server and authentication"))
                    .child(
                        pair()
                            .child(d.input(3, p, cx).flex_grow(3.))
                            .child(d.input(4, p, cx)),
                    )
                    .child(pair().child(d.input(5, p, cx)).child(d.input(6, p, cx)))
                    .child(pair().child(d.input(1, p, cx)).child(if kind == "MySQL" {
                        d.combo(7, &["utf8mb4", "utf8", "latin1", "ascii", "binary"], p, cx)
                    } else {
                        d.input(7, p, cx)
                    }))
                    .child(hit(
                        row()
                            .gap(px(8.))
                            .border_t_1()
                            .border_color(p.grid)
                            .pt(px(11.))
                            .mt(px(2.))
                            .text_color(p.blue)
                            .child(icon("sliders-horizontal", 14., p.blue))
                            .child("Advanced")
                            .child(gap())
                            .child(muted(p, format!("SSL {} · Timeout {}s", v(8), v(9))))
                            .child(icon(
                                if d.advanced {
                                    "chevron-up"
                                } else {
                                    "chevron-down"
                                },
                                13.,
                                p.blue,
                            )),
                        Panel(Advanced),
                        cx,
                    ));
                if d.advanced {
                    body = body.child(
                        pair()
                            .child(d.combo(
                                8,
                                &[
                                    "Disabled",
                                    "Preferred",
                                    "Required",
                                    "Verify CA",
                                    "Verify Full",
                                ],
                                p,
                                cx,
                            ))
                            .child(d.input(9, p, cx)),
                    );
                }
            }
            footer = footer
                .child(
                    btn(p, "plug", "Test Connection", Check, cx)
                        .border_1()
                        .border_color(p.line)
                        .bg(p.input)
                        .px(px(14.))
                        .h(px(27.)),
                )
                .child(hit(
                    row()
                        .gap(px(7.))
                        .ml(px(7.))
                        .text_size(px(12.))
                        .child(ui::checkbox(p, d.option, false))
                        .child("Connect after saving"),
                    OptionToggle,
                    cx,
                ))
                .child(gap())
                .child(secondary(
                    p,
                    if edit { "Cancel" } else { "‹  Back" },
                    if edit { Cancel } else { NewConnection },
                    cx,
                ))
                .child(primary(&d.button, Submit, cx).h(px(28.)));
        } else {
            let mut cards = row().gap(px(12.)).mt(px(15.));
            for (i, (engine, port, _)) in PROVIDERS.iter().enumerate() {
                cards = cards.child(hit(
                    col()
                        .id(("provider", i))
                        .debug_selector(|| format!("provider-{i}"))
                        .flex_1()
                        .h(px(129.))
                        .rounded(px(12.))
                        .border_1()
                        .border_color(p.line)
                        .hover(move |s| s.border_color(p.blue).bg(p.alt))
                        .items_center()
                        .justify_center()
                        .gap(px(3.))
                        .child(self.logo(engine, 40., true))
                        .child(
                            div()
                                .mt(px(10.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(*engine),
                        )
                        .child(
                            muted(
                                p,
                                if port.is_empty() {
                                    "Local file".into()
                                } else {
                                    format!("Port {port}")
                                },
                            )
                            .text_size(px(11.5)),
                        ),
                    Provider(i),
                    cx,
                ));
            }
            body = body
                .p(px(30.))
                .gap(px(7.))
                .child(
                    div()
                        .text_size(px(20.))
                        .line_height(px(25.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Choose a database engine"),
                )
                .child(
                    muted(
                        p,
                        "Select an engine to configure its connection and sidebar group.",
                    )
                    .text_size(px(13.)),
                )
                .child(cards);
            footer = footer
                .child(icon("info", 14., p.dim))
                .child(muted(p, "Choose a database driver."))
                .child(gap())
                .child(secondary(p, "Cancel", Cancel, cx));
        }
        col()
            .w(px(780.))
            // Keep the centered dialog anchored across General, Advanced and SSH.
            .when(tabbed, |form| form.h(px(620.)))
            .max_h(px(height - 44.))
            .child(header)
            .child(
                col()
                    .flex_grow(1.)
                    .id("profile-form")
                    .debug_selector(|| "connection-form".into())
                    .overflow_y_scroll()
                    .child(body),
            )
            .when(details || !d.error.is_empty(), |form| {
                form.child(self.connection_status(d, cx))
            })
            .child(footer)
    }
    fn database(&self, d: &Dialog, i: usize, cx: &Cx) -> Div {
        let p = self.theme;
        let profile = &self.settings.profiles[i];
        let mut body = col().gap(px(13.)).px(px(22.)).pb(px(18.)).child(
            row()
                .gap(px(9.))
                .child(self.logo(&profile.kind, 23., profile.online))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(profile.name.clone()),
                )
                .child(icon("chevron-right", 12., p.dim))
                .child(muted(p, &profile.kind))
                .child(gap())
                .child(
                    div()
                        .px(px(7.))
                        .rounded(px(5.))
                        .text_color(p.blue)
                        .bg(p.selected)
                        .text_size(px(11.))
                        .child(if profile.online {
                            "Connected"
                        } else {
                            "Disconnected"
                        }),
                ),
        );
        let info = matches!(d.kind, Form::Info(_));
        let footer = footer(p)
            .when_else(
                info,
                |r| r.child(muted(p, "Connection settings")).child(gap()),
                |r| r.child(gap()).child(secondary(p, "Cancel", Cancel, cx)),
            )
            .child(primary(&d.button, Submit, cx).min_w(px(66.)));
        if info {
            let pairs = |values: Vec<(&str, String)>| {
                let mut grid = box_view(p);
                for (i, pair) in values.chunks(2).enumerate() {
                    let mut line = row()
                        .h(px(30.))
                        .when(i > 0, |r| r.border_t_1().border_color(p.line));
                    for (j, (k, val)) in pair.iter().enumerate() {
                        line = line.child(
                            row()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .px(px(10.))
                                .when(j > 0, |r| r.border_l_1().border_color(p.line))
                                .child(muted(p, *k))
                                .child(gap())
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(val.clone()),
                                ),
                        );
                    }
                    grid = grid.child(line);
                }
                grid
            };
            let opt = |label: &str, fallback: &str| {
                profile
                    .options
                    .get(label)
                    .map_or_else(|| fallback.to_owned(), Clone::clone)
            };
            let db = d.val(0, cx);
            let active = self
                .sessions
                .iter()
                .find(|(t, _)| t.profile == i && t.db == db && *t == &self.tab().target)
                .or_else(|| {
                    self.sessions
                        .iter()
                        .find(|(t, _)| t.profile == i && t.db == db)
                });
            let engine = active.map_or_else(
                || profile.kind.clone(),
                |(_, s)| format!("{} {}", profile.kind, s.version),
            );
            let mut connection = if profile.kind == "SQLite" {
                vec![
                    ("File", opt("Database file", db)),
                    ("Access mode", opt("Access mode", "Read / Write")),
                    ("Timeout", format!("{} s", opt("Timeout", "30"))),
                    ("Engine", engine),
                ]
            } else {
                vec![
                    ("Host", profile.host.clone()),
                    ("Port", profile.port.clone()),
                    ("User", profile.user.clone()),
                    ("SSL mode", opt("SSL mode", "Preferred")),
                    ("Timeout", format!("{} s", opt("Timeout", "30"))),
                    ("Engine", engine),
                ]
            };
            if profile.ssh.enabled {
                connection.extend([
                    (
                        "SSH host",
                        format!("{}:{}", profile.ssh.host, profile.ssh.port),
                    ),
                    ("SSH user", profile.ssh.user.clone()),
                ]);
            }
            let options = active.map_or_else(
                || vec![("Status", "Not connected".into())],
                |(_, s)| s.details.clone(),
            );
            body = body
                .child(pairs(connection))
                .child(
                    row()
                        .gap(px(8.))
                        .child(icon("database", 15., p.blue))
                        .child("Database")
                        .child(gap())
                        .child(
                            control(p, db, Panel(Options(0, profile.databases.clone())), cx)
                                .w(px(307.)),
                        ),
                )
                .child(pairs(options));
        } else {
            let mut templates = vec!["template1", "template0"];
            templates.extend(profile.databases.iter().map(String::as_str));
            let field = |i: usize| {
                let choices: &[&str] = match d.fields[i].0.as_str() {
                    "Template" => &templates,
                    "Character Set" => &["utf8mb4", "utf8", "latin1", "ascii", "binary"],
                    "Collation" => collations(d.val(1, cx)),
                    _ => &[],
                };
                if choices.is_empty() {
                    d.input(i, p, cx)
                } else {
                    d.combo(i, choices, p, cx)
                }
            };
            let mut i = 0;
            if d.fields.len() % 2 == 1 {
                body = body.child(field(0).flex_none());
                i += 1;
            }
            while i < d.fields.len() {
                body = body.child(row().gap(px(14.)).child(field(i)).child(field(i + 1)));
                i += 2;
            }
            body = body.child(
                row()
                    .gap(px(8.))
                    .child(icon("info", 14., p.dim))
                    .child(muted(
                        p,
                        "Creates a database on this server with the selected options.",
                    )),
            );
        }
        col()
            .w(px(596.))
            .child(heading(p, d, cx))
            .child(body)
            .child(error(d))
            .child(footer)
    }
    fn small_dialog(&self, d: &Dialog, height: f32, cx: &Cx) -> Div {
        let p = self.theme;
        let mut body = col()
            .gap(px(13.))
            .px(px(24.))
            .pt(px(6.))
            .pb(px(6.))
            .flex_none();
        let danger;
        let creating_schema = matches!(d.kind, Form::Schema(_)) && self.creating_schema();
        let mut button = d.button.clone();
        let mut cancel = "Cancel";
        let preview = |sql: &str| {
            box_view(p).bg(p.head).p(px(10.)).child(
                col()
                    .max_h(px(150.))
                    .id("change-preview")
                    .overflow_y_scroll()
                    .overflow_x_scroll()
                    .child(ui::sql_code(p, sql, 12.)),
            )
        };
        match &d.kind {
            Form::DeleteSnippet(name) => {
                danger = true;
                body = body.child(format!("Delete snippet “{name}”?"));
            }
            Form::RestoreWorkspace { tabs, targets } => {
                danger = false;
                cancel = "Start Fresh";
                let count = if *tabs == 1 {
                    "1 tab".to_owned()
                } else {
                    format!("{tabs} tabs")
                };
                let question = if targets.is_empty() {
                    format!(
                        "LumaDB closed unexpectedly. Reopen {count} from your previous session?"
                    )
                } else {
                    format!(
                        "LumaDB closed unexpectedly. Reopen {count} and reconnect to the databases below?"
                    )
                };
                let mut list = box_view(p).flex_none().p(px(10.)).gap(px(8.));
                for target in targets {
                    let profile = &self.settings.profiles[target.profile];
                    let mut path = format!("{} / {}", profile.name, target.db);
                    if !target.schema.is_empty() {
                        path.push_str(&format!(" / {}", target.schema));
                    }
                    list = list.child(
                        row()
                            .gap(px(8.))
                            .child(icon("database", 14., p.dim))
                            .child(div().truncate().child(path)),
                    );
                }
                body = body
                    .debug_selector(|| "restore-workspace-prompt".into())
                    .child(div().whitespace_normal().child(question))
                    .when(!targets.is_empty(), |d| d.child(list))
                    .child(
                        muted(p, "Restored SQL drafts won’t run automatically. Start Fresh discards unsaved drafts.")
                            .whitespace_normal(),
                    );
            }
            Form::Members(m) => {
                danger = false;
                if !m.select_only {
                    body = body.child(d.input(0, p, cx).flex_none());
                }
                let label = m.scope.as_ref().map_or("Connections", |t| t.db.as_str());
                let check = |i: usize, n: Option<String>, label: String, checked: bool| {
                    hit(
                        row()
                            .id(("member", i))
                            .h(px(28.))
                            .flex_none()
                            .gap(px(9.))
                            .px(px(8.))
                            .rounded(px(5.))
                            .hover(move |s| s.bg(p.hover))
                            .child(ui::checkbox(p, checked, false))
                            .child(gap().truncate().child(label)),
                        Explore(explorer::Cmd::Check(n)),
                        cx,
                    )
                };
                body = body.child(muted(
                    p,
                    format!(
                        "{label}  ·  {} of {} selected",
                        m.selected.len(),
                        m.names.len()
                    ),
                ));
                if !m.names.is_empty() {
                    let all = m.selected.len() == m.names.len();
                    let mut list = box_view(p).p(px(5.)).child(check(
                        0,
                        None,
                        if all { "Clear all" } else { "Select all" }.into(),
                        all,
                    ));
                    for (i, n) in m.names.iter().enumerate() {
                        list = list.child(check(
                            i + 1,
                            Some(n.clone()),
                            n.clone(),
                            m.selected.contains(n),
                        ));
                    }
                    body = body.child(list.flex_none());
                }
                if !m.select_only {
                    body = body.child(muted(
                        p,
                        "Selected members move here from their previous groups.",
                    ));
                }
            }
            Form::Remove { object, context } => {
                danger = !matches!(object, Removal::Group(_) | Removal::TableGroup(..));
                if !context.is_empty() {
                    body = body.child(muted(p, context));
                }
                body = body.child(div().whitespace_normal().child(d.info.clone()));
                if let Some((_, sql)) = object.sql() {
                    body = body.child(preview(&sql));
                }
            }
            Form::BatchValue(names) => {
                danger = false;
                body = body
                    .child(d.combo(
                        0,
                        &names.iter().map(String::as_str).collect::<Vec<_>>(),
                        p,
                        cx,
                    ))
                    .when(!d.option, |body| body.child(d.input(1, p, cx)))
                    .child(hit(
                        row()
                            .gap(px(8.))
                            .child(ui::checkbox(p, d.option, false))
                            .child("Set to NULL"),
                        OptionToggle,
                        cx,
                    ));
            }
            Form::BatchDelete | Form::CloseDraft(_) | Form::CloseTabs(_) => {
                danger = true;
                body = body.child(div().whitespace_normal().child(d.info.clone()));
            }
            Form::Confirm(_, sql) => {
                danger = true;
                button = d.title.clone();
                body = body
                    .child(muted(
                        p,
                        format!(
                            "{} / {}",
                            self.tab().target.db,
                            self.tab()
                                .data
                                .editable
                                .as_ref()
                                .map_or("", |s| s.base.table.as_str())
                        ),
                    ))
                    .child("Delete this row from the table?")
                    .child(preview(sql));
            }
            Form::Schema(t) => {
                danger = false;
                let name = d.val(0, cx).trim();
                body = body
                    .child(
                        row().gap(px(6.)).child(icon("database", 14., p.dim)).child(
                            muted(
                                p,
                                format!("{} / {}", self.settings.profiles[t.profile].name, t.db),
                            )
                            .truncate(),
                        ),
                    )
                    .child(
                        d.input(0, p, cx)
                            .flex_none()
                            .debug_selector(|| "schema-name".into()),
                    )
                    .child(if name.is_empty() {
                        preview("CREATE SCHEMA …")
                    } else {
                        preview(&db::create_schema_sql(name))
                    });
            }
            Form::Rename(t, old) | Form::DuplicateTable(t, old, _) => {
                danger = false;
                let dup = matches!(d.kind, Form::DuplicateTable(..));
                let name = d.val(0, cx);
                body = body.child(muted(p, format!("{} / {old}", t.db)));
                if dup {
                    body=body.child(div().whitespace_normal().child("Copies columns and table constraints. Separate indexes and triggers stay on the original."));
                }
                body = body.child(d.input(0, p, cx).flex_none());
                if dup {
                    body = body.child(hit(
                        row()
                            .gap(px(8.))
                            .child(ui::checkbox(p, d.option, false))
                            .child("Copy rows with table structure"),
                        OptionToggle,
                        cx,
                    ));
                }
                body = match &d.kind {
                    Form::DuplicateTable(_, _, Some(source)) => {
                        let sql = self
                            .duplicate_sql(t, old, source, name, d.option)
                            .unwrap_or_else(|e| e.to_string());
                        body.child(preview(&sql))
                    }
                    Form::DuplicateTable(_, _, None) if d.error.is_empty() => body.child(
                        row()
                            .gap(px(6.))
                            .child(ui::spinner(p))
                            .child(muted(p, "Loading columns…")),
                    ),
                    Form::DuplicateTable(..) => body,
                    _ => body.child(preview(&format!(
                        "ALTER TABLE {} RENAME TO {};",
                        ident(old),
                        ident(name)
                    ))),
                };
            }
            _ => {
                for i in 0..d.fields.len() {
                    body = body.child(d.input(i, p, cx).flex_none());
                }
                if !d.info.is_empty() {
                    body = body.child(muted(p, &d.info).line_height(px(22.)));
                }
                danger = false;
            }
        }
        col()
            .w(px(422.))
            .child(heading(p, d, cx))
            .child(
                col()
                    .max_h(px(height - 175.))
                    .id("dialog-body")
                    .overflow_y_scroll()
                    .child(body),
            )
            .child(error(d))
            .child(
                row()
                    .gap(px(9.))
                    .px(px(24.))
                    .pt(px(12.))
                    .pb(px(24.))
                    .justify_end()
                    .when_else(
                        creating_schema,
                        |row| {
                            row.child(
                                ui::row()
                                    .h(px(28.))
                                    .gap(px(8.))
                                    .debug_selector(|| "creating-schema".into())
                                    .child(ui::spinner(p))
                                    .child(muted(p, "Creating schema…")),
                            )
                        },
                        |row| {
                            row.child(
                                secondary(p, cancel, Cancel, cx)
                                    .debug_selector(|| "dialog-cancel".into()),
                            )
                            .child(
                                ui::submit_button(&button, Submit, danger, cx)
                                    .debug_selector(|| "dialog-submit".into())
                                    .when(matches!(d.kind, Form::DuplicateTable(_, _, None)), |b| {
                                        b.opacity(0.45).cursor_default()
                                    })
                                    .min_w(px(66.))
                                    .h(px(28.)),
                            )
                        },
                    ),
            )
    }
    pub(super) fn dismiss_dialog(&mut self, cx: &mut Cx) {
        if let Some(dialog) = self.dialog.take() {
            self.fade_out_dialog(dialog, cx);
        }
    }

    pub(super) fn fade_out_dialog(&mut self, dialog: Dialog, cx: &mut Cx) {
        if cx.reduce_motion() || dialog.opacity.get() == 0. {
            return;
        }
        // Dropping this task when another dialog opens cancels the old cleanup.
        let cleanup = cx.spawn(async move |view, cx| {
            cx.background_executor().timer(DIALOG_FADE).await;
            let _ = view.update(cx, |s, cx| {
                s.closing_dialog = None;
                cx.notify();
            });
        });
        self.closing_dialog = Some(ClosingDialog {
            dialog,
            _cleanup: cleanup,
        });
    }

    pub(super) fn dialog_view(&self, d: &Dialog, width: f32, height: f32, cx: &Cx) -> AnyElement {
        let p = self.theme;
        let closing = self.dialog.is_none();
        let opacity = d.opacity.clone();
        let content = match d.kind {
            Form::Snippets | Form::Snippet(_) => self.snippet_view(d, cx),
            Form::Finder(ref finder) => finder.view(d, self.theme, cx),
            Form::Prefs(_) => self.preferences(d, cx),
            Form::SoftwareUpdate => self.update_dialog(d, cx),
            Form::Providers | Form::Profile(..) => self.connection(d, height, cx),
            Form::Info(i) | Form::Database(i) => self.database(d, i, cx),
            Form::Export | Form::Import => self.transfer_view(d, height, cx),
            _ => self.small_dialog(d, height, cx),
        };
        let dx = f32::from(d.offset.x).clamp(-width * 0.22, width * 0.22);
        let dy = f32::from(d.offset.y).clamp(-height * 0.18, height * 0.18);
        let frame = col()
            .relative()
            .left(px(dx))
            .top(px(dy))
            .max_h(px(height - 12.))
            .bg(p.bg)
            .rounded(px(16.))
            .shadow_xl()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(content);
        row()
            .absolute()
            .inset_0()
            .justify_center()
            .bg(rgba(0x0a112356))
            .when(!closing, |layer| {
                layer
                    .occlude()
                    .when(!matches!(d.kind, Form::RestoreWorkspace { .. }), |layer| {
                        layer.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|s, _, w, cx| s.action(Cancel, w, cx)),
                        )
                    })
            })
            .child(
                frame
                    .debug_selector(|| "dialog-frame".into())
                    .when(closing || self.creating_schema(), |frame| {
                        frame.child(div().absolute().inset_0().occlude())
                    }),
            )
            .with_animation(
                if closing {
                    "dialog-disappear"
                } else {
                    "dialog-appear"
                },
                Animation::new(DIALOG_FADE).with_max_fps(40.),
                move |layer, t| {
                    // Reverse from the last painted opacity even on a quick dismissal.
                    if closing {
                        layer.opacity(opacity.get() * (1. - t * t))
                    } else {
                        opacity.set(1. - 0.55 * (1. - t).powi(2));
                        layer.opacity(opacity.get())
                    }
                },
            )
            .into_any_element()
    }
}
pub fn heading(p: Theme, d: &Dialog, cx: &Cx) -> Div {
    let close_hint = if matches!(d.kind, Form::RestoreWorkspace { .. }) {
        "Start fresh and discard unsaved drafts"
    } else {
        "Close"
    };
    drag(
        row()
            .flex_none()
            .h(px(46.))
            .pt(px(6.))
            .px(px(23.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(d.title.clone()),
            )
            .child(gap())
            .child(ui::icon_btn(p, "x", close_hint, Cancel, cx)),
        cx,
    )
}
pub fn footer(p: Theme) -> Div {
    row()
        .flex_none()
        .h(px(46.))
        .rounded_b(px(16.))
        .border_t_1()
        .border_color(p.line)
        .bg(p.bar)
        .px(px(22.))
        .gap(px(8.))
}
pub fn error(d: &Dialog) -> Div {
    div().when(!d.error.is_empty(), |r| {
        r.px(px(23.))
            .py(px(5.))
            .whitespace_normal()
            .text_color(rgb(0xe34853))
            .child(d.error.clone())
    })
}
