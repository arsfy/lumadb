use super::*;

#[derive(Clone)]
struct Item {
    target: Target,
    kind: &'static str,
    name: String,
    table: Option<String>,
    path: String,
    lower: String,
}

#[derive(Clone, Default)]
pub(super) struct Finder {
    items: Vec<Item>,
    pub matches: Vec<usize>,
}

impl Finder {
    fn search(&mut self, text: &str) {
        let text = text.trim().to_lowercase();
        let words: Vec<_> = text.split([' ', '.']).filter(|s| !s.is_empty()).collect();
        self.matches = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                (item.kind != "Column" || !words.is_empty())
                    && words.iter().all(|w| item.lower.contains(w))
            })
            .map(|(i, _)| i)
            .collect();
        if let Some(last) = words.last() {
            self.matches.sort_by_cached_key(|&i| {
                let name = self.items[i].name.to_lowercase();
                (name != *last, !name.starts_with(last), !name.contains(last))
            });
        }
    }
    pub fn view(&self, d: &Dialog, p: Theme, cx: &Cx) -> Div {
        let mut list = col()
            .w(px(550.))
            .p(px(9.))
            .gap(px(2.))
            .child(
                row()
                    .h(px(38.))
                    .px(px(9.))
                    .gap(px(9.))
                    .child(icon("search", 17., p.dim))
                    .child(gap().h_full().child(d.fields[0].1.clone()))
                    .child(btn(p, "x", "", Cancel, cx)),
            )
            .child(div().h(px(1.)).bg(p.line).my(px(4.)));
        let start = d
            .page
            .saturating_sub(4)
            .min(self.matches.len().saturating_sub(9));
        for (pos, &i) in self.matches.iter().enumerate().skip(start).take(9) {
            let item = &self.items[i];
            let glyph = match item.kind {
                "Column" => "columns-3",
                "View" => "eye",
                "Query" => "file-code-corner",
                _ => "table-2",
            };
            list = list.child(hit(
                row()
                    .h(px(35.))
                    .px(px(9.))
                    .gap(px(9.))
                    .rounded(px(6.))
                    .id(("object", i))
                    .debug_selector(|| format!("quick-result-{pos}"))
                    .when(pos == d.page, |v| v.bg(p.selected))
                    .hover(move |v| v.bg(p.hover))
                    .child(icon(glyph, 15., p.dim))
                    .child(gap().truncate().child(item.name.clone()))
                    .child(
                        div()
                            .max_w(px(270.))
                            .truncate()
                            .text_color(p.dim)
                            .child(item.path.clone()),
                    )
                    .child(div().w(px(52.)).text_color(p.dim).child(item.kind)),
                PickObject(pos),
                cx,
            ));
        }
        if self.matches.is_empty() {
            list = list.child(
                div()
                    .p(px(14.))
                    .text_color(p.dim)
                    .child("No matches in connected databases or saved queries."),
            );
        }
        list.child(
            row()
                .h(px(26.))
                .px(px(9.))
                .text_color(p.dim)
                .child("↑ ↓  Navigate     Enter  Open     Esc  Close")
                .child(gap())
                .child(format!(
                    "{} / {}",
                    (d.page + 1).min(self.matches.len()),
                    self.matches.len()
                )),
        )
    }
}
impl Workspace {
    pub(super) fn quick_open(&mut self, w: &mut Window, cx: &mut Cx) {
        let mut f = Finder::default();
        let mut add = |target: &Target, kind, name: &str, table: Option<&str>| {
            let Some(p) = self.settings.profiles.get(target.profile) else {
                return;
            };
            let mut path = format!("{} / {}", p.name, target.db);
            if !target.schema.is_empty() {
                path += &format!(" / {}", target.schema)
            }
            if let Some(t) = table {
                path += &format!(" / {t}")
            }
            f.items.push(Item {
                target: target.clone(),
                kind,
                name: name.into(),
                table: table.map(str::to_owned),
                lower: format!("{name} {path}").to_lowercase(),
                path,
            });
        };
        for (t, s) in &self.sessions {
            for (kind, names) in [("Table", &s.schema.tables), ("View", &s.schema.views)] {
                for n in names {
                    add(t, kind, n, None);
                    if let Some(cols) = s.schema.columns.get(n) {
                        for c in cols {
                            add(t, "Column", c, Some(n))
                        }
                    }
                }
            }
        }
        for (key, queries) in &self.settings.saved {
            if let Ok(t) = serde_json::from_str::<Target>(key) {
                for name in queries.keys() {
                    add(&t, "Query", name, None)
                }
            }
        }
        f.items.sort_by(|a, b| {
            (&a.target != &self.tab().target, &a.path, &a.name).cmp(&(
                &b.target != &self.tab().target,
                &b.path,
                &b.name,
            ))
        });
        f.search("");
        let mut d = Dialog::new(Form::Finder(f), "Quick Open", "");
        let input = Field::new(
            cx,
            "",
            "Search tables, views, columns and saved queries…",
            false,
        );
        cx.subscribe(&input, |s, input, _: &input::ValueChanged, cx| {
            if let Some(d) = &mut s.dialog
                && let Form::Finder(f) = &mut d.kind
                && d.fields[0].1 == input
            {
                f.search(&input.read(cx).value);
                d.page = 0;
                cx.notify();
            }
        })
        .detach();
        d.fields.push(("Search".into(), input));
        self.show_dialog(d, w, cx);
    }
    pub(super) fn pick_object(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        let Some(Dialog {
            kind: Form::Finder(f),
            ..
        }) = &self.dialog
        else {
            return;
        };
        let Some(&i) = f.matches.get(index) else {
            return;
        };
        let item = f.items[i].clone();
        self.dialog = None;
        if item.kind == "Query" {
            if let Some(sql) = self
                .settings
                .saved
                .get(&item.target.key())
                .and_then(|q| q.get(&item.name))
            {
                self.action(TargetQuery(item.target, item.name, sql.clone()), w, cx);
            }
        } else if let Some(table) = item.table {
            self.action(Table(item.target.clone(), table.clone(), false), w, cx);
            if self.tab().target == item.target && self.tab().table.as_ref() == Some(&table) {
                self.tab_mut().seek_column = Some(item.name);
                self.locate_column(self.tab().id, cx);
            }
        } else {
            self.action(Table(item.target, item.name, false), w, cx);
        }
    }
    pub(super) fn locate_column(&mut self, id: usize, cx: &mut Cx) {
        let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return;
        };
        if t.data.cols.is_empty() {
            return;
        }
        let Some(name) = t.seek_column.take() else {
            return;
        };
        if let Some(i) = t.data.cols.iter().position(|c| c.name == name) {
            t.hidden.remove(&i);
            t.messages = false;
            if !t.data.rows.is_empty() {
                t.selected = Some((0, i));
            }
            cx.spawn(async move |view, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(30))
                    .await;
                let _ = view.update(cx, |s, cx| {
                    if s.tab().id == id {
                        s.reveal_cell(0, i);
                        cx.notify()
                    }
                });
            })
            .detach();
        }
    }
}
