use super::*;

impl Workspace {
    fn result_bar(&self, width: f32, cx: &Cx) -> Div {
        let t = self.tab();
        let p = self.theme;
        let out = &t.data;
        let error = !t.error.is_empty();
        let section = |name: &str, icon_name: &str, selected: bool, a: Action| {
            let c = if selected { p.blue } else { p.dim };
            hit(
                row()
                    .h_full()
                    .px(px(4.))
                    .mx(px(5.))
                    .gap(px(6.))
                    .text_color(c)
                    .when(selected, |d| d.border_b_2().border_color(c))
                    .child(icon(icon_name, 15., c))
                    .child(name.to_string()),
                a,
                cx,
            )
        };
        let bar = row()
            .h(px(42.))
            .px(px(11.))
            .bg(p.bar)
            .flex_none()
            .border_b_1()
            .border_color(p.line)
            .overflow_hidden();
        if t.table.is_some() {
            let compact = width < 845.;
            let label = |s: &'static str| if compact { "" } else { s };
            return bar
                .child(section("Data", "table-2", !t.structure, Design(false)))
                .child(section(
                    "Structure",
                    "table-properties",
                    t.structure,
                    Design(true),
                ))
                .child(vline(p))
                .child(btn(p, "list-filter", label("Filter"), Filter(None), cx))
                .child(btn(
                    p,
                    "arrow-down-wide-narrow",
                    label("Sort"),
                    SortMenu,
                    cx,
                ))
                .child(btn(p, "columns-3", label("Columns"), Columns, cx))
                .child(btn(p, "square-terminal", label("View SQL"), ViewSql, cx))
                .child(gap())
                .child(self.transaction(compact, cx))
                .child(btn(p, "scroll-text", "", Log, cx))
                .child(btn(p, "download", "", Export, cx));
        }
        let label = if self.busy.is_some() {
            "Running…".into()
        } else if error {
            "Error".into()
        } else if out.executed.is_empty() {
            "Ready".into()
        } else {
            format!("{} rows  ·  {:.1} ms", out.rows.len(), out.elapsed)
        };
        bar.child(section("Results", "table-2", !t.messages, Messages(false)))
            .child(section(
                "Messages",
                "text-align-start",
                t.messages,
                Messages(true),
            ))
            .child(vline(p))
            .child(
                row()
                    .gap(px(7.))
                    .ml(px(5.))
                    .text_size(px(12.))
                    .text_color(p.dim)
                    .child(icon(
                        if error {
                            "circle-exclamation-point"
                        } else {
                            "circle-check"
                        },
                        14.,
                        if error { rgb(0xe9505f) } else { p.green },
                    ))
                    .child(label),
            )
            .child(gap())
            .child(btn(p, "search", "", Filter(None), cx))
            .child(btn(p, "list-filter", "", Columns, cx))
            .child(btn(p, "download", "", Export, cx))
            .child(btn(p, "scroll-text", "", Log, cx))
            .child(vline(p))
            .child(btn(
                p,
                if t.expanded { "minimize" } else { "maximize" },
                "",
                Full,
                cx,
            ))
    }
    pub(super) fn editing_row(&self) -> Option<usize> {
        let dialog = self.dialog.as_ref()?;
        if let Form::Row(Some(r)) = dialog.kind
            && dialog.option
        {
            Some(r)
        } else {
            None
        }
    }
    fn footer(&self, cx: &Cx) -> Div {
        if let Some(r) = self.editing_row() {
            let p = self.theme;
            let d = self.dialog.as_ref().unwrap();
            return row().h(px(38.)).px(px(14.)).flex_none().gap(px(9.)).bg(p.head).border_t_1().border_color(p.line)
                .child(btn(p,"check","Apply",Submit,cx)).child(btn(p,"x","Cancel",Cancel,cx))
                .child(vline(p)).child(div().truncate().text_color(if d.error.is_empty(){p.dim}else{rgb(0xef6666)})
                .child(if d.error.is_empty(){format!("Editing row {}   ·   Tab to move    Enter to save    Esc to cancel",r+1)}else{d.error.clone()}));
        }
        let p = self.theme;
        let t = self.tab();
        let out = &t.data;
        let page = &out.page;
        let size = page.size.max(1);
        let total = out.total;
        let count = if out.source.is_empty() {
            1
        } else {
            total.div_ceil(size).max(1)
        };
        let first = page.index * size;
        let last = first + out.rows.len();
        let left = page.index > 0;
        let right = page.index + 1 < count;
        let enabled = out.table.is_some();
        let edit = t.selected.filter(|_| enabled);
        let button = |name: &str, action| btn(p, name, "", action, cx).px(px(6.));
        row()
            .h(px(38.))
            .flex_none()
            .px(px(11.))
            .bg(p.head)
            .text_color(p.dim)
            .text_size(px(12.))
            .border_t_1()
            .border_color(p.line)
            .child(button("plus", if enabled { Edit(None, 0) } else { Noop }))
            .child(button(
                "check",
                edit.map_or(Noop, |(r, c)| Edit(Some(r), c)),
            ))
            .child(button("x", edit.map_or(Noop, |(r, _)| Delete(r))))
            .child(vline(p))
            .child(button("refresh-cw", Refresh))
            .child(vline(p))
            .child(if total > 0 {
                format!("{} – {}  /  {} rows", first + 1, last, total)
            } else {
                "0 rows".into()
            })
            .child(gap())
            .when(!out.source.is_empty(), |d| {
                d.child(
                    btn(p, "", &format!("{} per page", page.size), PageMenu, cx).child(icon(
                        "chevron-down",
                        12.,
                        p.dim,
                    )),
                )
            })
            .child(vline(p))
            .child(button("chevrons-left", if left { Page(0) } else { Noop }))
            .child(button(
                "chevron-left",
                if left { Page(page.index - 1) } else { Noop },
            ))
            .child(
                div()
                    .px(px(7.))
                    .child(format!("{} / {}", page.index + 1, count)),
            )
            .child(button(
                "chevron-right",
                if right { Page(page.index + 1) } else { Noop },
            ))
            .child(button(
                "chevrons-right",
                if right { Page(count - 1) } else { Noop },
            ))
    }
    pub(super) fn scroll_rows(&self, y: Pixels) {
        let tab = self.tab();
        let bounds = tab.scroll.0.borrow().base_handle.bounds();
        let fraction = ((y - bounds.top() - px(8.)) / (bounds.size.height - px(16.)).max(px(1.)))
            .clamp(0., 1.);
        let row_height = if self.settings.dense { 28. } else { 37.5 };
        let visible = f32::from(bounds.size.height) / row_height;
        let index = (fraction * (tab.data.rows.len() as f32 - visible).max(0.)).round() as usize;
        tab.scroll.scroll_to_item_strict(index, ScrollStrategy::Top);
    }
    fn layout_columns(&self, width: f32) -> Vec<(usize, String, f32)> {
        let t = self.tab();
        let out = &t.data;
        let mut cols: Vec<_> = out
            .cols
            .iter()
            .enumerate()
            .filter(|(i, _)| !t.hidden.contains(i))
            .map(|(i, c)| {
                let key = format!(
                    "{}:{}:{}:{i}",
                    t.target.key(),
                    t.table.as_deref().unwrap_or("query"),
                    c.name
                );
                let base = match c.name.as_str() {
                    "id" => 106.,
                    "customer_name" => 172.,
                    "total_amount" => 152.,
                    "status" => 148.,
                    "payment_method" => 183.,
                    "created_at" => 235.,
                    _ => ((c.name.len().max(c.ty.len()).max(
                        out.rows
                            .iter()
                            .take(50)
                            .filter_map(|r| r[i].as_ref().map(|s| s.chars().count()))
                            .max()
                            .unwrap_or(0),
                    ) as f32)
                        * 7.7
                        + 46.)
                        .clamp(108., 330.),
                };
                let size = self.settings.widths.get(&key).copied().unwrap_or(base);
                (i, key, size)
            })
            .collect();
        let extra = (width - 52. - cols.iter().map(|c| c.2).sum::<f32>()).max(0.)
            / cols.len().max(1) as f32;
        for (_, _, size) in &mut cols {
            *size += extra
        }
        cols
    }
    fn records(&self, width: f32, cx: &Cx) -> Div {
        let p = self.theme;
        let tab = self.tab();
        let out = &tab.data;
        let columns = self.layout_columns(width);
        let total = 52. + columns.iter().map(|c| c.2).sum::<f32>();
        let mut header = row()
            .h(px(46.))
            .flex_none()
            .bg(p.head)
            .border_b_1()
            .border_color(p.grid)
            .child(div().w(px(52.)).h_full().border_r_1().border_color(p.grid));
        for &(i, ref key, cell_width) in &columns {
            let c = &out.cols[i];
            let mut name = row()
                .gap(px(5.))
                .child(div().truncate().child(c.name.clone()));
            if c.key {
                name = name.child(icon("key-round", 12., rgb(0xf4af27)))
            }
            if let Some((idx, desc)) = out.page.sort
                && idx == i
            {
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
                .px(px(17.))
                .border_r_1()
                .border_color(p.grid)
                .hover(move |s| s.bg(p.hover))
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .child(name)
                .child(
                    div()
                        .truncate()
                        .text_color(p.dim)
                        .font_weight(FontWeight::NORMAL)
                        .text_size(px(10.5))
                        .child(c.ty.clone()),
                )
                .child(
                    div()
                        .absolute()
                        .right_0()
                        .w(px(7.))
                        .h_full()
                        .cursor(CursorStyle::ResizeColumn)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                if e.click_count > 1 {
                                    let data = &s.tab().data;
                                    let len = data
                                        .rows
                                        .iter()
                                        .map(|r| r[i].as_deref().unwrap_or("NULL").chars().count())
                                        .max()
                                        .unwrap_or(0);
                                    s.settings.widths.insert(
                                        k.clone(),
                                        (len.max(data.cols[i].name.len()) as f32 * 8. + 42.)
                                            .clamp(80., 650.),
                                    );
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
            header = header.child(context(
                hit(cell, Sort(i), cx),
                vec![
                    ("Sort".into(), Sort(i)),
                    ("Filter…".into(), Filter(Some(i))),
                    ("Copy Column Name".into(), Copy(c.name.clone())),
                    ("Hide Column".into(), Hide(i)),
                    ("Reset Columns".into(), ResetColumns),
                ],
                cx,
            ));
        }
        let grid = uniform_list(
            ("rows", tab.id),
            out.rows.len(),
            cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                range.map(|r| s.record(r, &columns, cx)).collect()
            }),
        )
        .track_scroll(&tab.scroll)
        .flex_1()
        .w_full()
        .min_h_0();
        let scroll = tab.scroll.clone();
        let count = out.rows.len() as f32;
        let rh = if self.settings.dense { 28. } else { 37.5 };
        let rail = div()
            .absolute()
            .top(px(46.))
            .bottom_0()
            .right_0()
            .w(px(11.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &MouseDownEvent, _, cx| {
                    s.drag = Some(Drag::Rows);
                    s.scroll_rows(e.position.y);
                    cx.notify()
                }),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, _| {
                        let h = f32::from(b.size.height);
                        let full = rh * count;
                        if full <= h || h <= 16. {
                            return;
                        }
                        let thumb = (h * h / full).max(16.);
                        let offset = -f32::from(scroll.0.borrow().base_handle.offset().y);
                        let y = (offset / (full - h)).clamp(0., 1.) * (h - thumb);
                        w.paint_quad(
                            fill(
                                Bounds::new(
                                    point(b.left() + px(3.), b.top() + px(y)),
                                    size(px(6.), px(thumb)),
                                ),
                                rgba(0x8891a576),
                            )
                            .corner_radii(px(3.)),
                        );
                    },
                )
                .size_full(),
            );
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .relative()
            .child(
                div()
                    .size_full()
                    .id(("data", tab.id))
                    .overflow_x_scroll()
                    .child(col().w(px(total)).h_full().child(header).child(grid)),
            )
            .child(rail)
    }
    fn record(&self, r: usize, cols: &[(usize, String, f32)], cx: &Cx) -> Div {
        let p = self.theme;
        let tab = self.tab();
        let out = &tab.data;
        let mut d = row()
            .h(px(if self.settings.dense { 28. } else { 37.5 }))
            .border_b_1()
            .border_color(p.grid)
            .bg(if r % 2 == 1 { p.alt } else { p.bg })
            .hover(move |s| s.bg(p.hover))
            .child(hit(
                row()
                    .h_full()
                    .w(px(52.))
                    .flex_none()
                    .justify_center()
                    .text_size(px(12.))
                    .text_color(p.dim)
                    .bg(p.alt)
                    .border_r_1()
                    .border_color(p.grid)
                    .child((out.page.index * out.page.size + r + 1).to_string()),
                Edit(Some(r), 0),
                cx,
            ));
        for &(i, _, width) in cols {
            if self.editing_row() == Some(r) {
                let f = &self.dialog.as_ref().unwrap().fields[i].1;
                let dirty = f.read(cx).value != out.rows[r][i].as_deref().unwrap_or("NULL");
                d = d.child(
                    row()
                        .flex_none()
                        .h_full()
                        .w(px(width))
                        .px(px(8.))
                        .bg(p.input)
                        .border_1()
                        .border_color(if dirty { rgb(0xf2a644) } else { p.blue })
                        .child(f.clone()),
                );
                continue;
            }
            let val = out.visible(r, i);
            let cell = row()
                .px(px(17.))
                .h_full()
                .w(px(width))
                .flex_none()
                .border_r_1()
                .border_color(p.grid)
                .overflow_hidden()
                .when(tab.selected == Some((r, i)), |d| {
                    d.bg(p.selected).border_1().border_color(p.blue)
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                        if s.editing_row().is_some() {
                            s.action(Submit, w, cx);
                            return;
                        }
                        s.focus.focus(w, cx);
                        s.tab_mut().selected = Some((r, i));
                        if e.click_count >= 2 {
                            s.action(Inline(r, i), w, cx)
                        }
                        cx.notify()
                    }),
                );
            let badge = if out.cols[i].name == "status" {
                match val.as_str() {
                    "paid" => Some((0x78ebc0, 0x138556, 0x193f38, 0xe2f7ed)),
                    "pending" => Some((0xffc068, 0xb16a02, 0x45382a, 0xfff2da)),
                    "refunded" => Some((0xcf9fff, 0x9042cc, 0x3a3150, 0xf3e8ff)),
                    _ => None,
                }
            } else {
                None
            };
            let cell = if let Some((a, b, c, e)) = badge {
                let color = rgb(if p.dark { a } else { b });
                cell.child(
                    row()
                        .gap(px(5.))
                        .px(px(8.))
                        .h(px(21.))
                        .rounded_full()
                        .text_size(px(11.8))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color)
                        .bg(rgb(if p.dark { c } else { e }))
                        .child(dot(color, 6.))
                        .child(val.clone()),
                )
            } else {
                cell.child(
                    div()
                        .truncate()
                        .when(out.rows[r][i].is_none(), |d| d.italic().text_color(p.dim))
                        .child(val.clone()),
                )
            };
            d = d.child(context(
                cell,
                vec![
                    ("Copy".into(), Copy(val)),
                    ("Edit Row…".into(), Edit(Some(r), i)),
                    ("Filter…".into(), Filter(Some(i))),
                    ("Sort".into(), Sort(i)),
                    ("Delete Row…".into(), Delete(r)),
                ],
                cx,
            ));
        }
        d
    }
    pub(super) fn grid(&self, width: f32, cx: &Cx) -> Div {
        let tab = self.tab();
        let out = &tab.data;
        let p = self.theme;
        let mut root = col().flex_1().bg(p.bg).child(self.result_bar(width, cx));
        if tab.structure {
            return root.child(self.structure(cx));
        }
        if !out.page.filter.is_empty() {
            root = root.child(
                row()
                    .px(px(12.))
                    .bg(p.selected)
                    .child(format!("Filter   {}", out.page.filter))
                    .child(btn(p, "x", "", ClearFilter, cx)),
            )
        }
        if tab.messages || out.cols.is_empty() {
            let message = if !tab.error.is_empty() {
                tab.error.clone()
            } else if out.info.is_empty() {
                "Run a query to see the results.".into()
            } else {
                out.info.clone()
            };
            root = root.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p(px(22.))
                    .whitespace_normal()
                    .text_color(if tab.error.is_empty() {
                        p.dim
                    } else {
                        rgb(0xe75463)
                    })
                    .child(message),
            );
        } else {
            root = root.child(self.records(width, cx))
        }
        if tab.log {
            let mut log = col()
                .flex_none()
                .h(px(117.))
                .bg(p.bar)
                .border_t_1()
                .border_color(p.line)
                .px(px(14.));
            let mut list = col().flex_1().id("log").overflow_y_scroll();
            if let Some(session) = self.session() {
                for entry in session.history.iter().take(16) {
                    list = list.child(hit(
                        div()
                            .whitespace_normal()
                            .py(px(5.))
                            .text_color(p.dim)
                            .font_family("Menlo")
                            .text_size(px(12.))
                            .child(entry.sql.clone()),
                        Copy(entry.sql.clone()),
                        cx,
                    ));
                }
            }
            log = log
                .child(
                    row()
                        .child("Executed SQL")
                        .child(gap())
                        .child(btn(p, "rotate-ccw-clock", "", History, cx))
                        .child(btn(p, "x", "", Log, cx)),
                )
                .child(list);
            root = root.child(log);
        }
        root.child(self.footer(cx))
    }
    pub(super) fn history_view(&self, cx: &Cx) -> Div {
        let p = self.theme;
        let mut list = col().id("history").flex_1().overflow_y_scroll();
        let q = self.history_search.read(cx).value.to_lowercase();
        if let Some(session) = self.session() {
            for log in &session.history {
                if !log.sql.to_lowercase().contains(&q) && !log.info.to_lowercase().contains(&q) {
                    continue;
                }
                list = list.child(
                    row()
                        .p(px(15.))
                        .gap(px(14.))
                        .flex_none()
                        .border_b_1()
                        .border_color(p.line)
                        .child(dot(if log.error { rgb(0xff6565) } else { p.green }, 8.))
                        .child(
                            col()
                                .flex_1()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .font_family("Menlo")
                                        .whitespace_normal()
                                        .child(log.sql.clone()),
                                )
                                .child(
                                    div()
                                        .text_color(p.dim)
                                        .whitespace_normal()
                                        .child(log.info.clone()),
                                ),
                        )
                        .child(btn(p, "copy", "", Copy(log.sql.clone()), cx))
                        .child(btn(
                            p,
                            "square-pen",
                            "Open in Query",
                            Open(String::new(), log.sql.clone()),
                            cx,
                        )),
                );
            }
        }
        col()
            .flex_1()
            .child(
                row()
                    .p(px(14.))
                    .gap(px(12.))
                    .bg(p.bar)
                    .child("Query History")
                    .child(field_box(p, &self.history_search)),
            )
            .child(list)
    }
    fn structure(&self, cx: &Cx) -> Div {
        let p = self.theme;
        let name = self.tab().table.as_deref().unwrap_or_default();
        let session = self.session();
        let ddl = session
            .and_then(|s| s.schema.ddl.get(name))
            .cloned()
            .unwrap_or_default();
        let editable = session.is_some_and(|s| s.schema.tables.iter().any(|t| t == name));
        let mut list = col().flex_1().id("structure").overflow_y_scroll();
        if editable {
            list=list.child(row().h(px(42.)).px(px(10.)).flex_none().gap(px(4.))
                .child(btn(p,"plus","Add Column",Alter(Change::Add),cx))
                .child(btn(p,"key-round","New Index",Alter(Change::Index),cx))
                .child(btn(p,"zap","New Trigger",Open("Create Trigger".into(),format!("CREATE TRIGGER {} AFTER INSERT ON {}\nBEGIN\n    SELECT NEW.rowid;\nEND;",ident(&format!("trg_{name}")),ident(name))),cx))
                .child(gap()).child(btn(p,"file-down","Dump SQL",Dump(self.tab().target.clone(),Some(name.into())),cx)));
        }
        let line = |items: Vec<String>| {
            row()
                .h(px(38.))
                .flex_none()
                .px(px(20.))
                .border_b_1()
                .border_color(p.grid)
                .children(
                    items
                        .into_iter()
                        .map(|text| div().flex_1().truncate().child(text)),
                )
        };
        list = list.child(
            line(
                ["Name", "Type", "Not Null", "Key", "Default"]
                    .map(String::from)
                    .to_vec(),
            )
            .bg(p.head)
            .font_weight(FontWeight::SEMIBOLD),
        );
        if let Some(db) = session.and_then(|s| s.db.as_ref()) {
            for (heading, sql) in [
                (
                    "Columns",
                    "SELECT name,type,CASE WHEN \"notnull\" OR pk THEN '✓' ELSE '' END,CASE WHEN pk THEN 'PK '||pk ELSE '' END,coalesce(dflt_value,'') FROM pragma_table_info(?)",
                ),
                (
                    "Indexes",
                    "SELECT name,origin,CASE WHEN \"unique\" THEN 'UNIQUE' ELSE '' END FROM pragma_index_list(?)",
                ),
                (
                    "Foreign Keys",
                    "SELECT \"from\",\"table\",\"to\",on_update,on_delete FROM pragma_foreign_key_list(?)",
                ),
                (
                    "Triggers",
                    "SELECT name,sql FROM sqlite_schema WHERE type='trigger' AND tbl_name=?",
                ),
            ] {
                if heading != "Columns" {
                    list = list.child(
                        row()
                            .h(px(36.))
                            .px(px(20.))
                            .flex_none()
                            .bg(p.bar)
                            .child(heading),
                    )
                }
                if let Ok(mut stmt) = db.prepare(sql) {
                    let n = stmt.column_count();
                    if let Ok(rows) = stmt.query_map([name], |r| {
                        (0..n)
                            .map(|i| r.get::<_, String>(i))
                            .collect::<rusqlite::Result<Vec<String>>>()
                    }) {
                        for values in rows.flatten() {
                            let item = values[0].clone();
                            let mut d = line(values);
                            if editable && heading == "Columns" {
                                d = d
                                    .child(btn(
                                        p,
                                        "pencil",
                                        "",
                                        Alter(Change::Rename(item.clone())),
                                        cx,
                                    ))
                                    .child(btn(
                                        p,
                                        "trash",
                                        "",
                                        Confirm(
                                            "Drop Column".into(),
                                            format!(
                                                "ALTER TABLE {} DROP COLUMN {};",
                                                ident(name),
                                                ident(&item)
                                            ),
                                        ),
                                        cx,
                                    ));
                            } else if matches!(heading, "Indexes" | "Triggers")
                                && !item.starts_with("sqlite_")
                            {
                                let kind = if heading == "Indexes" {
                                    "INDEX"
                                } else {
                                    "TRIGGER"
                                };
                                d = d.child(btn(
                                    p,
                                    "trash",
                                    "",
                                    Confirm(
                                        format!("Drop {kind}"),
                                        format!("DROP {kind} {};", ident(&item)),
                                    ),
                                    cx,
                                ));
                            }
                            list = list.child(d)
                        }
                    }
                }
            }
        }
        list = list
            .child(
                row()
                    .px(px(12.))
                    .h(px(42.))
                    .bg(p.bar)
                    .flex_none()
                    .child("SQL Preview")
                    .child(gap())
                    .child(btn(p, "copy", "Copy SQL", Copy(ddl.clone()), cx)),
            )
            .child(
                div()
                    .p(px(18.))
                    .font_family("Menlo")
                    .whitespace_normal()
                    .child(ddl),
            );
        col().flex_1().child(list)
    }
}
