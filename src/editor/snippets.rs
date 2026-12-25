use super::*;
use crate::dialogs::{box_view, error, footer, heading, muted, secondary};
use anyhow::ensure;

impl Workspace {
    pub(crate) fn expand_snippet(&mut self, w: &mut Window, cx: &mut Cx) -> bool {
        let editor = &self.tab().editor;
        let f = editor.read(cx);
        if self.settings.snippets.is_empty() || !f.can_complete(true) {
            return false;
        }
        let Some(range) = sql::structure::snippet_prefix(&f.value, f.cursor, f.dialect) else {
            return false;
        };
        let Some(body) = self.settings.snippets.get(&f.value[range.clone()]) else {
            return false;
        };
        editor.update(cx, |f, cx| f.replace_sql(range, body, w, cx));
        true
    }

    pub(super) fn snippet_action(&mut self, cmd: Cmd, w: &mut Window, cx: &mut Cx) {
        let dialog = match cmd {
            Snippets => Dialog::new(Form::Snippets, "SQL Snippets", "New Snippet"),
            EditSnippet(key) => {
                let mut d = Dialog::new(
                    Form::Snippet(key.clone()),
                    if key.is_some() {
                        "Edit Snippet"
                    } else {
                        "New Snippet"
                    },
                    "Save",
                );
                let prefix = key.as_deref().unwrap_or_default();
                let sql = self
                    .settings
                    .snippets
                    .get(prefix)
                    .map_or_else(|| self.tab().editor.read(cx).selection(), String::as_str)
                    .to_owned();
                d.field("Prefix", prefix, cx);
                let input = Field::new(cx, &sql, "Enter SQL", true);
                input.update(cx, |f, _| {
                    f.set_dialect(sql::Dialect::for_engine(&self.profile().kind))
                });
                d.fields.push(("SQL".into(), input));
                d
            }
            DeleteSnippet(key) => Dialog::new(Form::DeleteSnippet(key), "Delete Snippet", "Delete"),
            InsertSnippet(key) => {
                self.dismiss_dialog(cx);
                if let Some(body) = self.settings.snippets.get(&key) {
                    self.tab()
                        .editor
                        .update(cx, |f, cx| f.replace_sql(f.range(), body, w, cx));
                }
                return;
            }
            _ => return,
        };
        self.show_dialog(dialog, w, cx);
    }
    pub(crate) fn save_snippet(
        &mut self,
        d: &Dialog,
        w: &mut Window,
        cx: &mut Cx,
    ) -> anyhow::Result<()> {
        let mut next = self.settings.clone();
        match &d.kind {
            Form::DeleteSnippet(key) => {
                next.snippets.remove(key);
            }
            Form::Snippet(old) => {
                let name = d.fields[0].1.read(cx).value.trim();
                let body = &d.fields[1].1.read(cx).value;
                ensure!(
                    !name.is_empty()
                        && !name.starts_with(|c: char| c.is_ascii_digit())
                        && name.chars().all(|c| c == '_' || c.is_alphanumeric()),
                    "Use letters, digits and underscores. Start with a letter or underscore."
                );
                ensure!(!body.trim().is_empty(), "Enter SQL for this snippet");
                if let Some(old) = old {
                    next.snippets.remove(old);
                }
                ensure!(
                    !next.snippets.contains_key(name),
                    "This prefix is already in use"
                );
                next.snippets.insert(name.into(), body.clone());
            }
            _ => unreachable!(),
        }
        self.store.save(&next)?;
        self.settings = next;
        self.snippet_action(Snippets, w, cx);
        Ok(())
    }
    pub(crate) fn snippet_view(&self, d: &Dialog, cx: &Cx) -> Div {
        let p = self.theme;
        let frame = col().w(px(570.)).child(heading(p, d, cx));
        let mut body = col().px(px(22.)).py(px(12.)).gap(px(9.));
        if matches!(d.kind, Form::Snippets) {
            let mut list = col().id("snippet-list").max_h(px(300.)).overflow_y_scroll();
            for (i, (key, sql)) in self.settings.snippets.iter().enumerate() {
                list = list.child(
                    row()
                        .flex_none()
                        .h(px(52.))
                        .gap(px(6.))
                        .px(px(10.))
                        .border_b_1()
                        .border_color(p.line)
                        .child(
                            col()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .truncate()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(key.clone()),
                                )
                                .child(muted(p, sql.lines().next().unwrap_or_default()).truncate()),
                        )
                        .child(
                            btn(p, "", "Insert", SqlEdit(InsertSnippet(key.clone())), cx)
                                .id(("insert-snippet", i)),
                        )
                        .child(
                            ui::icon_btn(
                                p,
                                "pencil",
                                "Edit snippet",
                                SqlEdit(EditSnippet(Some(key.clone()))),
                                cx,
                            )
                            .id(("edit-snippet", i)),
                        )
                        .child(
                            ui::icon_btn(
                                p,
                                "trash",
                                "Delete snippet",
                                SqlEdit(DeleteSnippet(key.clone())),
                                cx,
                            )
                            .id(("delete-snippet", i)),
                        ),
                );
            }
            body = body
                .child(muted(
                    p,
                    "Type a prefix in the SQL editor and press Tab to expand it.",
                ))
                .when_else(
                    self.settings.snippets.is_empty(),
                    |d| {
                        d.child(
                            box_view(p)
                                .p(px(20.))
                                .child("Select SQL in the editor to use it as a new snippet."),
                        )
                    },
                    |d| d.child(box_view(p).child(list)),
                );
        } else {
            body = body
                .child(
                    row()
                        .gap(px(10.))
                        .child("Prefix")
                        .child(field_box(p, &d.fields[0].1)),
                )
                .child(
                    box_view(p)
                        .h(px(214.))
                        .overflow_hidden()
                        .bg(p.input)
                        .child(d.fields[1].1.clone()),
                );
        }
        frame.child(body).child(error(d)).child(
            footer(p)
                .child(gap())
                .child(secondary(p, "Close", Cancel, cx))
                .child(primary(&d.button, Submit, cx)),
        )
    }
}
