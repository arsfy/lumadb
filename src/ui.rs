use super::*;
use explorer::{ConnectionItem, TableItem, TableKind};
use std::sync::LazyLock;

pub(super) const FONT_SIZE: f32 = 12.;
const TOOLBAR_HEIGHT: f32 = 42.;
const TAB_HEIGHT: f32 = 32.;
pub(super) const ACTION_BAR_HEIGHT: f32 = 40.;

#[derive(Clone, Copy)]
pub(super) struct Theme {
    pub dark: bool,
    pub bg: Rgba,
    pub bar: Rgba,
    pub strip: Rgba,
    pub side: Rgba,
    pub head: Rgba,
    pub line: Rgba,
    pub grid: Rgba,
    pub ink: Rgba,
    pub dim: Rgba,
    pub blue: Rgba,
    pub selected: Rgba,
    pub alt: Rgba,
    pub hover: Rgba,
    pub input: Rgba,
    pub green: Rgba,
}
impl Theme {
    pub fn new(dark: bool) -> Self {
        let c = |d, l| rgb(if dark { d } else { l });
        Self {
            dark,
            bg: c(0x1d2028, 0xffffff),
            bar: c(0x292d37, 0xf8f9fb),
            strip: c(0x22252e, 0xedeff3),
            side: c(0x262a38, 0xeff1f8),
            head: c(0x262a34, 0xf4f5f8),
            line: c(0x3b3e48, 0xdadce3),
            grid: c(0x343844, 0xe6e8ee),
            ink: c(0xe2e6ef, 0x282c35),
            dim: c(0xa7aebf, 0x636975),
            blue: c(0x69adff, 0x1176ed),
            selected: c(0x23487a, 0xcddffb),
            alt: c(0x21252e, 0xfafbfd),
            hover: c(0x353a46, 0xe4eaf3),
            input: c(0x1f222e, 0xffffff),
            green: c(0x31d198, 0x179764),
        }
    }
}

struct SidebarPreview {
    theme: Theme,
    label: String,
    scroll: ScrollHandle,
    frame_pending: bool,
}

impl SidebarPreview {
    fn velocity(&self, w: &Window) -> f32 {
        let bounds = self.scroll.bounds();
        let mouse = w.mouse_position();
        if !bounds.contains(&mouse) {
            return 0.;
        }
        let edge = (f32::from(bounds.size.height) / 3.).min(48.);
        let top = f32::from(mouse.y - bounds.top());
        let bottom = f32::from(bounds.bottom() - mouse.y);
        let distance = top.min(bottom);
        if distance >= edge {
            return 0.;
        }
        let speed = 80. + 720. * (1. - distance / edge).powi(2);
        let y = self.scroll.offset().y;
        if top < bottom && y < px(0.) {
            speed
        } else if bottom < top && y > -self.scroll.max_offset().y {
            -speed
        } else {
            0.
        }
    }

    // The preview lives for one drag. Keep scrolling under a stationary pointer,
    // without queuing a new scroll step for every mouse move.
    fn scroll_at_edge(&mut self, w: &Window, cx: &mut Context<Self>) {
        if self.frame_pending || self.velocity(w) == 0. {
            return;
        }
        self.frame_pending = true;
        let start = cx.background_executor().now();
        let preview = cx.weak_entity();
        w.on_next_frame(move |w, cx| {
            if !cx.has_active_drag() {
                return;
            }
            let _ = preview.update(cx, |s, cx| {
                s.frame_pending = false;
                let speed = s.velocity(w);
                if speed == 0. {
                    return;
                }
                let seconds = (cx.background_executor().now() - start)
                    .as_secs_f32()
                    .min(0.05);
                let offset = s.scroll.offset();
                let y = (offset.y + px(speed * seconds)).clamp(-s.scroll.max_offset().y, px(0.));
                s.scroll.set_offset(point(offset.x, y));
                w.refresh();
            });
        });
    }
}

impl Render for SidebarPreview {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scroll_at_edge(w, cx);
        let p = self.theme;
        row()
            .px(px(10.))
            .h(px(26.))
            .rounded(px(6.))
            .bg(p.selected)
            .text_color(p.ink)
            .text_size(px(12.))
            .shadow_md()
            .child(self.label.clone())
    }
}

fn sidebar_drag<T: 'static>(
    el: Stateful<Div>,
    item: T,
    label: String,
    theme: Theme,
    cx: &Cx,
) -> Stateful<Div> {
    let workspace = cx.weak_entity();
    el.on_drag(item, move |_, _, _, cx| {
        let scroll = workspace
            .read_with(cx, |s, _| s.sidebar_scroll.clone())
            .unwrap_or_default();
        cx.new(|_| SidebarPreview {
            theme,
            label: label.clone(),
            scroll,
            frame_pending: false,
        })
    })
}

fn insertion_line(style: StyleRefinement, p: Theme, after: bool) -> StyleRefinement {
    style.bg(p.hover).shadow(vec![BoxShadow {
        inset: true,
        color: p.blue.into(),
        offset: point(px(0.), px(if after { -2. } else { 2. })),
        blur_radius: px(0.),
        spread_radius: px(0.),
    }])
}

fn expand_group_on_hover(
    key: &str,
    workspace: &WeakEntity<Workspace>,
    w: &mut Window,
    cx: &mut App,
) {
    // Only a continuously hovered drop target keeps this timer alive.
    w.use_keyed_state(key.to_owned(), cx, |_, cx| {
        let key = key.to_owned();
        let workspace = workspace.clone();
        cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(500))
                .await;
            let _ = workspace.update(cx, |s, cx| {
                if cx.has_active_drag() && s.settings.collapsed_groups.remove(&key) {
                    s.persist_group_state(cx);
                    cx.notify();
                }
            });
        })
    });
}

#[derive(Clone)]
struct SidebarDrop {
    midpoint: Option<std::rc::Rc<std::cell::Cell<Pixels>>>,
    collapsed_group: Option<(String, WeakEntity<Workspace>)>,
}

impl SidebarDrop {
    fn track(
        el: Stateful<Div>,
        measure: bool,
        collapsed: Option<String>,
        cx: &Cx,
    ) -> (Stateful<Div>, Self) {
        let midpoint = (measure && cx.has_active_drag())
            .then(|| std::rc::Rc::new(std::cell::Cell::new(px(0.))));
        let el = el.when_some(midpoint.clone(), |d, center| {
            d.child(
                canvas(move |b, _, _| center.set(b.center().y), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
        });
        (
            el,
            Self {
                midpoint,
                collapsed_group: collapsed.map(|key| (key, cx.weak_entity())),
            },
        )
    }

    // Use the same midpoint for the insertion line and the actual drop.
    // Near the center keep the direction of travel to avoid a flickering line.
    fn after(&self, from: usize, to: usize, w: &Window) -> bool {
        if let Some(center) = &self.midpoint {
            let dy = w.mouse_position().y - center.get();
            if dy.abs() > px(2.) {
                return dy > px(0.);
            }
        }
        from < to
    }

    fn hover(
        &self,
        style: StyleRefinement,
        p: Theme,
        w: &mut Window,
        cx: &mut App,
    ) -> StyleRefinement {
        if let Some((key, workspace)) = &self.collapsed_group {
            expand_group_on_hover(key, workspace, w, cx);
        }
        style.bg(p.selected).opacity(1.)
    }
}

fn table_drag(
    el: Stateful<Div>,
    item: TableItem,
    collapsed_group: Option<String>,
    p: Theme,
    cx: &Cx,
) -> Stateful<Div> {
    use std::rc::Rc;
    let item = Rc::new(item);
    let el = if item.kind == TableKind::Root {
        el
    } else {
        sidebar_drag(el, item.clone(), item.name.clone(), p, cx)
    };
    let (el, drop) = SidebarDrop::track(el, item.kind == TableKind::Table, collapsed_group, cx);
    let hint = drop.clone();
    let dest = item.clone();
    el.drag_over::<Rc<TableItem>>(move |style, source, w, cx| {
        if !source.can_drop_on(&dest) {
            style
        } else if source.kind == dest.kind {
            insertion_line(style, p, hint.after(source.row, dest.row, w))
        } else {
            hint.hover(style, p, w, cx)
        }
    })
    .on_drop(cx.listener(move |s, source: &Rc<TableItem>, w, cx| {
        s.drop_table_item(source, &item, drop.after(source.row, item.row, w), cx)
    }))
}

fn connection_root<E: InteractiveElement>(el: E, p: Theme, cx: &Cx) -> E {
    el.drag_over::<ConnectionItem>(move |style, source, _, _| match source {
        ConnectionItem::Group(_) => style,
        ConnectionItem::Profile { .. } => style.bg(p.selected).opacity(1.),
    })
    .on_drop(
        cx.listener(move |s, item: &ConnectionItem, _, cx| {
            s.drop_connection(*item, None, false, cx)
        }),
    )
}

fn connection_drag(
    el: Stateful<Div>,
    item: ConnectionItem,
    name: &str,
    collapsed_group: Option<String>,
    p: Theme,
    cx: &Cx,
) -> Stateful<Div> {
    use ConnectionItem::{Group, Profile};
    let el = sidebar_drag(el, item, name.to_owned(), p, cx);
    let (el, drop) = SidebarDrop::track(el, true, collapsed_group, cx);
    let hint = drop.clone();
    el.drag_over::<ConnectionItem>(move |style, source, w, cx| match (*source, item) {
        (a, b) if a == b => style,
        (Profile { .. }, Group(_)) => hint.hover(style, p, w, cx),
        (Group(_), Profile { .. }) => style,
        _ => insertion_line(style, p, hint.after(source.row(), item.row(), w)),
    })
    .on_drop(cx.listener(move |s, source: &ConnectionItem, w, cx| {
        s.drop_connection(
            *source,
            Some(item),
            drop.after(source.row(), item.row(), w),
            cx,
        )
    }))
}

struct Tooltip(Theme, SharedString);

pub(super) fn tip(
    p: Theme,
    label: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let label = label.into();
    move |_, cx| cx.new(|_| Tooltip(p, label.clone())).into()
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.0;
        let label = self.1.clone();
        div()
            .debug_selector(move || format!("tooltip-{label}"))
            .px(px(8.))
            .py(px(4.))
            .rounded(px(5.))
            .border_1()
            .border_color(p.line)
            .bg(p.bar)
            .text_color(p.ink)
            .text_size(px(FONT_SIZE))
            .shadow_md()
            .child(self.1.clone())
    }
}

pub(super) fn row() -> Div {
    div().flex().flex_row().items_center()
}
pub(super) fn col() -> Div {
    div().flex().flex_col().min_h_0().min_w_0()
}
pub(super) fn gap() -> Div {
    div().flex_1().min_w_0()
}
pub(super) fn dot(c: Rgba, n: f32) -> Div {
    div().flex_none().size(px(n)).rounded_full().bg(c)
}
static ICONS: LazyLock<HashMap<String, String>> =
    LazyLock::new(|| serde_json::from_str(include_str!("../assets/icons.json")).unwrap());

// GPUI's svg() paints a single color through an alpha mask. Keep the provider
// artwork as full-color vector images so strokes, gradients and cutouts survive.
pub(super) struct ProviderLogos {
    images: HashMap<&'static str, [Arc<RenderImage>; 2]>,
    pub app: Arc<RenderImage>,
}
impl ProviderLogos {
    pub fn new(cx: &App) -> Self {
        let renderer = cx.svg_renderer();
        let images = PROVIDERS
            .iter()
            .map(|&(kind, _, _)| {
                let source = &ICONS[&kind.to_lowercase()];
                let render = |s: &str| {
                    renderer
                        .render_single_frame(s.as_bytes(), 0.25)
                        .expect("valid bundled provider SVG")
                };
                let light = render(source);
                // Lift the darker brand colors on the charcoal sidebar.
                let dark = match kind {
                    "MySQL" => render(&source.replace("#00546b", "#25afd5")),
                    "PostgreSQL" => render(&source.replace("#336791", "#4281b3")),
                    "SQLite" => render(
                        &source
                            .replace("#003956", "#165978")
                            .replace("#0f7fcc", "#139eff"),
                    ),
                    _ => light.clone(),
                };
                (kind, [light, dark])
            })
            .collect();
        let app = renderer
            .render_single_frame(include_bytes!("../assets/lumadb.svg"), 0.125)
            .expect("valid application icon");
        Self { images, app }
    }
}
impl Workspace {
    pub(super) fn logo(&self, kind: &str, n: f32, online: bool) -> AnyElement {
        let Some(images) = self.logos.images.get(kind) else {
            return icon("database", n, self.theme.dim).into_any_element();
        };
        img(images[usize::from(self.theme.dark)].clone())
            .size(px(n))
            .flex_none()
            .object_fit(ObjectFit::Contain)
            .grayscale(!online)
            .when(!online, |d| {
                d.opacity(if self.theme.dark { 0.72 } else { 0.68 })
            })
            .into_any_element()
    }
}
pub(super) fn icon(name: &str, n: f32, c: Rgba) -> Svg {
    svg()
        .data(ICONS.get(name).unwrap_or(&ICONS["database"]).as_bytes())
        .size(px(n))
        .flex_none()
        .text_color(c)
}
// The scene rotates this sprite without re-rendering the workspace or its grid.
pub(super) fn spinner(p: Theme) -> Svg {
    icon("loader", 14., p.blue)
        .debug_selector(|| "busy-indicator".into())
        .with_timed_transformation(
            TimedTransformation::rotation(
                std::time::Duration::from_millis(900),
                Transformation::default(),
            )
            .with_max_fps(60.),
        )
}

pub(super) fn tab(p: Theme, id: impl Into<ElementId>, selected: bool) -> Stateful<Div> {
    row()
        .id(id)
        .relative()
        .flex_none()
        .h_full()
        .px(px(9.))
        .gap(px(6.))
        .text_color(if selected { p.blue } else { p.dim })
        .hover(move |s| s.bg(p.hover))
        // The indicator must never participate in layout or move the label.
        .when(selected, |r| {
            r.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(2.))
                    .bg(p.blue),
            )
        })
}

pub(super) fn segment(p: Theme, label: &'static str, active: bool) -> Stateful<Div> {
    row()
        .id(label)
        .flex_none()
        .justify_center()
        .rounded(px(6.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if active { p.blue } else { p.dim })
        .when(active, |r| r.bg(p.bg).shadow_sm())
        .hover(move |s| {
            if active {
                s
            } else {
                s.text_color(p.blue).bg(p.selected)
            }
        })
}

pub(super) fn vline(p: Theme) -> Div {
    div().w(px(1.)).mx(px(5.)).h(px(14.)).bg(p.line).flex_none()
}
pub(super) fn hit<E: InteractiveElement + Styled + ParentElement>(d: E, a: Action, cx: &Cx) -> E {
    if matches!(
        a,
        Transaction
            | RunMenu
            | PickProfile
            | PickDb
            | PickSchema
            | SortMenu
            | Columns
            | PageMenu
            | FilterMenu
            | OperatorMenu
            | CellChoices
            | HistoryStatusMenu
            | HistoryClearMenu
            | Panel(
                dialogs::Cmd::Options(..)
                    | dialogs::Cmd::FontMenu
                    | dialogs::Cmd::Density
                    | dialogs::Cmd::AiModels(_)
            )
            | SchemaEdit(design::Cmd::Choose(..) | design::Cmd::PairMenu(..))
    ) {
        let bounds = std::rc::Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
        let anchor = bounds.clone();
        // Measure the entire trigger, including its padding, without changing its layout.
        return d
            .cursor_pointer()
            .child(
                canvas(move |b, _, _| anchor.set(b), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, _, w, cx| {
                    cx.stop_propagation();
                    if matches!(a, SchemaEdit(_)) {
                        s.focus.focus(w, cx);
                    }
                    s.open_dropdown(a.clone(), bounds.get(), w, cx);
                }),
            );
    }
    d.cursor_pointer().on_mouse_down(
        MouseButton::Left,
        cx.listener(move |s, _, w, cx| {
            cx.stop_propagation();
            s.action(a.clone(), w, cx)
        }),
    )
}
use menu::{TargetMenu, context};
pub(super) const REFRESH_KEY: &str = if cfg!(target_os = "macos") {
    "⌘ R"
} else {
    "Ctrl+R"
};

// GPUI only subscribes identified elements to hover transitions. A call site
// identifies a single button. Repeated buttons supply their item ID via .id().
#[track_caller]
pub(super) fn icon_btn(
    p: Theme,
    name: &str,
    hint: &'static str,
    action: Action,
    cx: &Cx,
) -> Stateful<Div> {
    let hint = if name == "refresh-cw" {
        SharedString::from(format!("{hint}  {REFRESH_KEY}"))
    } else {
        hint.into()
    };
    btn(p, name, "", action, cx).tooltip(tip(p, hint))
}

#[track_caller]
pub(super) fn btn(p: Theme, name: &str, label: &str, a: Action, cx: &Cx) -> Stateful<Div> {
    toggle_btn(p, name, label, a, false, cx)
}
#[track_caller]
pub(super) fn toggle_btn(
    p: Theme,
    name: &str,
    label: &str,
    a: Action,
    selected: bool,
    cx: &Cx,
) -> Stateful<Div> {
    let text = !label.is_empty();
    let inactive = matches!(a, Noop);
    let d = row()
        .id(std::panic::Location::caller())
        .flex_none()
        .h(px(25.))
        .rounded(px(5.))
        .gap(px(5.))
        .px(px(if text { 7. } else { 5. }))
        .when(!name.is_empty(), |d| {
            d.child(icon(name, 14., if text { p.ink } else { p.dim }))
        })
        .when(text, |d| d.child(label.to_owned()));
    if inactive {
        d.opacity(0.42)
    } else {
        let hover = if selected {
            p.selected.blend(p.blue.opacity(0.14))
        } else {
            p.hover
        };
        hit(
            d.when(selected, |d| d.bg(p.selected))
                .hover(|s| s.bg(hover)),
            a,
            cx,
        )
    }
}
#[track_caller]
pub(super) fn primary(label: &str, a: Action, cx: &Cx) -> Stateful<Div> {
    submit_button(label, a, false, cx)
}
#[track_caller]
pub(super) fn submit_button(label: &str, a: Action, danger: bool, cx: &Cx) -> Stateful<Div> {
    hit(
        row()
            .id(std::panic::Location::caller())
            .flex_none()
            .justify_center()
            .px(px(12.))
            .h(px(27.))
            .rounded(px(6.))
            .bg(rgb(if danger { 0xe33643 } else { 0x197ef4 }))
            .hover(move |d| d.bg(rgb(if danger { 0xc82b39 } else { 0x0869d8 })))
            .text_color(rgb(0xffffff))
            .font_weight(FontWeight::MEDIUM)
            .child(label.to_owned()),
        a,
        cx,
    )
}
pub(super) fn field_box(p: Theme, input: &Input) -> Div {
    div()
        .h(px(28.))
        .min_w_0()
        .flex_1()
        .px(px(9.))
        .bg(p.input)
        .border_1()
        .border_color(p.line)
        .rounded(px(6.))
        .child(input.clone())
}
pub(super) fn checkbox(p: Theme, checked: bool, disabled: bool) -> Div {
    row()
        .justify_center()
        .size(px(14.))
        .rounded(px(4.))
        .border_1()
        .border_color(if checked && !disabled { p.blue } else { p.dim })
        .when(checked, |r| {
            r.bg(if disabled { p.hover } else { rgb(0x1485ff) })
                .child(icon(
                    "check",
                    13.,
                    if disabled { p.dim } else { rgb(0xffffff) },
                ))
        })
}
pub(super) fn sql_code(p: Theme, sql: &str, size: f32) -> Div {
    let base = TextRun {
        len: 0,
        font: font("Menlo"),
        color: p.ink.into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let mut highlight = input::highlighter(sql, &base, p.dark);
    let mut start = 0;
    col()
        .flex_none()
        .text_size(px(size))
        .line_height(px(size * 1.6))
        .children(sql.split('\n').map(|line| {
            let runs = highlight(start..start + line.len());
            start += line.len() + 1;
            div()
                .flex_none()
                .min_h(px(size * 1.6))
                .child(StyledText::new(line.to_owned()).with_runs(runs))
        }))
}
fn drag_area() -> Div {
    gap().h_full().on_mouse_down(MouseButton::Left, |e, w, _| {
        if e.click_count == 2 {
            w.zoom_window()
        } else {
            w.start_window_move()
        }
    })
}

impl Workspace {
    fn toolbar(&self, width: f32, cx: &Cx) -> Div {
        let p = self.theme;
        let tool = |id: &'static str, glyph, action, hint| {
            icon_btn(p, glyph, hint, action, cx)
                .id(id)
                .debug_selector(move || id.into())
        };
        let command = |id: &'static str, glyph, name: &'static str, action| {
            if width < 760. {
                tool(id, glyph, action, name)
            } else {
                btn(p, glyph, name, action, cx)
                    .id(id)
                    .debug_selector(move || id.into())
            }
        };
        let mac = cfg!(target_os = "macos");
        row()
            .h(px(TOOLBAR_HEIGHT))
            .bg(p.bar)
            .border_b_1()
            .border_color(p.line)
            .px(px(12.))
            .flex_none()
            .gap(px(3.))
            .when(!self.sidebar, |d| {
                d.when(cfg!(target_os = "macos"), |d| d.pl(px(86.)))
                    .child(tool("show-sidebar", "panel-left", Sidebar, "Show sidebar"))
            })
            .child(command(
                "new-query-button",
                "square-pen",
                "New Query",
                NewQuery,
            ))
            .child(command(
                "new-table-button",
                "table-2",
                "New Table",
                NewTable,
            ))
            .child(vline(p))
            .child(command(
                "import-button",
                "arrow-down-to-line",
                "Import",
                Import,
            ))
            .child(command(
                "export-button",
                "arrow-up-from-line",
                "Export",
                Export,
            ))
            .child(drag_area())
            .when(self.updates.has_offer(), |r| {
                r.child(
                    tool(
                        "software-update",
                        "download",
                        Software(updates::Cmd::Show),
                        "Software update",
                    )
                    .text_color(p.blue),
                )
            })
            .child(tool(
                "quick-open",
                "search",
                QuickOpen,
                if mac {
                    "Quick Open  ⌘P"
                } else {
                    "Quick Open  Ctrl+P"
                },
            ))
            .child(tool(
                "toggle-theme",
                if p.dark { "sun" } else { "moon" },
                ToggleTheme,
                if p.dark {
                    "Switch to Light Mode"
                } else {
                    "Switch to Dark Mode"
                },
            ))
            .child(tool(
                "query-history",
                "rotate-ccw-clock",
                History,
                if mac {
                    "Query History  ⇧⌘H"
                } else {
                    "Query History  Ctrl+Shift+H"
                },
            ))
            .child(tool(
                "settings",
                "settings",
                Preferences,
                if mac {
                    "Settings  ⌘,"
                } else {
                    "Settings  Ctrl+,"
                },
            ))
    }
    fn welcome(&self, cx: &Cx) -> Div {
        let p = self.theme;
        let has_profile = self
            .settings
            .profiles
            .get(self.tab().target.profile)
            .is_some();
        let modifier = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl"
        };
        let shortcut = |symbol, label: &'static str, action, key: Option<&'static str>| {
            hit(
                row()
                    .id(label)
                    .debug_selector(|| format!("welcome-{label}"))
                    .h(px(34.))
                    .rounded(px(7.))
                    .px(px(12.))
                    .gap(px(10.))
                    .hover(move |s| s.bg(p.hover))
                    .child(icon(symbol, 15., p.dim))
                    .child(label)
                    .child(gap())
                    .when_some(key, |r, key| {
                        r.child(
                            row()
                                .gap(px(3.))
                                .text_color(p.dim)
                                .text_size(px(11.))
                                .children([modifier, key].map(|k| {
                                    row()
                                        .min_w(px(19.))
                                        .h(px(18.))
                                        .px(px(4.))
                                        .justify_center()
                                        .bg(p.head)
                                        .border_1()
                                        .border_color(p.grid)
                                        .rounded(px(4.))
                                        .child(k)
                                })),
                        )
                    }),
                action,
                cx,
            )
        };
        let actions = col()
            .gap(px(2.))
            .when(!has_profile, |d| {
                d.child(
                    primary("New Connection", NewConnection, cx)
                        .debug_selector(|| "welcome-primary".into())
                        .h(px(34.))
                        .mb(px(8.))
                        .rounded(px(8.)),
                )
            })
            .child(shortcut(
                "square-terminal",
                "New Query",
                NewQuery,
                Some("T"),
            ))
            .when(self.session().is_some(), |d| {
                d.child(shortcut("table-2", "New Table", NewTable, None))
            })
            .when(has_profile, |d| {
                d.child(shortcut("plus", "New Connection", NewConnection, None))
            })
            .child(shortcut("settings", "Preferences", Preferences, Some(",")));

        col()
            .debug_selector(|| "empty-workspace".into())
            .flex_1()
            .items_center()
            .justify_center()
            .pb(px(32.))
            .child(
                col()
                    .w(px(332.))
                    .max_w_full()
                    .child(
                        row().justify_center().mb(px(20.)).child(
                            div()
                                .text_size(px(23.))
                                .line_height(px(30.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("LumaDB"),
                        ),
                    )
                    .child(actions),
            )
    }
    fn tabs(&self, cx: &Cx) -> Div {
        let p = self.theme;
        let mut strip = row()
            .h(px(TAB_HEIGHT))
            .bg(p.strip)
            .border_b_1()
            .border_color(p.line)
            .flex_none()
            .id("tabs")
            .overflow_x_scroll()
            .track_scroll(&self.tab_scroll);
        for (i, t) in self.tabs.iter().enumerate() {
            let current = i == self.active;
            let table = t.table.is_some();
            let name = if table {
                "table-2"
            } else if t.history {
                "rotate-ccw-clock"
            } else {
                "square-terminal"
            };
            let tab = tab(p, ("workspace-tab", t.id), current)
                .group("workspace-tab")
                .pl(px(12.))
                .pr(px(5.))
                .min_w(px(112.))
                .max_w(px(244.))
                .overflow_hidden()
                .border_r_1()
                .border_color(p.line)
                .when(current, |d| d.bg(p.bar))
                .when(
                    self.menu.as_ref().and_then(|m| m.target) == Some(TargetMenu::Tab(i)),
                    |d| d.bg(p.selected),
                )
                .child(if self.row_write().is_some_and(|(id, _)| id == t.id) {
                    spinner(p).debug_selector(|| format!("writing-tab-{i}"))
                } else if self.queries.contains_key(&t.id) {
                    spinner(p).debug_selector(|| format!("running-tab-{i}"))
                } else {
                    icon(name, 14., if current { p.blue } else { p.dim })
                })
                .child(
                    div().truncate().child(
                        t.designer
                            .as_ref()
                            .map_or_else(|| t.title.clone(), |d| d.title(cx)),
                    ),
                )
                .when(t.designer.as_ref().is_some_and(|d| d.dirty(cx)), |d| {
                    d.child(dot(p.blue, 6.))
                })
                .when(table || t.history, |d| {
                    d.child(
                        div()
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(p.dim)
                            .child(if t.target.schema.is_empty() {
                                format!("/  {}", t.target.db)
                            } else {
                                format!("/  {}.{}", t.target.db, t.target.schema)
                            }),
                    )
                })
                .when(self.tab_in_transaction(t), |d| {
                    d.child(dot(rgb(0xf7b94c), 6.))
                })
                .child(gap())
                .child(hit(
                    row()
                        .id("tab-close")
                        .tooltip(tip(p, "Close tab"))
                        .debug_selector(|| format!("close-tab-{i}"))
                        .flex_none()
                        .size(px(17.))
                        .justify_center()
                        .rounded(px(4.))
                        .hover(move |s| s.bg(p.line))
                        .child(
                            icon("x", 12., if current { p.dim } else { p.strip })
                                .when(!current, |d| {
                                    d.group_hover("workspace-tab", move |s| s.text_color(p.dim))
                                }),
                        ),
                    Close(i),
                    cx,
                ));
            strip = strip.child(context(
                hit(tab.debug_selector(|| format!("tab-{i}")), Switch(i), cx),
                TargetMenu::Tab(i),
                cx,
            ));
        }
        div().w_full().flex_none().child(
            strip.child(
                icon_btn(p, "plus", "New query tab", NewQuery, cx)
                    .mx(px(4.))
                    .debug_selector(|| "new-query-tab".into()),
            ),
        )
    }
    fn querybar(&self, width: f32, cx: &Cx) -> Div {
        let p = self.theme;
        let assistant = self.tab().assistant.as_ref();
        let run_radius = px(5.);
        let mac = cfg!(target_os = "macos");
        let profile = self.profile();
        let t = &self.tab().target;
        let compact = width < 980. || profile.kind == "PostgreSQL" && width < 1100.;
        let label = |s: &'static str| if compact { "" } else { s };
        let pick = |id: &'static str, glyph: AnyElement, title: &str, value: &str, a| {
            hit(
                row()
                    .id(id)
                    .debug_selector(|| id.into())
                    .px(px(7.))
                    .h(px(32.))
                    .gap(px(7.))
                    .rounded(px(6.))
                    .hover(move |s| s.bg(p.hover))
                    .child(glyph)
                    .child(
                        col()
                            .max_w(px(if compact { 85. } else { 122. }))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .line_height(px(14.))
                                    .text_color(p.dim)
                                    .child(title.to_owned()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .line_height(px(16.))
                                    .child(value.to_owned()),
                            ),
                    )
                    .child(icon("chevron-down", 12., p.dim)),
                a,
                cx,
            )
        };
        row()
            .h(px(ACTION_BAR_HEIGHT))
            .flex_none()
            .px(px(14.))
            .bg(p.bar)
            .border_b_1()
            .border_color(p.line)
            .overflow_hidden()
            .child(
                row()
                    .h(px(25.))
                    .rounded(run_radius)
                    .bg(rgb(0x197ef4))
                    .text_color(rgb(0xffffff))
                    .overflow_hidden()
                    .child(hit(
                        row()
                            .id("run-query")
                            .debug_selector(|| "run-query".into())
                            .tooltip(tip(
                                p,
                                if mac {
                                    "Run query  ⌘Enter"
                                } else {
                                    "Run query  Ctrl+Enter"
                                },
                            ))
                            .rounded_l(run_radius)
                            .h_full()
                            .px(px(12.))
                            .gap(px(6.))
                            .hover(|s| s.bg(rgb(0x136ee2)))
                            .child(icon("play", 12., rgb(0xffffff)))
                            .child("Run"),
                        Run,
                        cx,
                    ))
                    .child(hit(
                        row()
                            .id("run-menu")
                            .debug_selector(|| "run-menu".into())
                            .tooltip(tip(p, "Run options"))
                            .rounded_r(run_radius)
                            .hover(|s| s.bg(rgb(0x136ee2)))
                            .h_full()
                            .px(px(6.))
                            .border_l_1()
                            .border_color(rgba(0xffffff55))
                            .child(icon("chevron-down", 13., rgb(0xffffff))),
                        RunMenu,
                        cx,
                    )),
            )
            .child(
                btn(
                    p,
                    "square",
                    "",
                    if self.queries.contains_key(&self.tab().id)
                        || self.busy.is_some() && self.row_write().is_none()
                    {
                        Stop
                    } else {
                        Noop
                    },
                    cx,
                )
                .debug_selector(|| "stop-query".into())
                .tooltip(tip(p, "Stop query"))
                .ml(px(9.))
                .mr(px(4.)),
            )
            .child(vline(p).debug_selector(|| "stop-divider".into()))
            .child(
                btn(p, "save", label("Save"), Save, cx)
                    .debug_selector(|| "query-save".into())
                    .tooltip(tip(
                        p,
                        if mac {
                            "Save query  ⌘S"
                        } else {
                            "Save query  Ctrl+S"
                        },
                    )),
            )
            .child(
                btn(p, "text-align-start", label("Format"), Format, cx)
                    .debug_selector(|| "query-format".into())
                    .tooltip(tip(p, "Format SQL")),
            )
            .child(
                btn(p, "workflow", label("Explain"), Explain, cx)
                    .debug_selector(|| "query-explain".into())
                    .tooltip(tip(p, "Show query execution plan")),
            )
            .child(
                toggle_btn(
                    p,
                    "search",
                    "",
                    SqlEdit(editor::Cmd::Find(false)),
                    self.tab().find.is_some(),
                    cx,
                )
                .debug_selector(|| "sql-find".into())
                .tooltip(tip(
                    p,
                    if mac {
                        "Find in SQL  ⌘F"
                    } else {
                        "Find in SQL  Ctrl+F"
                    },
                )),
            )
            .child(
                icon_btn(
                    p,
                    "file-braces",
                    "SQL snippets",
                    SqlEdit(editor::Cmd::Snippets),
                    cx,
                )
                .debug_selector(|| "sql-snippets".into()),
            )
            .child(
                toggle_btn(
                    p,
                    "zap",
                    "AI",
                    AskAi(if assistant.is_some_and(|a| a.compact) {
                        ai::query::Cmd::FollowUp
                    } else {
                        ai::query::Cmd::Toggle
                    }),
                    assistant.is_some_and(|a| !a.compact),
                    cx,
                )
                .debug_selector(|| "query-ai".into())
                .tooltip(tip(p, "SQL Assistant")),
            )
            .child(vline(p))
            .child(self.transaction(compact, cx))
            .child(gap())
            .child(pick(
                "query-profile",
                self.logo(&profile.kind, 17., profile.online),
                &profile.kind,
                &profile.name,
                PickProfile,
            ))
            .child(vline(p))
            .child(pick(
                "query-database",
                icon("database", 16., p.blue).into_any_element(),
                "Database",
                &t.db,
                PickDb,
            ))
            .when(profile.kind == "PostgreSQL", |d| {
                d.child(pick(
                    "query-schema",
                    icon("layers", 16., p.blue).into_any_element(),
                    "Schema",
                    t.schema_name(profile),
                    PickSchema,
                ))
            })
    }
    pub(super) fn transaction(&self, compact: bool, cx: &Cx) -> Stateful<Div> {
        let tx = self.tab_in_transaction(self.tab());
        let p = self.theme;
        btn(
            self.theme,
            "git-branch",
            if compact {
                ""
            } else if tx {
                "In Transaction"
            } else {
                "Transaction"
            },
            Transaction,
            cx,
        )
        .debug_selector(|| "transaction-trigger".into())
        .tooltip(tip(
            p,
            if tx {
                "Commit or roll back transaction"
            } else {
                "Transaction options"
            },
        ))
        .when(tx, |d| d.text_color(rgb(0xf7b64c)))
        .child(icon("chevron-down", 12., self.theme.dim))
    }
    fn tree_node(
        &self,
        id: impl Into<ElementId>,
        depth: usize,
        name: &str,
        glyph: impl IntoElement,
        expand: Option<bool>,
        selected: bool,
    ) -> Stateful<Div> {
        let p = self.theme;
        // GPUI tracks hover transitions on identified elements, even inside a scroll view.
        row()
            .id(id)
            .h(px(if depth == 0 { 29. } else { 26. }))
            .flex_none()
            .px(px(10.))
            .pl(px(4. + depth as f32 * 15.))
            .gap(px(5.))
            .rounded(px(6.))
            .when(selected, |d| d.bg(p.selected))
            .hover(|s| if selected { s } else { s.bg(p.hover) })
            .cursor_pointer()
            .when_else(
                expand.is_some(),
                |d| {
                    d.child(icon(
                        if expand == Some(true) {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        13.,
                        p.dim,
                    ))
                },
                |d| d.child(div().w(px(13.))),
            )
            .child(glyph)
            .child(div().flex_1().truncate().child(name.to_owned()))
    }
    fn tree_objects(&self, t: Target, depth: usize, filter: &str, cx: &Cx) -> Div {
        use explorer::Node;
        let p = self.theme;
        let Some(session) = self.sessions.get(&t) else {
            return div();
        };
        let k = t.key();
        let search = !filter.is_empty();
        let mut list = col()
            .flex_none()
            .debug_selector(|| format!("objects-{}-{}-{}", t.profile, t.db, t.schema));
        let saved: Vec<_> = self
            .settings
            .saved
            .get(&k)
            .map(|v| v.keys().cloned().collect())
            .unwrap_or_default();
        for (category, items, sym, color) in [
            ("Tables", &session.schema.tables, "table-2", p.blue),
            ("Views", &session.schema.views, "eye", rgb(0xca90ff)),
            (
                "Indexes",
                &session.schema.indexes,
                "key-round",
                rgb(0xf1ae28),
            ),
            ("Queries", &saved, "square-terminal", rgb(0x929ffc)),
        ] {
            let key = format!("{k}{category}");
            let show = self.opened.contains(&key) || search;
            let names: Vec<_> = items
                .iter()
                .filter(|n| n.to_lowercase().contains(filter))
                .collect();
            if names.is_empty() && search {
                continue;
            }
            let d = self
                .tree_node(
                    key.clone(),
                    depth,
                    category,
                    icon(if show { "folder-open" } else { "folder" }, 15., color),
                    Some(show),
                    false,
                )
                .debug_selector(|| format!("folder-{category}"))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(p.dim)
                        .child(names.len().to_string()),
                );
            let table_item = |kind, name: &str, row| TableItem {
                target: t.clone(),
                kind,
                name: name.to_owned(),
                row,
            };
            let d = hit(d, Toggle(key), cx).when(category == "Tables", |d| {
                table_drag(d, table_item(TableKind::Root, category, 0), None, p, cx)
            });
            list = list.child(self.node_context(d, Node::Folder(t.clone(), category), cx));
            if !show {
                continue;
            }
            let groups = if category == "Tables" {
                self.group_tables(&t, filter)
            } else {
                vec![("", names)]
            };
            let mut table_row = 0;
            for (group_row, (group, names)) in groups.into_iter().enumerate() {
                if !group.is_empty() {
                    if search && names.is_empty() {
                        continue;
                    }
                    let key = explorer::group_key(Some(&t), group);
                    let expanded = search || self.group_expanded(&key);
                    let d = self
                        .tree_node(
                            key.clone(),
                            depth + 1,
                            group,
                            icon(if expanded { "folder-open" } else { "folder" }, 15., p.blue),
                            Some(expanded),
                            false,
                        )
                        .debug_selector(|| format!("table-group-{group}"))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(p.dim)
                                .child(names.len().to_string()),
                        );
                    let collapsed = (!expanded).then(|| key.clone());
                    let d =
                        d.on_click(cx.listener(move |s, _, w, cx| {
                            s.action(ToggleGroup(key.clone()), w, cx)
                        }));
                    list = list.child(self.node_context(
                        table_drag(
                            d,
                            table_item(TableKind::Group, group, group_row),
                            collapsed,
                            p,
                            cx,
                        ),
                        Node::Group(Some(t.clone()), group.into()),
                        cx,
                    ));
                    if !expanded {
                        // Keep insertion direction stable if this group opens mid-drag.
                        table_row += names.len();
                        continue;
                    }
                }
                for name in names {
                    let action = match category {
                        "Queries" => TargetQuery(
                            t.clone(),
                            name.clone(),
                            self.settings.saved[&k][name].clone(),
                        ),
                        "Indexes" => Explore(explorer::Cmd::Index(t.clone(), name.clone())),
                        _ => Table(t.clone(), name.clone(), false),
                    };
                    let selected = if self.selection.active() {
                        category == "Tables" && self.chosen(Some(&t), name)
                    } else if category == "Queries" {
                        self.tab().target == t && self.tab().saved_name.as_ref() == Some(name)
                    } else {
                        self.selected_node == format!("{k}{name}")
                    };
                    let d = self
                        .tree_node(
                            format!("{k}{category}:{name}"),
                            depth + 1 + usize::from(!group.is_empty()),
                            name,
                            icon(sym, 15., color),
                            None,
                            selected,
                        )
                        .when(selected, |d| {
                            d.font_weight(FontWeight::MEDIUM).text_color(if p.dark {
                                rgb(0xd7eaff)
                            } else {
                                p.blue
                            })
                        });
                    let d = d.debug_selector(|| format!("node-{category}-{name}"));
                    let d = if category == "Tables" {
                        // Commit selection on click so starting a drag preserves a multi-selection.
                        let target = t.clone();
                        let n = name.clone();
                        let d = d.on_click(cx.listener(move |s, click: &ClickEvent, w, cx| {
                            let ClickEvent::Mouse(mouse) = click else {
                                return;
                            };
                            if s.pick_node(Some(target.clone()), &n, &mouse.down, cx) {
                                return;
                            }
                            if mouse.down.click_count == 2 {
                                s.action(action.clone(), w, cx);
                            } else {
                                s.selected_node = format!("{}{n}", target.key());
                            }
                        }));
                        table_row += 1;
                        table_drag(
                            d,
                            table_item(TableKind::Table, name, table_row),
                            None,
                            p,
                            cx,
                        )
                    } else {
                        d.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |s, _, w, cx| {
                                cx.stop_propagation();
                                s.selection = Default::default();
                                s.action(action.clone(), w, cx);
                            }),
                        )
                    };
                    list = list.child(self.node_context(
                        d,
                        Node::Object(t.clone(), category, name.clone()),
                        cx,
                    ));
                }
            }
        }
        list
    }

    fn tree_branch(&self, row: Stateful<Div>, t: &Target, key: String, cx: &Cx) -> Stateful<Div> {
        let target = t.clone();
        row.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |s, _, w, cx| {
                cx.stop_propagation();
                if s.sessions.contains_key(&target) {
                    if s.tabs.is_empty() {
                        s.idle.target = target.clone();
                    }
                    s.action(Toggle(key.clone()), w, cx);
                } else {
                    s.load_branch(target.clone(), cx);
                }
            }),
        )
    }

    fn tree_database(&self, default: Target, depth: usize, filter: &str, cx: &Cx) -> Div {
        use explorer::Node;
        let p = self.theme;
        let idx = default.profile;
        let db = &default.db;
        let pg = self.settings.profiles[idx].kind == "PostgreSQL";
        let connecting = self.connecting();
        let reconnecting = &self.recovery.connecting;
        let search = !filter.is_empty();
        // The parent stays expanded when a tab switches schemas or recovery only
        // reconnects to a non-default schema.
        let loaded = self.sessions.get_key_value(&default).or_else(|| {
            if !pg {
                return None;
            }
            self.sessions
                .iter()
                .find(|(candidate, _)| candidate.same_database(&default))
        });
        let active = &self.tab().target;
        let target = if active.same_database(&default) && self.sessions.contains_key(active) {
            active
        } else {
            loaded.map_or(&default, |(t, _)| t)
        };
        let key = default.database_key();
        let opened = loaded.is_some() && (self.opened.contains(&key) || search);
        let pending = connecting.is_some_and(|v| v.same_database(&default))
            || reconnecting.keys().any(|v| v.same_database(&default));
        let folder = self
            .tree_node(
                key.clone(),
                depth,
                db,
                if pending && !opened {
                    spinner(p)
                } else {
                    icon("database", 15., rgb(0xf2aa21))
                        .debug_selector(|| format!("db-icon-{idx}-{db}"))
                },
                Some(opened),
                false,
            )
            .debug_selector(|| format!("database-{idx}-{db}"));
        let mut branch = col().flex_none().child(self.node_context(
            self.tree_branch(folder, target, key, cx),
            Node::Database(target.clone()),
            cx,
        ));
        let Some((reference, session)) = loaded.filter(|_| opened) else {
            return branch;
        };
        if !pg {
            return branch.child(self.tree_objects(target.clone(), depth + 1, filter, cx));
        }

        // Keep the configured schema first, then use the server's alphabetical order.
        let names = if session.schemas.is_empty() {
            std::slice::from_ref(&reference.schema)
        } else {
            session.schemas.as_slice()
        };
        let first = names.iter().find(|name| **name == default.schema);
        for name in first
            .into_iter()
            .chain(names.iter().filter(|name| **name != default.schema))
        {
            let t = Target {
                schema: name.clone(),
                ..default.clone()
            };
            let key = t.key();
            let expanded = self.sessions.contains_key(&t) && (search || self.opened.contains(&key));
            let pending = connecting == Some(&t) || reconnecting.contains_key(&t);
            let schema = self
                .tree_node(
                    key.clone(),
                    depth + 1,
                    name,
                    if pending {
                        spinner(p).debug_selector(|| format!("schema-loading-{idx}-{db}-{name}"))
                    } else {
                        icon("layers", 15., p.blue)
                            .debug_selector(|| format!("schema-icon-{idx}-{db}-{name}"))
                    },
                    Some(expanded),
                    false,
                )
                .debug_selector(|| format!("schema-{idx}-{db}-{name}"));
            branch = branch.child(self.node_context(
                self.tree_branch(schema, &t, key, cx),
                Node::Schema(t.clone()),
                cx,
            ));
            if expanded {
                branch = branch.child(self.tree_objects(t, depth + 2, filter, cx));
            }
        }
        branch
    }

    fn sidebar(&self, width: f32, cx: &Cx) -> Div {
        use explorer::Node;
        let p = self.theme;
        let connecting = self.connecting();
        let reconnecting = &self.recovery.connecting;
        let filter = self.search.read(cx).value.to_lowercase();
        let search = !filter.is_empty();
        let mut list = col()
            .flex_1()
            .px(px(10.))
            .id("tree")
            .track_focus(&self.tree_focus)
            .overflow_y_scroll()
            .track_scroll(&self.sidebar_scroll);
        let order = self.sidebar_profiles();
        for (index, group) in std::iter::once("")
            .chain(self.settings.groups.iter().map(String::as_str))
            .enumerate()
        {
            if !group.is_empty() {
                let key = explorer::group_key(None, group);
                let open = self.group_expanded(&key) || search;
                let collapsed = (!open).then(|| key.clone());
                let d = self
                    .tree_node(
                        key.clone(),
                        0,
                        group,
                        icon(if open { "folder-open" } else { "folder" }, 18., p.blue)
                            .debug_selector(|| format!("group-icon-{group}")),
                        Some(open),
                        false,
                    )
                    .debug_selector(|| format!("group-{group}"))
                    .on_click(
                        cx.listener(move |s, _, w, cx| s.action(ToggleGroup(key.clone()), w, cx)),
                    );
                let d =
                    connection_drag(d, ConnectionItem::Group(index - 1), group, collapsed, p, cx);
                list = list.child(self.node_context(d, Node::Group(None, group.into()), cx));
                if !open {
                    continue;
                }
            }
            for (profile_row, &idx) in order.iter().enumerate() {
                let profile = &self.settings.profiles[idx];
                if profile.group != group {
                    continue;
                }
                let depth = usize::from(!group.is_empty());
                let pk = format!("p{idx}");
                let open = profile.online && (self.opened.contains(&pk) || search);
                if search && !profile.online && !profile.name.to_lowercase().contains(&filter) {
                    continue;
                }
                let d = self
                    .tree_node(
                        ("profile", idx),
                        depth,
                        &profile.name,
                        div()
                            .size(px(17.))
                            .flex_none()
                            .debug_selector(|| format!("profile-icon-{idx}"))
                            .child(self.logo(&profile.kind, 17., profile.online))
                            .when(profile.online, |d| {
                                d.child(
                                    dot(rgb(0x21c488), 8.)
                                        .absolute()
                                        .right(px(-2.))
                                        .bottom(px(-2.)),
                                )
                            }),
                        Some(open),
                        self.selected_node == pk && !self.selection.active()
                            || self.chosen(None, &profile.name) && self.selection.active(),
                    )
                    .h(px(29.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(!profile.online, |d| d.text_color(p.dim))
                    .when(
                        !open
                            && (connecting.is_some_and(|t| t.profile == idx)
                                || reconnecting.keys().any(|t| t.profile == idx)),
                        |d| {
                            d.child(
                                spinner(p).debug_selector(|| format!("profile-connecting-{idx}")),
                            )
                        },
                    )
                    .when(profile.ssh.enabled, |d| {
                        d.child(
                            div()
                                .px(px(5.))
                                .rounded(px(4.))
                                .bg(p.selected)
                                .text_color(p.blue)
                                .text_size(px(10.))
                                .child("SSH"),
                        )
                    })
                    .debug_selector(|| format!("profile-{idx}"))
                    .on_click(cx.listener(move |s, click: &ClickEvent, w, cx| {
                        let ClickEvent::Mouse(mouse) = click else {
                            return;
                        };
                        let e = &mouse.down;
                        let name = s.settings.profiles[idx].name.clone();
                        if s.pick_node(None, &name, e, cx) {
                            return;
                        }
                        if s.tabs.is_empty() {
                            let p = &s.settings.profiles[idx];
                            s.idle.target = p.target(idx, &p.databases[0]);
                        }
                        if s.settings.profiles[idx].online {
                            s.action(Toggle(format!("p{idx}")), w, cx)
                        } else if e.click_count >= 2 {
                            s.action(Connect(idx), w, cx)
                        } else {
                            s.selected_node = format!("p{idx}");
                            cx.notify()
                        }
                    }));
                let item = ConnectionItem::Profile {
                    index: idx,
                    row: profile_row,
                };
                let d = connection_drag(d, item, &profile.name, None, p, cx);
                list = list.child(self.node_context(d, Node::Connection(idx), cx));
                if !open {
                    continue;
                }
                for db in &profile.databases {
                    list = list.child(self.tree_database(
                        profile.target(idx, db),
                        depth + 1,
                        &filter,
                        cx,
                    ));
                }
            }
        }
        let profile = self.profile();
        let reconnect = self.link_status();
        let status = if let Some(message) = reconnect {
            message.into()
        } else if connecting == Some(&self.tab().target)
            || reconnecting.contains_key(&self.tab().target)
        {
            "Connecting…".to_string()
        } else if !profile.online {
            "Disconnected".to_string()
        } else if let Some(s) = self.session() {
            format!("{} {}", profile.kind, s.version)
        } else {
            profile.kind.clone()
        };
        col()
            .w(px(width))
            .h_full()
            .flex_none()
            .bg(p.side)
            .border_r_1()
            .border_color(p.line)
            .child(
                row()
                    .h(px(TOOLBAR_HEIGHT))
                    .flex_none()
                    .pr(px(12.))
                    .child(drag_area())
                    .child(
                        icon_btn(p, "panel-left", "Hide sidebar", Sidebar, cx)
                            .id("hide-sidebar")
                            .debug_selector(|| "hide-sidebar".into()),
                    ),
            )
            .child(
                row()
                    .debug_selector(|| "sidebar-search".into())
                    .mx(px(10.))
                    .my(px(6.))
                    .px(px(8.))
                    .h(px(26.))
                    .gap(px(6.))
                    .flex_none()
                    .rounded(px(7.))
                    .bg(p.input)
                    .border_1()
                    .border_color(p.line)
                    .child(icon("search", 15., p.dim))
                    .child(gap().h_full().child(self.search.clone()))
                    .when_else(
                        search,
                        |d| {
                            d.child(
                                icon_btn(p, "x", "Clear search", ClearSearch, cx)
                                    .id("clear-search"),
                            )
                        },
                        |d| d.child(div().text_size(px(11.)).text_color(p.dim).child("⌘ K")),
                    ),
            )
            .child(
                self.node_context(
                    connection_root(row().debug_selector(|| "connections-heading".into()), p, cx)
                        .h(px(28.))
                        .flex_none()
                        .pl(px(19.))
                        .pr(px(12.))
                        .text_size(px(12.))
                        .text_color(p.dim)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Connections")
                        .child(gap())
                        .child(
                            icon_btn(p, "folder-plus", "New connection group", Group, cx)
                                .id("new-group")
                                .debug_selector(|| "new-group".into()),
                        )
                        .child(
                            icon_btn(p, "chevrons-down-up", "Collapse all", Collapse, cx)
                                .id("collapse-tree")
                                .debug_selector(|| "collapse-tree".into()),
                        )
                        .child(
                            icon_btn(p, "plus", "New connection", NewConnection, cx)
                                .id("add-connection")
                                .debug_selector(|| "add-connection".into()),
                        ),
                    Node::Root,
                    cx,
                ),
            )
            .child(
                self.node_context(
                    list.child(connection_root(
                        div()
                            .flex_grow(1.)
                            .min_h(px(26.))
                            .rounded(px(6.))
                            .debug_selector(|| "connections-empty".into())
                            .opacity(0.)
                            .child(row().h(px(26.)).justify_center().child("Move to top level")),
                        p,
                        cx,
                    )),
                    Node::Root,
                    cx,
                ),
            )
            .child(
                row()
                    .flex_none()
                    .h(px(32.))
                    .border_t_1()
                    .border_color(p.line)
                    .pl(px(16.))
                    .pr(px(5.))
                    .gap(px(8.))
                    .text_color(p.dim)
                    .text_size(px(12.))
                    .child(dot(
                        if reconnect.is_some() {
                            rgb(0xf7b94c)
                        } else if profile.online {
                            p.green
                        } else {
                            p.dim
                        },
                        8.,
                    ))
                    .child(gap().truncate().child(status))
                    .child(
                        icon_btn(
                            p,
                            "settings-2",
                            "Connection info",
                            Info(self.tab().target.profile),
                            cx,
                        )
                        .id("connection-info")
                        .debug_selector(|| "connection-info".into()),
                    ),
            )
    }
}

impl Render for Workspace {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let size = w.viewport_size();
        let (width, height) = (f32::from(size.width), f32::from(size.height));
        let side = if self.sidebar {
            self.settings.sidebar.clamp(200., (width - 560.).max(200.))
        } else {
            0.
        };
        let avail = width - side;
        let p = Theme::new(self.settings.dark.unwrap_or(matches!(
            w.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        )));
        self.theme = p;
        // A background operation or dialog may have just finished without a user action.
        self.offer_update(w);
        if let Some(d) = self.dialog.as_mut() {
            d.focused = d
                .fields
                .iter()
                .position(|(_, f)| f.read(cx).focus.is_focused(w));
        }
        let tab = self.tab();
        let sql = tab.table.is_none() && !tab.history;
        let editor_top = TOOLBAR_HEIGHT + TAB_HEIGHT + ACTION_BAR_HEIGHT;
        let editor_height = self
            .editor_height
            .unwrap_or((height - editor_top) * 0.43)
            .clamp(70., (height - editor_top - 160.).max(70.));
        let mut main = col()
            .capture_any_mouse_down(cx.listener(|s, _, w, cx| {
                if s.tree_focus.is_focused(w) {
                    s.focus.focus(w, cx);
                }
            }))
            .flex_1()
            .h_full()
            .overflow_hidden()
            .child(self.toolbar(avail, cx))
            .when_some(self.store.error.as_ref(), |d, error| {
                d.child(
                    div()
                        .px(px(14.))
                        .py(px(8.))
                        .bg(p.selected)
                        .whitespace_normal()
                        .child(format!(
                            "Workspace locked · Changes cannot be saved. {error}"
                        )),
                )
            })
            .when(!self.tabs.is_empty(), |d| d.child(self.tabs(cx)));
        if self.tabs.is_empty() {
            main = main.child(self.welcome(cx));
        } else if tab.history {
            main = main.child(self.history_view(avail, cx))
        } else {
            if sql && !tab.expanded {
                let editor = tab.editor.clone();
                let dialect = sql::Dialect::for_engine(&self.profile().kind);
                if editor.read(cx).size != self.settings.font || editor.read(cx).dialect != dialect
                {
                    editor.update(cx, |f, cx| {
                        f.size = self.settings.font;
                        f.set_dialect(dialect);
                        cx.notify()
                    })
                }
                let summary = tab.assistant.as_ref().filter(|a| a.compact);
                main = main
                    .child(self.querybar(avail, cx))
                    .when_some(summary, |d, a| d.child(a.summary(p, cx)))
                    .when_some(tab.find.as_ref(), |d, b| d.child(self.find_view(b, cx)))
                    .child(context(
                        div()
                            .debug_selector(|| "sql-editor".into())
                            .h(px((editor_height
                                - if summary.is_some() {
                                    ai::query::SUMMARY_HEIGHT
                                } else {
                                    0.
                                }
                                - tab.find.as_ref().map_or(0., editor::FindBar::height))
                            .max(54.)))
                            .w_full()
                            .flex_none()
                            .child(editor),
                        TargetMenu::Editor,
                        cx,
                    ))
                    .child(
                        row()
                            .h(px(1.))
                            .w_full()
                            .bg(p.line)
                            .flex_none()
                            .justify_center()
                            .child(
                                row()
                                    .relative()
                                    .w_full()
                                    .h(px(8.))
                                    .id("editor-divider")
                                    .hover(move |d| d.bg(p.blue.opacity(0.35)))
                                    .justify_center()
                                    .cursor(CursorStyle::ResizeRow)
                                    .child(div().h(px(3.)).w(px(32.)).rounded_full().bg(p.dim))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|s, e: &MouseDownEvent, _, cx| {
                                            if e.click_count >= 2 {
                                                s.editor_height = None
                                            } else {
                                                s.drag = Some(Drag::Split)
                                            }
                                            cx.notify()
                                        }),
                                    ),
                            ),
                    );
            }
            main = main.child(self.grid(avail, cx));
        }
        let mut view = row()
            .relative()
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus)
            .bg(p.bg)
            .text_color(p.ink)
            .text_size(px(FONT_SIZE))
            .line_height(px(16.))
            .whitespace_nowrap()
            .capture_key_down(cx.listener(Self::assistant_key))
            .capture_key_down(cx.listener(Self::editor_key))
            .capture_key_down(cx.listener(Self::completion_key))
            .when_else(
                self.menu.is_some(),
                |d| d.capture_key_down(cx.listener(Self::key)),
                |d| d.on_key_down(cx.listener(Self::key)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, w, cx| {
                    if s.resize_column.take().is_some() {
                        cx.notify();
                    }
                    // The editing row and action buttons consume their own clicks.
                    // Blank space and other inputs still need to commit the draft.
                    if let Some(edit) = &s.edit {
                        let next = w.focused(cx).filter(|_| {
                            !edit.fields[edit.active].input.read(cx).focus.is_focused(w)
                        });
                        if s.finish_edit(true, w, cx)
                            && let Some(next) = next
                        {
                            next.focus(w, cx);
                        }
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |s, e: &MouseMoveEvent, _, cx| {
                if let Some(which) = &s.drag {
                    let x = f32::from(e.position.x);
                    match which {
                        Drag::Dialog(delta) => {
                            if let Some(d) = s.dialog.as_mut() {
                                d.offset = e.position - *delta;
                            }
                        }
                        Drag::DesignerWidth(..) | Drag::DesignerRow(..) => {
                            s.drag_design(e.position)
                        }
                        Drag::Rows(inset) => s.scroll_rows(e.position.y, *inset),
                        Drag::Horizontal(scroll, grip) => {
                            if !grid::drag_horizontal(scroll, e.position.x, *grip) {
                                return;
                            }
                        }
                        Drag::Sidebar => s.settings.sidebar = x.clamp(200., 480.),
                        Drag::Split => s.editor_height = Some(f32::from(e.position.y) - editor_top),
                        Drag::Column(k, base, start) => {
                            s.settings
                                .widths
                                .insert(k.clone(), (base + x - start).clamp(56., 1400.));
                        }
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| match s.drag.take() {
                    Some(Drag::Sidebar | Drag::Column(..)) => {
                        s.persist(cx);
                        cx.notify();
                    }
                    Some(Drag::Horizontal(..)) => cx.notify(),
                    _ => {}
                }),
            )
            .when(self.sidebar, |d| d.child(self.sidebar(side, cx)))
            .child(main);
        if self.sidebar {
            view = view.child(
                div()
                    .absolute()
                    .left(px(side - 4.))
                    .id("sidebar-divider")
                    .debug_selector(|| "sidebar-divider".into())
                    .when_else(
                        matches!(self.drag, Some(Drag::Sidebar)),
                        |d| d.bg(p.blue.opacity(0.6)),
                        |d| d.hover(move |s| s.bg(p.blue.opacity(0.3))),
                    )
                    .top_0()
                    .h_full()
                    .w(px(8.))
                    .cursor(CursorStyle::ResizeColumn)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, e: &MouseDownEvent, _, cx| {
                            if e.click_count >= 2 {
                                s.settings.sidebar = Settings::DEFAULT_SIDEBAR;
                                s.persist(cx)
                            } else {
                                s.drag = Some(Drag::Sidebar)
                            }
                            cx.notify()
                        }),
                    ),
            );
        }
        if sql
            && !tab.expanded
            && let Some(panel) = &tab.assistant
            && !panel.compact
        {
            view = view.child(self.assistant_panel(panel, side, editor_top, avail, height, cx));
        }
        if self.editor_focused(w, cx)
            && let Some(panel) = self.completion_view(width, height, cx)
        {
            view = view.child(panel);
        }
        if let Some(dialog) = self
            .dialog
            .as_ref()
            .or_else(|| self.closing_dialog.as_ref().map(|closing| &closing.dialog))
        {
            view = view.child(self.dialog_view(dialog, width, height, cx))
        }
        if self.menu.is_some() {
            view = view.child(self.menu_view(width, height, cx))
        }
        if !self.notice.is_empty() {
            view = view.child(
                row()
                    .absolute()
                    .bottom(px(46.))
                    .left(px((width - 330.) / 2.))
                    .max_w(px(450.))
                    .px(px(14.))
                    .py(px(9.))
                    .rounded(px(8.))
                    .bg(rgb(0x202431))
                    .text_color(rgb(0xffffff))
                    .shadow_lg()
                    .child(div().whitespace_normal().child(self.notice.clone())),
            )
        }
        view
    }
}
