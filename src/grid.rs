use super::*;

const GUTTER: f32 = 46.;
const PADDING: f32 = 12.;
const HEADER_HEIGHT: f32 = 38.;
const HORIZONTAL_RAIL: f32 = 10.;

fn refresh_track(p: Theme, width: f32, reduced_motion: bool) -> Div {
    let track = row()
        .absolute()
        .top_0()
        .w_full()
        .h(px(2.))
        .justify_center()
        .overflow_hidden();
    if reduced_motion {
        return track.bg(p.blue);
    }

    // The visible 112px strip fully exits before looping. Its transparent
    // padding keeps GPUI from culling the sprite at the initial position.
    let segment = width * 0.34;
    let travel = px((width + segment) / 2.);
    let pose = Transformation::scale(size(segment / 112., 1.));
    let sweep = TimedTransformation::new(std::time::Duration::from_millis(1400))
        .from(pose.with_translation(point(-travel, px(0.))))
        .to(pose.with_translation(point(travel, px(0.))))
        .with_translation_easing(Easing::EaseInOut)
        .with_max_fps(60.);
    track.bg(p.blue.opacity(0.22)).child(
        svg()
            .debug_selector(|| "refresh-sweep".into())
            .data(include_bytes!("../assets/refresh-sweep.svg"))
            .flex_none()
            .w(px(128.))
            .h_full()
            .text_color(p.blue)
            .with_timed_transformation(sweep),
    )
}

fn scroll_thumb(origin: Point<Pixels>, size: Size<Pixels>) -> PaintQuad {
    fill(Bounds::new(origin, size), rgba(0x8891a576)).corner_radii(px(3.))
}

fn thumb_size(track: f32, viewport: f32, content: f32) -> Option<f32> {
    (content > viewport && track > 16.).then(|| (track * viewport / content).max(16.))
}

// Read GPUI's actual range after layout so wheel, keyboard and pointer scrolling
// share the same endpoints even when columns land on fractional pixels.
fn horizontal_thumb(scroll: &ScrollHandle) -> Option<(Pixels, Pixels)> {
    let track = scroll.bounds().size.width;
    let max = scroll.max_offset().x;
    let width = px(thumb_size(
        track.into(),
        track.into(),
        (track + max).into(),
    )?);
    let left = (track - width) * (-scroll.offset().x / max).clamp(0., 1.);
    Some((left, width))
}

pub(super) fn drag_horizontal(scroll: &ScrollHandle, x: Pixels, grip: Pixels) -> bool {
    let Some((_, width)) = horizontal_thumb(scroll) else {
        return false;
    };
    let bounds = scroll.bounds();
    let fraction = ((x - bounds.left() - grip) / (bounds.size.width - width)).clamp(0., 1.);
    let next = -scroll.max_offset().x * fraction;
    let offset = scroll.offset();
    if next == offset.x {
        return false;
    }
    scroll.set_offset(point(next, offset.y));
    true
}

// Only the fixed-height grid flattens line breaks. Copy, inspect and edit
// continue to use the original value, including its line endings.
pub(super) fn cell_preview(mut value: String) -> String {
    // Limit shaping and replacement work for large text/JSON columns.
    if value.len() > 4096 {
        value.truncate(value.floor_char_boundary(4096));
        value.push('…');
    }
    if input::CELL_BREAK.is_match(&value) {
        input::CELL_BREAK.replace_all(&value, " ↵ ").into_owned()
    } else {
        value
    }
}

fn fit_column(out: &Output, i: usize, w: &Window) -> f32 {
    let style = w.text_style();
    let measure = |text: &str, weight| {
        let mut font = style.font();
        font.weight = weight;
        let run = TextRun {
            len: text.len(),
            font,
            color: style.color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        f32::from(
            w.text_system()
                .shape_line(text.to_owned().into(), px(ui::FONT_SIZE), &[run], None)
                .width,
        )
    };
    let column = &out.cols[i];
    let mut width = (measure(&column.name, FontWeight::SEMIBOLD) + 2. * PADDING + 28.)
        .max(measure(&column.ty, FontWeight::NORMAL) + 2. * PADDING + 22.);
    for r in 0..out.rows.len() {
        if width >= 700. {
            break;
        }
        let value = cell_preview(out.visible(r, i));
        if value.chars().nth(256).is_some() {
            return 700.;
        }
        width = width.max(measure(&value, FontWeight::NORMAL) + 2. * PADDING + 22.);
    }
    width.round().clamp(56., 700.)
}

pub enum NumberKind {
    Row,
    Size,
}
pub struct GridFilter {
    pub field: Option<usize>,
    pub op: Op,
    pub pinned: Vec<Predicate>,
    pub input: Input,
    pub join: FilterJoin,
}
impl GridFilter {
    fn has_term(&self, cx: &App) -> bool {
        !self.op.needs_value() || !self.input.read(cx).value.is_empty()
    }

    pub fn draft(&self, cx: &App) -> Option<Predicate> {
        self.has_term(cx).then(|| Predicate {
            join: self.join,
            ..Predicate::new(self.field, self.op, self.input.read(cx).value.as_str())
        })
    }

    pub fn changed(&self, applied: &[Predicate], cx: &App) -> bool {
        let Some(rest) = applied.strip_prefix(self.pinned.as_slice()) else {
            return true;
        };
        if !self.has_term(cx) {
            return !rest.is_empty();
        }
        !matches!(rest, [term] if term.join == self.join
            && term.field == self.field && term.op == self.op
            && (!self.op.needs_value() || term.value == self.input.read(cx).value))
    }
}
impl Workspace {
    pub(super) fn open_filter(
        &mut self,
        field: Option<usize>,
        op: Op,
        value: String,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let out = &self.tab().data;
        if out.cols.is_empty() {
            return;
        }
        let input = Field::new(cx, &value, "Search for a value…", false);
        // The input is a local draft. Only explicit actions may submit it.
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        if op.needs_value() {
            input.update(cx, |f, cx| {
                f.select_all();
                f.focus.focus(w, cx);
            });
        } else {
            self.focus.focus(w, cx);
        }
        let (pinned, join) = self
            .tab_mut()
            .filter
            .take()
            .map(|f| (f.pinned, f.join))
            .unwrap_or_else(|| (Vec::new(), FilterJoin::And));
        self.tab_mut().filter = Some(GridFilter {
            field,
            pinned,
            op,
            input,
            join,
        });
    }
    pub(super) fn apply_filter(&mut self, cx: &mut Cx) {
        if self.active_busy().is_some() || self.edit.is_some() {
            return;
        }
        let mut page = self.tab().data.page.clone();
        let mut filters = vec![];
        if let Some(f) = &self.tab().filter {
            filters.clone_from(&f.pinned);
            if let Some(current) = f.draft(cx) {
                filters.push(current);
            }
        }
        if filters == page.filters {
            return;
        }
        page.filters = filters;
        page.index = 0;
        self.repage(page, cx);
    }
    fn widths_key(&self) -> String {
        let t = self.tab();
        let names = t
            .data
            .cols
            .iter()
            .enumerate()
            .filter(|(i, _)| !t.hidden.contains(i))
            .map(|(_, c)| c.name.as_str())
            .collect::<Vec<_>>();
        format!(
            "{}:{}:{}:",
            t.target.key(),
            t.table.as_deref().unwrap_or("query"),
            serde_json::to_string(&names).unwrap()
        )
    }
    pub(super) fn reset_widths(&mut self, cx: &mut Cx) {
        let key = self.widths_key();
        self.settings.widths.retain(|k, _| !k.starts_with(&key));
        self.persist(cx);
    }
    pub(super) fn reveal_cell(&self, r: usize, i: usize) {
        let t = self.tab();
        t.scroll.scroll_to_item(r, ScrollStrategy::Nearest);
        let width = f32::from(t.horizontal.bounds().size.width);
        if width <= 0. {
            return;
        }
        let mut left = GUTTER;
        let x = -f32::from(t.horizontal.offset().x);
        for (index, _, size) in self.layout_columns(width) {
            if i == index {
                let next = if left < x {
                    left
                } else if left + size > x + width {
                    (left + size - width).min(left)
                } else {
                    x
                };
                t.horizontal.set_offset(point(px(-next), px(0.)));
                break;
            }
            left += size;
        }
    }

    fn result_activity(&self) -> Option<&'static str> {
        let tab = self.tab();
        match &self.active_busy()?.operation {
            Operation::Write { tab_id, label } | Operation::Refresh { tab_id, label, .. }
                if *tab_id == tab.id =>
            {
                Some(label)
            }
            Operation::Restore(_) => Some("Connecting…"),
            Operation::Connect { tab_id, .. } if *tab_id == tab.id => Some("Connecting…"),
            Operation::Query(id) if *id == tab.id => Some(if tab.table.is_some() {
                "Loading data…"
            } else {
                "Running query…"
            }),
            // load_active defers a newly selected table until the worker is free.
            _ if tab.table.is_some() && tab.data.executed.is_empty() && self.profile().online => {
                Some("Waiting to load data…")
            }
            _ => None,
        }
    }

    fn result_bar(&self, width: f32, activity: Option<&'static str>, cx: &Cx) -> Div {
        let t = self.tab();
        let p = self.theme;
        let out = &t.data;
        let error = !t.error.is_empty();
        let by_column = t.filter.as_ref().is_some_and(|f| f.field.is_some());
        let group = || row().flex_none().gap(px(4.));
        let filter_hint = if by_column {
            "Clear filters"
        } else {
            "Filter by column"
        };
        let actions = group()
            .when(
                t.table.is_some() || (!t.messages && !out.cols.is_empty()),
                |r| {
                    r.child(
                        ui::toggle_btn(p, "search", "", ToggleSearch, t.filter.is_some(), cx)
                            .debug_selector(|| "search-trigger".into())
                            .tooltip(ui::tip(
                                p,
                                if t.filter.is_some() {
                                    "Clear filters"
                                } else {
                                    "Search all columns"
                                },
                            )),
                    )
                    .when(t.table.is_none(), |r| {
                        r.child(
                            ui::toggle_btn(p, "list-filter", "", ToggleFilter, by_column, cx)
                                .debug_selector(|| "filter-trigger".into())
                                .tooltip(ui::tip(p, filter_hint)),
                        )
                    })
                    .child(
                        ui::icon_btn(p, "download", "Export results", Export, cx)
                            .debug_selector(|| "export-results".into()),
                    )
                },
            )
            .child(
                ui::toggle_btn(p, "scroll-text", "", Log, t.log, cx)
                    .debug_selector(|| "log-toggle".into())
                    .tooltip(ui::tip(
                        p,
                        if t.log {
                            "Hide executed SQL"
                        } else {
                            "Show executed SQL"
                        },
                    )),
            );
        let section = |name: &'static str, icon_name: &str, selected: bool, a: Action| {
            let c = if selected { p.blue } else { p.dim };
            hit(
                ui::tab(p, name, selected)
                    .debug_selector(|| format!("query-tab-{name}"))
                    .child(
                        icon(icon_name, 15., c).debug_selector(|| format!("query-tab-icon-{name}")),
                    )
                    .child(name),
                a,
                cx,
            )
        };
        let bar = row()
            .h(px(34.))
            .px(px(11.))
            .bg(p.bar)
            .flex_none()
            .border_b_1()
            .border_color(p.line)
            .overflow_hidden();
        if t.table.is_some() {
            let compact = width < 845.;
            let label = |s: &'static str| if compact { "" } else { s };
            let open = self.menu.as_ref().map(|m| m.kind);
            let tool = |symbol: &'static str, name, hint, action, active| {
                ui::toggle_btn(
                    p,
                    symbol,
                    label(name),
                    if out.cols.is_empty() { Noop } else { action },
                    active,
                    cx,
                )
                // The icon-only layout moves the hit targets without a mouse leave.
                .id((symbol, usize::from(compact)))
                .when(compact, |d| d.tooltip(ui::tip(p, hint)))
            };
            return self
                .table_toolbar(width)
                .child(self.view_switch(width, cx))
                .child(vline(p))
                .child(
                    group()
                        .child(
                            tool(
                                "list-filter",
                                "Filter",
                                filter_hint,
                                ToggleFilter,
                                by_column,
                            )
                            .debug_selector(|| "filter-trigger".into()),
                        )
                        .child(
                            tool(
                                "arrow-down-wide-narrow",
                                "Sort",
                                "Sort rows",
                                SortMenu,
                                !out.page.sort.is_empty() || open == Some(MenuKind::Sort),
                            )
                            .debug_selector(|| "sort-trigger".into()),
                        )
                        .child(
                            tool(
                                "columns-3",
                                "Columns",
                                "Show or hide columns",
                                Columns,
                                !t.hidden.is_empty() || open == Some(MenuKind::Columns),
                            )
                            .debug_selector(|| "columns-trigger".into()),
                        ),
                )
                .child(vline(p))
                .child(self.transaction(compact, cx))
                .child(
                    btn(p, "square-terminal", label("View SQL"), ViewSql, cx)
                        .when(compact, |d| d.tooltip(ui::tip(p, "View SQL"))),
                )
                .child(gap())
                .child(actions);
        }
        let label = if let Some(activity) = activity {
            activity.into()
        } else if error {
            "Query failed".into()
        } else if out.cols.is_empty() {
            format!("Success  ·  {:.1} ms", out.elapsed)
        } else {
            format!(
                "{} row{}  ·  {:.1} ms",
                out.rows.len(),
                if out.rows.len() == 1 { "" } else { "s" },
                out.elapsed
            )
        };
        bar.child(section("Results", "table-2", !t.messages, Messages(false)))
            .child(section(
                "Messages",
                "text-align-start",
                t.messages,
                Messages(true),
            ))
            .when(error || !out.executed.is_empty(), |bar| {
                bar.child(vline(p)).child(
                    row()
                        .gap(px(7.))
                        .ml(px(5.))
                        .text_size(px(12.))
                        .text_color(p.dim)
                        .child(if activity.is_some() {
                            ui::spinner(p)
                        } else if error {
                            icon("circle-exclamation-point", 14., rgb(0xe9505f))
                        } else {
                            icon("circle-check", 14., p.green)
                        })
                        .child(label),
                )
            })
            .child(gap())
            .child(actions)
            .child(vline(p))
            .child(
                btn(
                    p,
                    if t.expanded { "minimize" } else { "maximize" },
                    "",
                    Full,
                    cx,
                )
                .tooltip(ui::tip(
                    p,
                    if t.expanded {
                        "Restore editor and results"
                    } else {
                        "Maximize results"
                    },
                )),
            )
    }

    fn footer(&self, loading: bool, cx: &Cx) -> Div {
        let p = self.theme;
        let t = self.tab();
        let out = &t.data;
        let page = &out.page;
        let size = page.size.max(1);
        let total = out.total;
        let count = total.div_ceil(size).max(1);
        let first = page.index * size;
        let last = first + out.rows.len();
        let left = page.index > 0 && self.active_busy().is_none();
        let right = page.index + 1 < count && self.active_busy().is_none();
        let button = |name: &'static str, hint: &'static str, action| {
            ui::icon_btn(p, name, hint, action, cx)
                .id(name)
                .debug_selector(|| format!("grid-{name}"))
                .px(px(5.))
        };
        let mut footer = row()
            .h(px(32.))
            .flex_none()
            .px(px(12.))
            .gap(px(2.))
            .bg(if p.dark { rgb(0x242832) } else { rgb(0xf9fafb) })
            .text_color(p.dim)
            .text_size(px(12.))
            .border_t_1()
            .border_color(p.line);
        if let Some(b) = &t.batch {
            return self.batch_footer(footer, b, cx);
        }
        if !t.messages && !out.cols.is_empty() {
            let dirty = self.edit.as_ref().map_or(0, |d| d.changes(cx));
            let add = out.editable.as_ref().is_some_and(|s| s.insert)
                && self.active_busy().is_none()
                && self.edit.as_ref().is_none_or(|d| d.row.is_some());
            for (i, (symbol, hint, enabled, action, fg, bg)) in [
                ("plus", "Add row", add, Edit(None, 0), p.blue, rgba(0)),
                (
                    "check",
                    "Save row changes",
                    dirty != 0,
                    Submit,
                    rgb(0xffffff),
                    rgb(0x168857),
                ),
                (
                    "x",
                    "Cancel row edit",
                    self.edit.is_some(),
                    Cancel,
                    if p.dark { rgb(0xff9795) } else { rgb(0xd54041) },
                    rgba(0xed545428),
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let b = row()
                    .id(("row-action", i))
                    .debug_selector(|| format!("row-action-{i}"))
                    .tooltip(ui::tip(p, hint))
                    .w(px(25.))
                    .h(px(24.))
                    .justify_center()
                    .rounded(px(5.))
                    .flex_none()
                    .child(icon(symbol, 16., if enabled { fg } else { p.dim }));
                footer = footer.child(if enabled {
                    hit(
                        b.bg(bg)
                            .hover(move |s| s.bg(if i == 1 { rgb(0x129f64) } else { p.hover })),
                        action,
                        cx,
                    )
                } else {
                    b.opacity(0.4)
                });
            }
            let hint = if self.edit.is_some() {
                "Finish editing to inspect a row"
            } else if out.rows.is_empty() {
                "No rows to inspect"
            } else if t.inspect {
                "Hide Row Inspector"
            } else {
                "Show Row Inspector"
            };
            footer = footer.child(vline(p)).child(
                button(
                    "table-properties",
                    hint,
                    if out.rows.is_empty() || self.edit.is_some() {
                        Noop
                    } else {
                        InspectRow
                    },
                )
                .debug_selector(|| "inspect-toggle".into())
                .when(t.inspect, |b| b.bg(p.selected)),
            );
            if t.can_batch() && self.edit.is_none() && !loading {
                footer = footer.child(
                    btn(p, "list-checks", "Batch", Batch(batch::Cmd::Start), cx)
                        .debug_selector(|| "batch-start".into()),
                );
            }
        }
        footer = footer
            .when_else(
                loading && t.table.is_some(),
                |d| d.child(row().size(px(24.)).justify_center().child(ui::spinner(p))),
                |d| {
                    d.child(button(
                        "refresh-cw",
                        "Refresh data",
                        if self.active_busy().is_some() || !t.can_refresh() {
                            Noop
                        } else {
                            Refresh
                        },
                    ))
                },
            )
            .child(vline(p));
        if let Some((_, label)) = self.row_write().filter(|(id, _)| *id == t.id) {
            footer = footer.child(
                div()
                    .debug_selector(|| "row-write-status".into())
                    .flex_none()
                    .text_color(p.blue)
                    .child(label),
            );
        } else if let Some(d) = &self.edit {
            let changes = d.changes(cx);
            let mut label = d.row.map_or("New row".to_string(), |r| {
                format!("Editing row {}", first + r + 1)
            });
            if changes > 0 {
                label += &format!(" · {changes} change{}", if changes == 1 { "" } else { "s" });
            }
            let linked = out.editable.as_ref().and_then(|s| {
                let join = s.join.as_ref()?;
                if d.row.is_none() {
                    Some(format!("· Find or create a row in {}", join.target.table))
                } else if s
                    .fields
                    .iter()
                    .zip(&d.fields)
                    .any(|(f, c)| f.linked && c.dirty(cx))
                {
                    Some(format!("· Updates the shared row in {}", join.target.table))
                } else {
                    None
                }
            });
            footer = footer.child(
                row()
                    .min_w_0()
                    .gap(px(6.))
                    .text_color(p.blue)
                    .child(icon("pencil", 12., p.blue))
                    .child(div().truncate().child(label))
                    .when_some(linked, |r, notice| {
                        r.child(div().truncate().text_color(p.dim).child(notice))
                    }),
            );
        } else if let Some((r, _)) = t.selected.filter(|_| !t.messages) {
            footer = footer.child(
                div()
                    .truncate()
                    .text_color(p.blue)
                    .child(format!("Row {}  /  {total}", first + r + 1)),
            );
        } else {
            footer = footer.child(div().truncate().child(format!(
                "{} – {last}  /  {total} row{}",
                if out.rows.is_empty() { 0 } else { first + 1 },
                if total == 1 { "" } else { "s" }
            )));
        }
        footer
            .child(gap())
            .when(!out.source.is_empty() || out.local_rows.is_some(), |d| {
                if let Some((input, kind)) = &self.limit_input {
                    d.child(
                        row()
                            .flex_none()
                            .gap(px(3.))
                            .child(if matches!(kind, NumberKind::Row) {
                                "Row"
                            } else {
                                "Size"
                            })
                            .child(
                                field_box(p, input)
                                    .debug_selector(|| {
                                        if matches!(kind, NumberKind::Row) {
                                            "row-jump-input".into()
                                        } else {
                                            "page-size-input".into()
                                        }
                                    })
                                    .w(px(72.))
                                    .flex_none()
                                    .h(px(26.)),
                            )
                            .child(button(
                                "check",
                                if matches!(kind, NumberKind::Row) {
                                    "Go to row"
                                } else {
                                    "Apply page size"
                                },
                                ApplyLimit,
                            ))
                            .child(button("x", "Cancel", CancelLimit)),
                    )
                } else {
                    d.child(
                        btn(p, "", &format!("{} per page", page.size), PageMenu, cx)
                            .debug_selector(|| "page-size".into())
                            .child(icon("chevron-down", 12., p.dim)),
                    )
                }
            })
            .child(vline(p))
            .child(button(
                "chevrons-left",
                "First page",
                if left { Page(0) } else { Noop },
            ))
            .child(button(
                "chevron-left",
                "Previous page",
                if left { Page(page.index - 1) } else { Noop },
            ))
            .child(
                btn(
                    p,
                    "",
                    &format!("{} / {}", page.index + 1, count),
                    if total > 0 && self.active_busy().is_none() {
                        GoToRow
                    } else {
                        Noop
                    },
                    cx,
                )
                .debug_selector(|| "go-to-row".into())
                .px(px(7.)),
            )
            .child(button(
                "chevron-right",
                "Next page",
                if right { Page(page.index + 1) } else { Noop },
            ))
            .child(button(
                "chevrons-right",
                "Last page",
                if right { Page(count - 1) } else { Noop },
            ))
    }
    pub(super) fn horizontal_scrollbar(
        &self,
        scroll: &ScrollHandle,
        content: f32,
        viewport: f32,
        cx: &Cx,
    ) -> Option<Stateful<Div>> {
        if content.round() <= viewport.round() {
            return None;
        }
        let handle = scroll.clone();
        let wheel = scroll.clone();
        let paint = scroll.clone();
        Some(
            div()
                .id("horizontal-scrollbar")
                .debug_selector(|| "horizontal-scrollbar".into())
                .absolute()
                .bottom_0()
                .left_0()
                .w_full()
                .h(px(HORIZONTAL_RAIL))
                .on_scroll(cx.listener(move |_, e: &ScrollEvent, w, cx| {
                    let delta = e.delta.pixel_delta(w.line_height());
                    let dx = if delta.x == px(0.) { delta.y } else { delta.x };
                    let offset = wheel.offset();
                    let next = (offset.x + dx).clamp(-wheel.max_offset().x, px(0.));
                    if next != offset.x {
                        wheel.set_offset(point(next, offset.y));
                        cx.notify();
                    }
                    cx.stop_propagation();
                }))
                // Keep the workspace's drag and release listeners reachable over the rail.
                .on_any_mouse_down(cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if e.button != MouseButton::Left {
                        return;
                    }
                    let Some((left, width)) = horizontal_thumb(&handle) else {
                        return;
                    };
                    let x = e.position.x - handle.bounds().left() - left;
                    // Preserve the grip point on the thumb. Track clicks center it.
                    let grip = if x >= px(0.) && x <= width {
                        x
                    } else {
                        let center = width / 2.;
                        drag_horizontal(&handle, e.position.x, center);
                        center
                    };
                    s.drag = Some(Drag::Horizontal(handle.clone(), grip));
                    cx.notify();
                }))
                .child(
                    canvas(
                        |_, _, _| (),
                        move |b, _, w, _| {
                            let Some((left, width)) = horizontal_thumb(&paint) else {
                                return;
                            };
                            w.paint_quad(scroll_thumb(
                                point(b.left() + left, b.top() + px(2.)),
                                size(width, px(6.)),
                            ));
                        },
                    )
                    .size_full(),
                ),
        )
    }

    pub(super) fn scroll_rows(&self, y: Pixels, inset: f32) {
        let tab = self.tab();
        let scroll = &tab.scroll.0.borrow().base_handle;
        let bounds = scroll.bounds();
        let viewport = f32::from(bounds.size.height);
        let track = viewport - inset;
        let content = self.grid_row_count() as f32 * self.settings.row_height();
        let Some(thumb) = thumb_size(track, viewport, content) else {
            return;
        };
        // A viewport can end partway through a row. Keep the offset in pixels.
        let fraction = ((f32::from(y - bounds.top()) - thumb / 2.) / (track - thumb)).clamp(0., 1.);
        scroll.set_offset(point(
            scroll.offset().x,
            px(-fraction * (content - viewport)),
        ));
    }
    fn grid_row_count(&self) -> usize {
        self.tab().data.rows.len()
            + usize::from(
                self.edit
                    .as_ref()
                    .or(self.tab().row_draft.as_ref())
                    .is_some_and(|d| d.row.is_none()),
            )
    }
    fn layout_columns(&self, width: f32) -> Vec<(usize, String, f32)> {
        let t = self.tab();
        let out = &t.data;
        let prefix = self.widths_key();
        let mut cols: Vec<_> = out
            .cols
            .iter()
            .enumerate()
            .filter(|(i, _)| !t.hidden.contains(i))
            .map(|(i, c)| {
                let key = format!("{prefix}{i}");
                let contents = out
                    .rows
                    .iter()
                    .take(50)
                    .filter_map(|r| r[i].as_deref())
                    .chain(c.enum_values.iter().map(String::as_str))
                    .map(|s| s.chars().take(44).count())
                    .max()
                    .unwrap_or(0);
                let label = c.name.chars().count().max(c.ty.chars().count());
                let padding = 2. * PADDING + if c.enum_values.is_empty() { 12. } else { 34. };
                let base = (label.max(contents) as f32 * 7.2 + padding).clamp(92., 308.);
                let size = self.settings.widths.get(&key).copied().unwrap_or(base);
                (i, key, size)
            })
            .collect();
        let flexible = cols
            .iter()
            .filter(|(_, k, _)| !self.settings.widths.contains_key(k))
            .count();
        let extra = ((width - GUTTER - cols.iter().map(|c| c.2).sum::<f32>())
            / flexible.max(1) as f32)
            .clamp(0., 20.);
        for (_, key, size) in &mut cols {
            if !self.settings.widths.contains_key(key) {
                *size += extra;
            }
        }
        cols
    }
    pub(super) fn resize_key(&mut self, key: &str, shift: bool, w: &Window, cx: &mut Cx) -> bool {
        if key == "escape" {
            return self.resize_column.take().is_some();
        }
        if key != "tab"
            && (self.resize_column.is_none() || !matches!(key, "left" | "right" | "enter"))
        {
            return false;
        }
        let width = f32::from(self.tab().horizontal.bounds().size.width);
        let mut columns = self.layout_columns(width);
        let n = columns.len();
        if n == 0 {
            return false;
        }
        let current = columns
            .iter()
            .position(|(i, _, _)| Some(*i) == self.resize_column);
        let index = if key == "tab" {
            if shift {
                (current.unwrap_or(0) + n - 1) % n
            } else {
                current.map_or(0, |i| (i + 1) % n)
            }
        } else if let Some(index) = current {
            let (i, _, size) = &mut columns[index];
            *size = match key {
                "enter" => fit_column(&self.tab().data, *i, w),
                "left" => (*size - 12.).max(56.),
                _ => (*size + 12.).min(1400.),
            };
            for (_, k, size) in &columns {
                self.settings.widths.insert(k.clone(), *size);
            }
            self.persist(cx);
            index
        } else {
            return false;
        };
        self.resize_column = Some(columns[index].0);
        let right = GUTTER + columns[..=index].iter().map(|c| c.2).sum::<f32>();
        let scroll = &self.tab().horizontal;
        let x = -f32::from(scroll.offset().x);
        if width > 0. && (right < x + 7. || right > x + width) {
            let left = if right > x + width {
                right - width
            } else {
                (right - columns[index].2.min(width)).max(0.)
            };
            scroll.set_offset(point(px(-left), px(0.)));
        }
        true
    }

    fn refresh_indicator(&self, header: f32, width: f32, cx: &Cx) -> Option<Div> {
        let Operation::Refresh {
            tab_id,
            label,
            show_overlay,
        } = self.active_busy()?.operation
        else {
            return None;
        };
        if tab_id != self.tab().id {
            return None;
        }
        let p = self.theme;
        // Stay outside the scroll views, so neither scrolling nor wide rows
        // move the indicator. Leave the previous results scrollable.
        Some(
            row()
                .debug_selector(|| "grid-refresh".into())
                .absolute()
                .top(px(header))
                .bottom_0()
                .left_0()
                .right_0()
                .overflow_hidden()
                .justify_center()
                .child(refresh_track(p, width, cx.reduce_motion()))
                .when(show_overlay, |layer| {
                    layer.bg(p.bg.opacity(0.38)).child(
                        row()
                            .debug_selector(|| "grid-refresh-status".into())
                            .gap(px(9.))
                            .px(px(15.))
                            .py(px(10.))
                            .rounded(px(9.))
                            .border_1()
                            .border_color(p.line)
                            .bg(p.bar)
                            .shadow_md()
                            .text_color(p.ink)
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(ui::spinner(p).size(px(18.)))
                            .child(label),
                    )
                }),
        )
    }

    fn records(&self, width: f32, cx: &Cx) -> Div {
        let p = self.theme;
        let tab = self.tab();
        let out = &tab.data;
        let columns = self.layout_columns(width);
        let total = GUTTER + columns.iter().map(|c| c.2).sum::<f32>();
        let mut header = row()
            .h(px(HEADER_HEIGHT))
            .flex_none()
            .bg(p.head)
            .border_b_1()
            .border_color(p.grid)
            .child(
                row()
                    .flex_none()
                    .w(px(GUTTER))
                    .h_full()
                    .justify_center()
                    .border_r_1()
                    .border_color(p.grid)
                    .when_some(tab.batch.as_ref(), |g, b| {
                        hit(
                            g.child(
                                ui::checkbox(p, b.selected.len() == out.rows.len(), false)
                                    .id("batch-all")
                                    .tooltip(ui::tip(
                                        p,
                                        if b.selected.len() == out.rows.len() {
                                            "Deselect all rows on this page"
                                        } else {
                                            "Select all rows on this page"
                                        },
                                    )),
                            ),
                            Batch(batch::Cmd::All),
                            cx,
                        )
                    }),
            );
        for &(i, ref key, cell_width) in &columns {
            let c = &out.cols[i];
            let mut name = row()
                .gap(px(5.))
                .child(div().truncate().child(c.name.clone()));
            if c.key {
                name = name.child(icon("key-round", 12., rgb(0xf4af27)))
            }
            if let Some(pos) = out.page.sort.iter().position(|(j, _)| *j == i) {
                let desc = out.page.sort[pos].1;
                if out.page.sort.len() > 1 {
                    name = name.child(
                        div()
                            .text_color(p.blue)
                            .text_size(px(10.))
                            .child((pos + 1).to_string()),
                    );
                }
                name = name.child(icon(
                    if desc { "arrow-down" } else { "arrow-up" },
                    13.,
                    p.blue,
                ))
            }
            let k = key.clone();
            let cell = col()
                .justify_center()
                .relative()
                .h_full()
                .w(px(cell_width))
                .flex_none()
                .px(px(PADDING))
                .overflow_hidden()
                .id(("grid-header", i))
                .debug_selector(|| format!("header-{i}"))
                .when(
                    self.menu.as_ref().and_then(|m| m.target) == Some(menu::TargetMenu::Column(i)),
                    |d| d.bg(p.selected),
                )
                .border_r_1()
                .border_color(p.grid)
                .hover(move |s| s.bg(p.hover))
                .text_size(px(ui::FONT_SIZE))
                .line_height(px(15.))
                .font_weight(FontWeight::MEDIUM)
                .child(name)
                .child(
                    div()
                        .truncate()
                        .text_color(p.dim)
                        .font_weight(FontWeight::NORMAL)
                        .text_size(px(10.5))
                        .line_height(px(13.))
                        .child(c.ty.clone()),
                )
                .child(
                    div()
                        .absolute()
                        .right_0()
                        .w(px(7.))
                        .h_full()
                        .debug_selector(|| format!("resize-{i}"))
                        .when(self.resize_column == Some(i), |d| {
                            d.border_r_2().border_color(p.blue)
                        })
                        .cursor(CursorStyle::ResizeColumn)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                                cx.stop_propagation();
                                if !s.finish_edit(true, w, cx) {
                                    return;
                                }
                                s.focus.focus(w, cx);
                                s.resize_column = Some(i);
                                for (_, key, size) in s.layout_columns(width) {
                                    s.settings.widths.insert(key, size);
                                }
                                if e.click_count > 1 {
                                    let size = fit_column(&s.tab().data, i, w);
                                    s.settings.widths.insert(k.clone(), size);
                                    s.persist(cx);
                                } else {
                                    s.drag = Some(Drag::Column(
                                        k.clone(),
                                        cell_width,
                                        e.position.x.into(),
                                    ))
                                }
                                cx.notify();
                            }),
                        ),
                );
            header = header.child(menu::context(
                cell.cursor_pointer().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                        cx.stop_propagation();
                        s.action(
                            if e.modifiers.shift {
                                ExtendSort(i)
                            } else {
                                Sort(i)
                            },
                            w,
                            cx,
                        );
                    }),
                ),
                menu::TargetMenu::Column(i),
                cx,
            ));
        }
        let row_count = self.grid_row_count();
        let mut grid = uniform_list(
            ("rows", tab.id),
            row_count,
            cx.processor(move |s, range: std::ops::Range<usize>, w, cx| {
                range.map(|r| s.record(r, &columns, w, cx)).collect()
            }),
        )
        .track_scroll(&tab.scroll)
        .flex_1()
        .w_full()
        .min_h_0();
        // Nested scroll views must not reinterpret the other axis's wheel delta.
        grid.style().restrict_scroll_to_axis = Some(true);
        let scroll = tab.scroll.clone();
        let count = row_count as f32;
        let rh = self.settings.row_height();
        let horizontal = self.horizontal_scrollbar(&tab.horizontal, total, width, cx);
        // Only shorten the vertical track. The rows extend behind both scrollbars.
        let inset = if horizontal.is_some() {
            HORIZONTAL_RAIL
        } else {
            0.
        };
        let rail = div()
            .debug_selector(|| "grid-scrollbar".into())
            .absolute()
            .top(px(HEADER_HEIGHT))
            .bottom(px(inset))
            .right_0()
            .w(px(11.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                    s.drag = Some(Drag::Rows(inset));
                    s.scroll_rows(e.position.y, inset);
                    cx.notify()
                }),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, _| {
                        let h = f32::from(b.size.height);
                        let viewport = h + inset;
                        let full = rh * count;
                        let Some(thumb) = thumb_size(h, viewport, full) else {
                            return;
                        };
                        let offset = -f32::from(scroll.0.borrow().base_handle.offset().y);
                        let y = (offset / (full - viewport)).clamp(0., 1.) * (h - thumb);
                        w.paint_quad(scroll_thumb(
                            point(b.left() + px(3.), b.top() + px(y)),
                            size(px(6.), px(thumb)),
                        ));
                    },
                )
                .size_full(),
            );
        let refresh = self.refresh_indicator(HEADER_HEIGHT, width, cx);
        col()
            .flex_1()
            .relative()
            .child(
                div()
                    .size_full()
                    .id(("data", tab.id))
                    .overflow_x_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&tab.horizontal)
                    .child(
                        col()
                            .flex_none()
                            .w(px(total))
                            .h_full()
                            .child(header)
                            .child(grid)
                            .when(row_count == 0 && refresh.is_none(), |r| {
                                r.child(
                                    row()
                                        .absolute()
                                        .top(px(HEADER_HEIGHT + 20.))
                                        .w_full()
                                        .justify_center()
                                        .text_color(p.dim)
                                        .child(if out.page.filters.is_empty() {
                                            "No data"
                                        } else {
                                            "No matching rows"
                                        }),
                                )
                            }),
                    ),
            )
            .child(rail)
            .children(horizontal)
            .children(refresh)
    }

    fn record(
        &self,
        index: usize,
        cols: &[(usize, String, f32)],
        w: &Window,
        cx: &Cx,
    ) -> AnyElement {
        let p = self.theme;
        let tab = self.tab();
        let out = &tab.data;
        let draft = self.edit.as_ref().or(tab.row_draft.as_ref());
        let adding = draft.is_some_and(|d| d.row.is_none());
        let row_index = index.checked_sub(usize::from(adding));
        let editing = draft.filter(|d| d.row == row_index);
        let number = row_index.map(|r| out.page.index * out.page.size + r + 1);
        let selected = tab
            .selected
            .filter(|(r, _)| Some(*r) == row_index && draft.is_none());
        let pending = tab.batch.as_ref().and_then(|b| b.pending.get(&index));
        let deleting = matches!(pending, Some(batch::Change::Delete));
        let checked = tab
            .batch
            .as_ref()
            .is_some_and(|b| b.selected.contains(&index));
        let current = editing.is_some()
            || if tab.batch.is_some() {
                checked
            } else {
                selected.is_some()
            };
        let color = move |dark, light| rgb(if p.dark { dark } else { light });
        let accent = color(0x59a9ff, 0x1177fa);
        let row_fill = color(0x233d60, 0xe4f0ff);
        let border = if editing.is_some() {
            color(0x375a80, 0xb5d5ff)
        } else {
            p.grid
        };
        let mut line = row()
            .id(("grid-row", index))
            .debug_selector(|| format!("row-{index}"))
            .when(editing.is_some(), |r| {
                r.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            })
            .h(px(self.settings.row_height()))
            .w_full()
            .relative()
            .border_b_1()
            .border_color(border)
            .bg(if deleting {
                color(0x522d36, 0xffe1e3)
            } else if editing.is_some() {
                row_fill
            } else if current {
                color(0x253449, 0xeff6ff)
            } else if index % 2 == 1 {
                p.alt
            } else {
                p.bg
            });
        let mut gutter = row()
            .relative()
            .flex_none()
            .w(px(GUTTER))
            .h_full()
            .gap(px(3.))
            .justify_center()
            .text_size(px(if editing.is_some() { 11. } else { 12. }))
            .text_color(if current {
                accent
            } else {
                color(0x9ca5b8, 0x9096a1)
            })
            .bg(if current {
                row_fill
            } else {
                color(0x222630, 0xf7f8fa)
            })
            .border_r_1()
            .border_color(border)
            .when(current, |r| {
                r.child(div().absolute().left_0().h_full().w(px(3.)).bg(accent))
            })
            .when(editing.is_some(), |r| {
                r.child(icon(
                    if number.is_none() { "plus" } else { "pencil" },
                    12.,
                    accent,
                ))
            })
            .when_some(number.filter(|_| tab.batch.is_none()), |r, n| {
                r.child(n.to_string())
            });
        if tab.batch.is_some() {
            gutter = gutter
                .child(
                    ui::checkbox(p, checked, false)
                        .id(("batch-check", index))
                        .tooltip(ui::tip(
                            p,
                            if checked {
                                "Deselect row"
                            } else {
                                "Select row"
                            },
                        )),
                )
                .debug_selector(|| format!("batch-row-{index}"))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                        cx.stop_propagation();
                        s.action(Batch(batch::Cmd::Toggle(index, e.modifiers.shift)), w, cx)
                    }),
                );
        } else if let Some(r) = row_index
            && editing.is_none()
        {
            let first = cols[0].0;
            gutter = hit(
                gutter,
                if out.editable.is_some() {
                    Edit(Some(r), first)
                } else {
                    PickCell(r, first)
                },
                cx,
            );
            gutter = gutter.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |s, _, w, cx| {
                    s.open_context(menu::TargetMenu::Cell(r, first), w, cx)
                }),
            );
        }
        line = line.child(gutter);
        for &(i, _, width) in cols {
            let active = self.edit.is_some() && editing.is_some_and(|d| d.active == i);
            let invalid = editing.is_some_and(|d| d.error.as_ref().is_some_and(|e| e.column == i));
            let staged = match pending {
                Some(batch::Change::Update(values)) => values.get(&i),
                _ => None,
            };
            let picked = !deleting && selected.is_some_and(|(_, c)| c == i);
            let field = editing.map(|d| &d.fields[i]);
            let changed = field.is_some_and(|f| f.dirty(cx));
            let writable = self.edit.is_some() && field.is_some_and(|f| f.writable);
            // The editor and focus ring are painted inside the same cell. Never change
            // its padding, flex basis or grid lines as focus moves.
            let mut cell = row()
                .relative()
                .flex_none()
                .w(px(width))
                .h_full()
                .px(px(PADDING))
                .overflow_hidden()
                .border_r_1()
                .border_color(border)
                .when(picked, |r| r.bg(color(0x243f62, 0xe2efff)))
                .when(staged.is_some(), |r| r.bg(color(0x514322, 0xffedb2)))
                .when(active, |r| r.bg(color(0x192c43, 0xffffff)))
                .when(editing.is_some() && !writable, |r| {
                    r.text_color(color(0xa8c4e3, 0x557394))
                });
            if let Some(f) = field
                && active
            {
                let meta = &out.editable.as_ref().unwrap().fields[i];
                let options = !out.cols[i].enum_values.is_empty();
                let can_null = meta.nullable && !(meta.linked && row_index.is_none());
                cell = cell.pr(px(
                    (if options { 20. } else { 0. }) + (if can_null { 22. } else { 5. })
                ));
                let expanded = f.input.read(cx).expanded_cell();
                let panel = if expanded {
                    let text = cell_preview(f.input.read(cx).value.clone());
                    cell = cell.child(div().truncate().child(text));
                    Some(
                        col()
                            .w(px(380.))
                            .p(px(10.))
                            .gap(px(8.))
                            .debug_selector(|| "multiline-editor".into())
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(out.cols[i].name.clone()),
                            )
                            .child(
                                field_box(p, &f.input)
                                    .flex_none()
                                    .h(px(120.))
                                    .border_color(accent),
                            )
                            .child(
                                row()
                                    .child(
                                        div()
                                            .text_color(p.dim)
                                            .text_size(px(11.))
                                            .child("Shift + Enter for a new line"),
                                    )
                                    .child(gap())
                                    .child(btn(p, "", "Cancel", Cancel, cx))
                                    .child(
                                        primary("Save", Submit, cx)
                                            .debug_selector(|| "multiline-save".into()),
                                    ),
                            ),
                    )
                } else {
                    cell = cell.child(gap().h_full().child(f.input.clone()));
                    f.temporal
                        .map(|kind| self.temporal_picker(kind, f.value(cx), cx))
                };
                if let Some(panel) = panel {
                    let bounds = Bounds::new(
                        Point::default(),
                        size(px(width), px(self.settings.row_height())),
                    );
                    // A calendar cannot always fit above or below a row in a short window.
                    let (corner, offset) = if f.temporal.is_some_and(|kind| kind.has_date())
                        && w.viewport_size().height < px(700.)
                    {
                        (Anchor::TopRight, point(px(4.), px(0.)))
                    } else {
                        (Anchor::BottomLeft, point(px(0.), px(4.)))
                    };
                    cell = cell.child(
                        div().absolute().top_0().left_0().child(deferred(
                            anchored()
                                .position_mode(AnchoredPositionMode::Local)
                                .attach(bounds, corner)
                                .offset(offset)
                                .snap_to_window_with_margin(px(6.))
                                .child(
                                    panel
                                        .occlude()
                                        .bg(p.bar)
                                        .text_color(p.ink)
                                        .border_1()
                                        .border_color(p.line)
                                        .rounded(px(9.))
                                        .shadow_lg()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_scroll(|_, _, cx| cx.stop_propagation()),
                                ),
                        )),
                    );
                }
                if can_null {
                    let (symbol, hint) = if f.value(cx).is_some() {
                        ("circle-slash", "Set to NULL")
                    } else if f.dirty(cx) {
                        ("undo-2", "Restore original value")
                    } else {
                        ("undo-2", "Use empty value")
                    };
                    cell = cell.child(hit(
                        row()
                            .absolute()
                            .id("cell-null")
                            .tooltip(ui::tip(p, hint))
                            .right(px(if options { 21. } else { 4. }))
                            .size(px(19.))
                            .rounded(px(4.))
                            .justify_center()
                            .hover(move |r| r.bg(p.hover))
                            .child(icon(symbol, 13., p.dim)),
                        CellValue(None),
                        cx,
                    ));
                }
                if options {
                    cell = cell.child(hit(
                        row()
                            .absolute()
                            .id("cell-enum")
                            .tooltip(ui::tip(p, "Choose a value"))
                            .hover(move |d| d.bg(p.hover))
                            .debug_selector(|| format!("enum-picker-{i}"))
                            .right(px(3.))
                            .h_full()
                            .w(px(18.))
                            .justify_center()
                            .child(icon("chevron-down", 13., accent)),
                        CellChoices,
                        cx,
                    ));
                }
            } else {
                let (text, null) = if let Some(value) = staged {
                    (
                        value.clone().unwrap_or_else(|| "NULL".into()),
                        value.is_none(),
                    )
                } else if let Some(f) = field
                    && (changed || row_index.is_none())
                {
                    match f.value(cx) {
                        Some(s) => (s.to_owned(), false),
                        None => (f.input.read(cx).hint.clone(), true),
                    }
                } else {
                    let r = row_index.unwrap();
                    (out.visible(r, i), out.rows[r][i].is_none())
                };
                cell = if !null
                    && let Some(member) = out.cols[i].enum_values.iter().position(|v| v == &text)
                {
                    let colors = [
                        (0x75e7b6, 0x138556, 0x1b4038, 0xe2f7ed, 0x18ad70),
                        (0xffbf64, 0xb16a02, 0x433527, 0xfff2da, 0xf29c1c),
                        (0xc9a3ff, 0x8350c4, 0x39304f, 0xf0eaff, 0x9a67e8),
                        (0x8dc4ff, 0x1c5caa, 0x203b60, 0xe5efff, 0x4088cc),
                    ];
                    let (a, b, c, d, e) = colors[member % colors.len()];
                    cell.child(
                        row()
                            .debug_selector(|| format!("enum-badge-{index}-{i}"))
                            .gap(px(5.))
                            .px(px(8.))
                            .h(px(18.))
                            .rounded_full()
                            .text_size(px(11.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color(a, b))
                            .bg(color(c, d))
                            .child(dot(color(a, e), 6.))
                            .child(cell_preview(text)),
                    )
                } else {
                    cell.child(
                        div()
                            .truncate()
                            .when(null, |s| s.italic().text_color(p.dim))
                            .child(cell_preview(text)),
                    )
                };
                if writable {
                    cell = cell.cursor_text().on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, _, w, cx| {
                            cx.stop_propagation();
                            s.focus_cell(i, w, cx)
                        }),
                    );
                } else if let Some(r) = row_index
                    && editing.is_none()
                {
                    cell = cell
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                                cx.stop_propagation();
                                s.action(
                                    if e.click_count >= 2 && s.tab().batch.is_none() {
                                        Inline(r, i)
                                    } else {
                                        PickCell(r, i)
                                    },
                                    w,
                                    cx,
                                );
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |s, _, w, cx| {
                                s.open_context(menu::TargetMenu::Cell(r, i), w, cx)
                            }),
                        );
                }
            }
            if picked || active || invalid {
                cell = cell.child(
                    div()
                        .absolute()
                        .inset_0()
                        .border(px(if picked { 1.5 } else { 2. }))
                        .border_color(if invalid { rgb(0xed655d) } else { accent }),
                );
            }
            if changed {
                cell = cell.child(
                    div()
                        .absolute()
                        .right(px(2.))
                        .top(px(2.))
                        .size(px(6.))
                        .rounded(px(1.))
                        .bg(rgb(0xec9d2a)),
                );
            }
            line = line.child(
                cell.id(("cell", i))
                    .debug_selector(|| format!("cell-{index}-{i}"))
                    .when(writable, |r| {
                        r.hover(|s| if active { s } else { s.bg(p.input) })
                    }),
            );
        }
        line.into_any_element()
    }
    fn inspector(&self, width: f32, cx: &Cx) -> Div {
        let p = self.theme;
        let t = self.tab();
        let out = &t.data;
        let (r, active) = t
            .selected
            .filter(|(r, _)| *r < out.rows.len())
            .unwrap_or((0, 0));
        let index = r + out.page.index * out.page.size;
        let idle = self.active_busy().is_none();
        let header = row()
            .flex_none()
            .h(px(32.))
            .px(px(8.))
            .bg(p.head)
            .border_b_1()
            .border_color(p.grid)
            .child(btn(
                p,
                "",
                &format!("Row {} / {}", index + 1, out.total),
                GoToRow,
                cx,
            ))
            .child(gap())
            .child(
                btn(
                    p,
                    "chevron-left",
                    "",
                    if idle && index > 0 {
                        JumpRow(index - 1)
                    } else {
                        Noop
                    },
                    cx,
                )
                .debug_selector(|| "inspect-prev".into())
                .tooltip(ui::tip(p, "Previous row")),
            )
            .child(
                btn(
                    p,
                    "chevron-right",
                    "",
                    if idle && index + 1 < out.total {
                        JumpRow(index + 1)
                    } else {
                        Noop
                    },
                    cx,
                )
                .debug_selector(|| "inspect-next".into())
                .tooltip(ui::tip(p, "Next row")),
            )
            .child(ui::icon_btn(p, "x", "Close Row Inspector", InspectRow, cx));
        let mut fields = col()
            .flex_1()
            .id(("inspector-fields", t.id))
            .overflow_y_scroll();
        for (i, column) in out.cols.iter().enumerate() {
            let raw = out.rows[r][i].as_deref();
            let value = if raw == Some("") {
                "Empty string".into()
            } else {
                out.visible(r, i)
            };
            let cell = col()
                .flex_none()
                .px(px(14.))
                .py(px(5.))
                .gap(px(4.))
                .border_b_1()
                .border_color(p.grid)
                .when(i == active, |c| c.bg(p.selected))
                .child(
                    row()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .when(column.key, |d| d.child(icon("key-round", 12., p.blue)))
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(column.name.clone()),
                        )
                        .child(
                            div()
                                .max_w(px(width * 0.42))
                                .truncate()
                                .text_color(p.dim)
                                .child(column.ty.clone()),
                        )
                        .child(
                            ui::icon_btn(p, "copy", "Copy value", CopyInspected(r, i), cx)
                                .id(("copy-inspected", i))
                                .h(px(22.))
                                .debug_selector(|| format!("inspect-copy-{i}")),
                        ),
                )
                .child(
                    div()
                        .text_size(px(ui::FONT_SIZE))
                        .whitespace_normal()
                        .text_color(if raw.is_none_or(str::is_empty) {
                            p.dim
                        } else {
                            p.ink
                        })
                        .child(value),
                );
            fields = fields.child(hit(cell, PickCell(r, i), cx));
        }
        col()
            .debug_selector(|| "row-inspector".into())
            .flex_none()
            .w(px(width))
            .h_full()
            .bg(p.bg)
            .border_l_1()
            .border_color(p.line)
            .child(header)
            .child(fields)
    }

    pub(super) fn grid(&self, width: f32, cx: &Cx) -> Div {
        let tab = self.tab();
        let out = &tab.data;
        let p = self.theme;
        if tab.structure {
            return self.structure(width, cx);
        }
        let activity = self.result_activity();
        let mut root = col()
            .flex_1()
            .bg(p.bg)
            .capture_any_mouse_down(cx.listener(|s, _, w, cx| {
                if s.edit.is_none() && s.limit_input.is_none() {
                    s.focus.focus(w, cx);
                }
            }))
            .child(self.result_bar(width, activity, cx));
        if !tab.results.is_empty() {
            root = root.child(self.result_tabs(cx));
        }
        if let Some(f) = &tab.filter
            && !tab.messages
        {
            let compact = width < 740.;
            let has_term = f.has_term(cx);
            let can_apply = self.active_busy().is_none() && f.changed(&out.page.filters, cx);
            let connector = |index: usize, join: FilterJoin| {
                btn(p, "", join.label(), ToggleFilterJoin(index), cx)
                    .id(("filter-join", index))
                    .debug_selector(|| format!("filter-join-{index}"))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.blue)
                    .px(px(5.))
                    .bg(p.head)
                    .child(icon("chevrons-down-up", 11., p.dim))
            };
            let pin = |join: FilterJoin| {
                btn(
                    p,
                    if compact { "" } else { "plus" },
                    join.label(),
                    if has_term { PinFilter(join) } else { Noop },
                    cx,
                )
                .id(join.label())
                .debug_selector(move || {
                    if join == FilterJoin::And {
                        "filter-pin".into()
                    } else {
                        "filter-or".into()
                    }
                })
                .px(px(if compact { 4. } else { 7. }))
            };
            if !f.pinned.is_empty() {
                let mut chips = row()
                    .id("pinned-filters")
                    .overflow_x_scroll()
                    .flex_none()
                    .h(px(30.))
                    .gap(px(6.))
                    .px(px(14.))
                    .pt(px(4.));
                for (i, term) in f.pinned.iter().enumerate() {
                    if i > 0 {
                        chips = chips.child(connector(i, term.join));
                    }
                    let name = term
                        .field
                        .and_then(|j| out.cols.get(j))
                        .map_or("All columns", |c| c.name.as_str());
                    let text = format!("{name} {} {}", term.op.label().to_lowercase(), term.value);
                    chips = chips.child(hit(
                        row()
                            .flex_none()
                            .id(("filter-chip", i))
                            .tooltip(ui::tip(p, "Remove filter"))
                            .debug_selector(|| format!("filter-chip-{i}"))
                            .rounded(px(5.))
                            .h(px(24.))
                            .px(px(8.))
                            .gap(px(6.))
                            .text_color(p.blue)
                            .bg(p.selected)
                            .text_size(px(12.))
                            .child(div().max_w(px(245.)).truncate().child(text))
                            .child(icon("x", 12., p.blue)),
                        UnpinFilter(i),
                        cx,
                    ));
                }
                root = root.child(chips);
            }
            let label = f
                .field
                .and_then(|i| out.cols.get(i))
                .map_or("All columns", |c| c.name.as_str());
            root = root.child(
                row()
                    .h(px(38.))
                    .flex_none()
                    .px(px(if compact { 8. } else { 16. }))
                    .gap(px(if compact { 4. } else { 8. }))
                    .border_b_1()
                    .border_color(p.grid)
                    .when_else(
                        f.pinned.is_empty(),
                        |d| d.child(icon("search", 14., p.dim)),
                        |d| d.child(connector(f.pinned.len(), f.join)),
                    )
                    .child(
                        btn(p, "", label, FilterMenu, cx)
                            .max_w(px(if compact { 105. } else { 165. }))
                            .overflow_hidden()
                            .bg(p.input)
                            .border_1()
                            .border_color(p.line)
                            .child(icon("chevron-down", 13., p.dim)),
                    )
                    .when(f.field.is_some(), |r| {
                        r.child(
                            btn(p, "", f.op.label(), OperatorMenu, cx)
                                .debug_selector(|| "filter-op".into())
                                .bg(p.input)
                                .border_1()
                                .border_color(p.line)
                                .child(icon("chevron-down", 13., p.dim)),
                        )
                    })
                    .child(
                        gap()
                            .debug_selector(|| "filter-input".into())
                            .h(px(28.))
                            .when(f.op.needs_value(), |d| d.child(f.input.clone())),
                    )
                    .child(pin(FilterJoin::And))
                    .child(pin(FilterJoin::Or))
                    .child(
                        primary("Apply", if can_apply { ApplyFilter } else { Noop }, cx)
                            .debug_selector(|| "filter-apply".into())
                            .when(!can_apply, |d| d.opacity(0.45).cursor_default()),
                    )
                    .child(ui::icon_btn(p, "x", "Clear filters", ClearFilter, cx)),
            );
        }
        let empty = tab.error.is_empty() && out.executed.is_empty();
        if empty {
            let (selector, glyph, message) = if let Some(label) = activity {
                ("result-loading", ui::spinner(p).size(px(22.)), label)
            } else if tab.table.is_some() {
                let hint = if self.profile().online {
                    "Refresh to load data"
                } else {
                    "Connect to load data"
                };
                ("table-empty", icon("table-2", 26., p.dim), hint)
            } else {
                (
                    "result-empty",
                    icon("square-terminal", 26., p.dim),
                    "Run a query to see results here",
                )
            };
            root = root.child(
                col()
                    .debug_selector(move || selector.into())
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap(px(10.))
                    .text_color(p.dim)
                    .child(glyph)
                    .child(message),
            );
        } else if tab.messages || out.cols.is_empty() {
            let (message, sql, color) = if !tab.error.is_empty() {
                let editor = tab.editor.read(cx);
                let message = if let Some(r) = &editor.diagnostic {
                    let before = &editor.value[..r.start];
                    let line = before.bytes().filter(|&b| b == b'\n').count() + 1;
                    let column = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
                    format!("Line {line}, column {column} · {}", tab.error)
                } else {
                    tab.error.clone()
                };
                (message, tab.error_sql.as_str(), rgb(0xe75463))
            } else {
                (
                    format!("Query completed. {} in {:.1} ms", out.info, out.elapsed),
                    out.executed.as_str(),
                    p.green,
                )
            };
            root = root.child(
                col()
                    .flex_1()
                    .id("result-messages")
                    .overflow_y_scroll()
                    .px(px(20.))
                    .py(px(16.))
                    .gap(px(12.))
                    .whitespace_normal()
                    .child(div().flex_none().text_color(color).child(message))
                    .child(ui::sql_code(p, sql, 12.)),
            );
        } else {
            if tab.inspect && !out.rows.is_empty() && self.edit.is_none() {
                let pane = if width < 600. {
                    width
                } else {
                    (width * 0.35).clamp(285., 440.)
                };
                root = root.child(
                    row()
                        .items_stretch()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .overflow_hidden()
                        .when(width > pane, |d| d.child(self.records(width - pane, cx)))
                        .child(self.inspector(pane, cx))
                        .when(width <= pane, |d| {
                            d.relative().children(self.refresh_indicator(32., pane, cx))
                        }),
                );
            } else {
                root = root.child(self.records(width, cx));
            }
        }
        if let Some(error) = self.edit.as_ref().and_then(|e| e.error.as_ref()) {
            let c = if p.dark { rgb(0xffafab) } else { rgb(0xc92f3c) };
            root = root.child(
                row()
                    .flex_none()
                    .gap(px(6.))
                    .px(px(12.))
                    .py(px(6.))
                    .text_color(c)
                    .bg(if p.dark { rgb(0x412a31) } else { rgb(0xffeded) })
                    .child(icon("circle-exclamation-point", 14., c))
                    .debug_selector(|| "cell-error".into())
                    .child(
                        div()
                            .flex_1()
                            .whitespace_normal()
                            .child(error.message.clone()),
                    ),
            );
        }
        if tab.log {
            root = root.child(self.sql_log(cx));
        }
        root.when(!empty || activity.is_none(), |d| {
            d.child(self.footer(activity.is_some(), cx))
        })
    }
    fn sql_log(&self, cx: &Cx) -> Div {
        let p = self.theme;
        let expanded = self.tab().log_expanded;
        let history = self
            .session()
            .map(|s| s.history.as_slice())
            .unwrap_or_default();
        let mut header = row()
            .flex_none()
            .h(px(32.))
            .gap(px(8.))
            .child(icon("scroll-text", 15., p.blue))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(if expanded {
                "SQL Log"
            } else {
                "Executed SQL"
            }));
        let mut list = col()
            .max_h(px(if expanded { 218. } else { 84. }))
            .id((
                if expanded {
                    "log-history"
                } else {
                    "log-latest"
                },
                history.first().map_or(0, |e| e.id),
            ))
            .overflow_y_scroll();
        if history.is_empty() {
            list = list.child("No SQL recorded for this database yet.");
        }
        for entry in history
            .iter()
            .take(if expanded { history.len() } else { 1 })
        {
            let meta = row()
                .gap(px(6.))
                .min_w_0()
                .text_size(px(11.5))
                .text_color(p.dim)
                .child(if entry.error.is_some() {
                    icon("circle-exclamation-point", 13., rgb(0xeb5963))
                } else {
                    icon("circle-check", 13., p.green)
                })
                .child(div().truncate().child(format!(
                    "{} · {:.1} ms",
                    entry.time.split_whitespace().last().unwrap_or(""),
                    entry.ms
                )));
            let copy = ui::icon_btn(
                p,
                "copy",
                "Copy executed SQL",
                Copy(entry.statement().into()),
                cx,
            )
            .id(("log-copy", entry.id))
            .debug_selector(|| format!("copy-log-{}", entry.id));
            if expanded {
                list = list.child(
                    row()
                        .flex_none()
                        .h(px(29.))
                        .gap(px(8.))
                        .border_t_1()
                        .border_color(p.line)
                        .child(meta)
                        .child(copy),
                );
            } else {
                header = header.child(meta).child(gap()).child(copy);
            }
            list = list.child(
                ui::sql_code(p, entry.statement(), 12.)
                    .whitespace_normal()
                    .pb(px(4.)),
            );
            if let Some(error) = &entry.error {
                list = list.child(
                    div()
                        .flex_none()
                        .whitespace_normal()
                        .text_color(rgb(0xeb5963))
                        .child(error.clone()),
                );
            }
        }
        if expanded || history.is_empty() {
            header = header.child(gap());
        }
        col()
            .flex_none()
            .max_h(relative(if expanded { 0.55 } else { 0.36 }))
            .debug_selector(|| "sql-log".into())
            .text_size(px(12.))
            .bg(p.bar)
            .border_t_1()
            .border_color(p.line)
            .pl(px(16.))
            .pr(px(10.))
            .pt(px(3.))
            .pb(px(6.))
            .child(
                header.child(
                    row()
                        .child(
                            btn(
                                p,
                                if expanded {
                                    "chevron-down"
                                } else {
                                    "chevron-up"
                                },
                                "",
                                ExpandLog,
                                cx,
                            )
                            .tooltip(ui::tip(
                                p,
                                if expanded {
                                    "Collapse SQL log"
                                } else {
                                    "Expand SQL log"
                                },
                            )),
                        )
                        .child(ui::icon_btn(p, "x", "Close SQL log", Log, cx)),
                ),
            )
            .child(list)
    }
}
