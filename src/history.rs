use super::*;

#[derive(Serialize, Deserialize)]
pub(super) struct Entry {
    pub id: usize,
    pub time: String,
    pub sql: String,
    pub executed: Option<String>,
    pub error: Option<String>,
    pub ms: f64,
    pub outcome: String,
}

impl Entry {
    pub fn statement(&self) -> &str {
        self.executed.as_deref().unwrap_or(&self.sql)
    }
}

impl Session {
    pub(super) fn record(
        &mut self,
        sql: String,
        executed: Option<String>,
        error: Option<String>,
        ms: f64,
    ) {
        let id = self.history.first().map_or(1, |e| e.id + 1);
        let time = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        self.history.insert(
            0,
            Entry {
                id,
                time,
                sql,
                executed,
                error,
                ms,
                outcome: String::new(),
            },
        );
        self.history.truncate(120);
    }

    pub(super) fn record_write(&mut self, sql: String, start: Instant) {
        self.record(sql, None, None, start.elapsed().as_secs_f64() * 1000.);
    }
}

impl Workspace {
    pub(super) fn sync_history(&mut self, t: &Target, cx: &mut Cx) {
        if self
            .sessions
            .get(t)
            .is_some_and(|s| s.history_revision.is_some())
        {
            self.write_history(t, true, cx);
        }
    }
    pub(super) fn toggle_history(&mut self, t: &Target, cx: &mut Cx) {
        if let Some(session) = self.sessions.get(t) {
            self.write_history(t, session.history_revision.is_none(), cx);
        }
    }
    fn write_history(&mut self, t: &Target, keep: bool, cx: &mut Cx) {
        let session = self.sessions.get_mut(t).unwrap();
        // Bound disk usage and serialization cost for large scripts. Never
        // truncate SQL text into an incomplete, executable statement.
        let mut remaining = 1024 * 1024usize;
        let entries = session
            .history
            .iter()
            .filter(|e| {
                let bytes = e.sql.len()
                    + e.executed.as_ref().map_or(0, String::len)
                    + e.error.as_ref().map_or(0, String::len);
                if bytes > remaining {
                    return false;
                }
                remaining -= bytes;
                true
            })
            .collect::<Vec<_>>();
        let skipped = session
            .history
            .first()
            .is_some_and(|e| entries.first().is_none_or(|saved| saved.id != e.id));
        match self.store.save_history(
            &self.settings.profiles[t.profile],
            t,
            session.history_revision,
            keep.then_some(&entries),
        ) {
            Ok(rev) => {
                session.history_revision = rev;
                if keep && skipped {
                    self.toast("Large query kept in memory only", cx)
                }
            }
            Err(e) => self.toast(e.to_string(), cx),
        }
    }
    pub(super) fn matching_history(&self, cx: &App) -> Vec<&Entry> {
        let tab = self.tab();
        let q = tab.editor.read(cx).value.trim().to_lowercase();
        self.session()
            .into_iter()
            .flat_map(|s| &s.history)
            .filter(|e| {
                tab.history_status
                    .is_none_or(|failed| failed == e.error.is_some())
            })
            .filter(|e| {
                q.is_empty()
                    || e.sql.to_lowercase().contains(&q)
                    || e.executed
                        .as_ref()
                        .is_some_and(|s| s.to_lowercase().contains(&q))
                    || e.error
                        .as_ref()
                        .is_some_and(|msg| msg.to_lowercase().contains(&q))
            })
            .collect()
    }

    pub(super) fn history_view(&self, width: f32, cx: &Cx) -> Div {
        let p = self.theme;
        let tab = self.tab();
        let profile = self.profile();
        let entries = self.matching_history(cx);
        let count = self.session().map_or(0, |s| s.history.len());
        let current = entries
            .iter()
            .copied()
            .find(|e| Some(e.id) == tab.history_selection)
            .or_else(|| entries.first().copied());
        let status = match tab.history_status {
            None => "All statuses",
            Some(false) => "Success",
            Some(true) => "Failed",
        };
        let suffix = if profile.kind == "PostgreSQL" {
            format!(".{}", tab.target.schema_name(profile))
        } else {
            String::new()
        };
        let tools = row()
            .flex_none()
            .min_h(px(48.))
            .px(px(14.))
            .py(px(6.))
            .gap(px(8.))
            .flex_wrap()
            .border_b_1()
            .border_color(p.line)
            .child(
                row()
                    .flex_1()
                    .min_w(px(155.))
                    .gap(px(8.))
                    .child(self.logo(&profile.kind, 17., profile.online))
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(profile.name.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_color(p.dim)
                            .child(format!("/  {}{suffix}", tab.target.db)),
                    ),
            )
            .child(
                row()
                    .h(px(26.))
                    .w(px(214.))
                    .px(px(9.))
                    .gap(px(8.))
                    .rounded(px(7.))
                    .bg(p.input)
                    .border_1()
                    .border_color(p.line)
                    .child(icon("search", 14., p.dim))
                    .debug_selector(|| "history-search".into())
                    .child(gap().h_full().child(tab.editor.clone())),
            )
            .child(
                btn(p, "", status, HistoryStatusMenu, cx)
                    .bg(p.input)
                    .border_1()
                    .border_color(p.line)
                    .debug_selector(|| "history-status".into())
                    .child(icon("chevron-down", 13., p.dim)),
            );
        let defaults = [176., 108., (width - 387.).max(223.), 103.];
        let sizes = std::array::from_fn::<_, 4, _>(|i| {
            self.settings
                .widths
                .get(&format!("history:{i}"))
                .copied()
                .unwrap_or(defaults[i])
        });
        let total = sizes.iter().sum::<f32>();
        let cell = |i: usize| {
            row()
                .flex_none()
                .h_full()
                .w(px(sizes[i]))
                .px(px(13.))
                .overflow_hidden()
                .when(i == 3, |r| r.justify_end())
        };
        let mut header = row()
            .h(px(27.))
            .flex_none()
            .bg(p.head)
            .text_color(p.dim)
            .border_b_1()
            .border_color(p.line)
            .font_weight(FontWeight::MEDIUM);
        for (i, label) in ["Executed", "Status", "SQL statement", "Duration"]
            .into_iter()
            .enumerate()
        {
            header = header.child(
                cell(i)
                    .relative()
                    .border_r_1()
                    .border_color(p.grid)
                    .child(div().truncate().child(label))
                    .child(
                        div()
                            .absolute()
                            .right_0()
                            .h_full()
                            .w(px(7.))
                            .cursor(CursorStyle::ResizeColumn)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    for (j, size) in sizes.iter().enumerate() {
                                        s.settings.widths.insert(format!("history:{j}"), *size);
                                    }
                                    let key = format!("history:{i}");
                                    if e.click_count > 1 {
                                        let longest = s
                                            .matching_history(cx)
                                            .into_iter()
                                            .map(|e| e.summary(i).chars().count())
                                            .max()
                                            .unwrap_or(0);
                                        s.settings.widths.insert(
                                            key,
                                            (longest.max(label.len()) as f32 * 7.5 + 56.).min(700.),
                                        );
                                        s.persist(cx);
                                    } else {
                                        s.drag =
                                            Some(Drag::Column(key, sizes[i], e.position.x.into()));
                                    }
                                    cx.notify()
                                }),
                            ),
                    ),
            );
        }
        let mut rows = col()
            .flex_1()
            .id(("history-rows", tab.id))
            .restrict_scroll_to_axis()
            .overflow_y_scroll();
        for (i, entry) in entries.iter().enumerate() {
            let selected = current.is_some_and(|e| e.id == entry.id);
            let failed = entry.error.is_some();
            let color = if failed {
                rgb(if p.dark { 0xff9393 } else { 0xc03239 })
            } else {
                p.green
            };
            let id = entry.id;
            rows = rows.child(
                row()
                    .relative()
                    .flex_none()
                    .h(px(self.settings.row_height()))
                    .id(("history-statement", id))
                    .debug_selector(|| format!("history-row-{i}"))
                    .border_b_1()
                    .border_color(p.grid)
                    .cursor_pointer()
                    .bg(if selected {
                        p.selected
                    } else if i % 2 == 1 {
                        p.alt
                    } else {
                        p.bg
                    })
                    .when(selected, |d| {
                        d.child(div().absolute().left_0().h_full().w(px(3.)).bg(p.blue))
                    })
                    .hover(|s| if selected { s } else { s.bg(p.hover) })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                            cx.stop_propagation();
                            if e.click_count >= 2 {
                                if let Some(entry) = s.session().and_then(|session| {
                                    session.history.iter().find(|entry| entry.id == id)
                                }) {
                                    s.action(Open(String::new(), entry.sql.clone()), w, cx);
                                }
                            } else {
                                s.action(HistorySelect(id), w, cx)
                            }
                        }),
                    )
                    .child(cell(0).child(div().truncate().child(entry.time.clone())))
                    .child(
                        cell(1)
                            .gap(px(6.))
                            .text_color(color)
                            .child(icon(
                                if failed {
                                    "circle-exclamation-point"
                                } else {
                                    "circle-check"
                                },
                                14.,
                                color,
                            ))
                            .child(entry.summary(1)),
                    )
                    .child(
                        cell(2).child(
                            div()
                                .truncate()
                                .font_family("Menlo")
                                .child(entry.summary(2)),
                        ),
                    )
                    .child(cell(3).child(div().truncate().child(entry.summary(3)))),
            );
        }
        if entries.is_empty() {
            rows = rows.child(
                col()
                    .flex_1()
                    .gap(px(8.))
                    .items_center()
                    .justify_center()
                    .text_color(p.dim)
                    .child(icon("rotate-ccw-clock", 24., p.dim))
                    .child(if count == 0 {
                        "No queries yet for this database"
                    } else {
                        "No matching statements"
                    }),
            );
        }
        let table = div()
            .flex_1()
            .min_h_0()
            .id(("history-table", tab.id))
            .debug_selector(|| "history-table".into())
            .track_scroll(&tab.horizontal)
            .restrict_scroll_to_axis()
            .overflow_x_scroll()
            .child(col().w(px(total)).h_full().child(header).child(rows));
        let mut root = col().flex_1().text_size(px(12.)).child(tools).child(
            col()
                .flex_1()
                .relative()
                .child(table)
                .children(self.horizontal_scrollbar(&tab.horizontal, total, width, cx)),
        );
        if let Some(entry) = current {
            let preview = if tab.preview_executed {
                entry.statement()
            } else {
                &entry.sql
            };
            root = root.child(
                col()
                    .flex_none()
                    .h(relative(0.46))
                    .border_t_1()
                    .border_color(p.line)
                    .child(
                        row()
                            .flex_none()
                            .bg(p.head)
                            .flex_wrap()
                            .gap(px(8.))
                            .px(px(16.))
                            .py(px(8.))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child("SQL Preview"))
                            .child(div().text_color(p.dim).child(entry.outcome.clone()))
                            .child(gap())
                            .when(entry.statement() != entry.sql, |d| {
                                d.child(
                                    btn(
                                        p,
                                        "square-terminal",
                                        if tab.preview_executed {
                                            "Show Original"
                                        } else {
                                            "Show Executed"
                                        },
                                        HistoryPreview,
                                        cx,
                                    )
                                    .debug_selector(|| "history-toggle-sql".into()),
                                )
                            })
                            .child(
                                btn(p, "trash", "Delete", HistoryRemove(Some(entry.id)), cx)
                                    .debug_selector(|| "history-delete".into()),
                            )
                            .child(
                                btn(p, "copy", "Copy SQL", Copy(preview.into()), cx)
                                    .debug_selector(|| "history-copy".into()),
                            )
                            .child(
                                primary("Open in Query", Open(String::new(), preview.into()), cx)
                                    .debug_selector(|| "history-open".into()),
                            ),
                    )
                    .child(
                        col()
                            .flex_1()
                            .id(("history-preview", entry.id))
                            .overflow_y_scroll()
                            .whitespace_normal()
                            .when_some(entry.error.as_ref(), |d, error| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .px(px(16.))
                                        .py(px(8.))
                                        .text_color(rgb(if p.dark { 0xff9393 } else { 0xc03239 }))
                                        .child(error.clone()),
                                )
                            })
                            .child(
                                ui::sql_code(p, preview, self.settings.font)
                                    .px(px(18.))
                                    .py(px(13.)),
                            ),
                    ),
            );
        }
        root.child(
            row()
                .flex_none()
                .h(px(29.))
                .px(px(16.))
                .border_t_1()
                .border_color(p.line)
                .bg(p.head)
                .text_color(p.dim)
                .child(format!("{} of {count} executions", entries.len()))
                .child(gap())
                .when(self.session().is_some(), |d| {
                    let keep = self.session().unwrap().history_revision.is_some();
                    d.child(
                        btn(
                            p,
                            if keep { "square-check" } else { "square" },
                            "Keep encrypted history",
                            HistoryKeep,
                            cx,
                        )
                        .debug_selector(|| "history-keep".into()),
                    )
                    .child(
                        btn(
                            p,
                            "trash",
                            "Clear history",
                            if count > 0 { HistoryClearMenu } else { Noop },
                            cx,
                        )
                        .debug_selector(|| "history-clear".into()),
                    )
                }),
        )
    }
}
impl Entry {
    fn summary(&self, i: usize) -> String {
        match i {
            0 => self.time.clone(),
            1 => if self.error.is_some() {
                "Failed"
            } else {
                "Success"
            }
            .into(),
            2 => {
                let text = self.sql.trim_start();
                let text = if text.starts_with("--") {
                    text.split_once('\n').map_or(text, |(_, s)| s)
                } else {
                    text
                };
                text.split_whitespace()
                    .take(140)
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .take(500)
                    .collect()
            }
            _ => format!("{:.1} ms", self.ms),
        }
    }
}
