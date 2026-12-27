use super::agent::{Event, Request};
use crate::*;
use std::ops::Range;

pub(crate) const SUMMARY_HEIGHT: f32 = 32.;

fn replacement(old: &str, suffix: &str, sql: &str) -> String {
    let mut sql = sql.trim();
    if old.trim().is_empty() {
        return sql.into();
    }
    // Keep separators included in a selection, or already present just outside it.
    let leading = &old[..old.len() - old.trim_start().len()];
    let trailing = &old[old.trim_end().len()..];
    let terminated = old.trim_end().ends_with(';');
    if !terminated && suffix.trim_start().starts_with(';') {
        sql = sql.strip_suffix(';').unwrap_or(sql);
    }
    let end = if terminated && !sql.ends_with(';') {
        ";"
    } else {
        ""
    };
    format!("{leading}{sql}{end}{trailing}")
}

#[derive(Clone, Copy)]
pub(crate) enum Cmd {
    Toggle,
    Configure,
    Send,
    Stop,
    FollowUp,
}

struct Turn {
    revision: u64,
    range: Range<usize>,
    selection: bool,
    prompt: String,
    message: String,
}

pub(crate) struct Assistant {
    prompt: Input,
    task: Option<Task<()>>,
    progress: String,
    error: String,
    turn: Option<Turn>,
    pub(crate) compact: bool,
}

impl Workspace {
    pub(crate) fn assistant_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Cx) {
        let Some(a) = &self.tab().assistant else {
            return;
        };
        if a.compact {
            return;
        }
        let prompt = a.prompt.read(cx);
        if self.dialog.is_some() || self.menu.is_some() || self.tab().expanded || prompt.composing()
        {
            return;
        }
        let k = &event.keystroke;
        if !prompt.focus.is_focused(w) && !(k.key == "escape" && self.focus.is_focused(w)) {
            return;
        }
        let cmd = match k.key.as_str() {
            "escape" if a.task.is_some() => Cmd::Stop,
            "escape" => Cmd::Toggle,
            "enter" if !k.modifiers.shift || k.modifiers.platform || k.modifiers.control => {
                Cmd::Send
            }
            _ => return,
        };
        cx.stop_propagation();
        self.action(AskAi(cmd), w, cx);
    }

    pub(crate) fn assistant_action(&mut self, cmd: Cmd, w: &mut Window, cx: &mut Cx) {
        if self.tabs.is_empty() || self.tab().table.is_some() || self.tab().history {
            return;
        }
        let editor = self.tab().editor.clone();
        match cmd {
            Cmd::Configure => {
                let mut dialog = self.preferences_dialog(cx);
                dialog.page = ai::PAGE;
                self.show_dialog(dialog, w, cx);
            }
            Cmd::Toggle => {
                if self.tab_mut().assistant.take().is_some() {
                    editor.read(cx).focus.clone().focus(w, cx);
                    return;
                }
                let prompt = Field::new(
                    cx,
                    "",
                    "Write a query, revise the selection or fix an error…",
                    false,
                );
                prompt.update(cx, |f, _| f.multiline = true);
                if self.settings.ai.enabled {
                    prompt.read(cx).focus.clone().focus(w, cx);
                } else {
                    self.focus.focus(w, cx);
                }
                self.tab_mut().assistant = Some(Assistant {
                    prompt,
                    task: None,
                    progress: String::new(),
                    error: String::new(),
                    turn: None,
                    compact: false,
                });
            }
            Cmd::Send => self.ask_ai(w, cx),
            Cmd::Stop => {
                if let Some(a) = &mut self.tab_mut().assistant {
                    a.task = None;
                    a.progress.clear();
                    a.prompt.read(cx).focus.clone().focus(w, cx);
                }
            }
            Cmd::FollowUp => {
                if let Some(a) = &mut self.tab_mut().assistant {
                    a.compact = false;
                    a.prompt.read(cx).focus.clone().focus(w, cx);
                }
            }
        }
    }

    fn ask_ai(&mut self, w: &mut Window, cx: &mut Cx) {
        let tab = self.tab();
        let Some(a) = &tab.assistant else { return };
        if a.task.is_some() || !self.settings.ai.enabled {
            return;
        }
        let prompt = a.prompt.read(cx).value.trim().to_owned();
        if prompt.is_empty() {
            self.tab_mut().assistant.as_mut().unwrap().error = "Enter a request first.".into();
            return;
        }
        let id = tab.id;
        let field = tab.editor.read(cx);
        let revision = field.revision;
        let editor_id = tab.editor.entity_id();
        let target = tab.target.clone();
        let dialect = self.profile().kind.clone();
        // A follow-up at the untouched caret still refers to the edited fragment,
        // even when it spans multiple statements or ends just before another one.
        let last = a.turn.as_ref().filter(|turn| turn.revision == revision);
        let (selection, range) = if !field.selection().is_empty() {
            (true, field.range())
        } else if let Some(turn) = last.filter(|turn| turn.range.end == field.cursor) {
            (turn.selection, turn.range.clone())
        } else {
            (
                false,
                sql::current_range(
                    &field.value,
                    field.cursor,
                    sql::Dialect::for_engine(&dialect),
                )
                .unwrap_or(field.cursor..field.cursor),
            )
        };
        let sql = &field.value[range.clone()];
        if prompt.len() > 16 * 1024 || sql.len() > 32 * 1024 {
            self.tab_mut().assistant.as_mut().unwrap().error =
                "Shorten the prompt or select a smaller SQL fragment.".into();
            return;
        }
        let error = if !sql.is_empty() && tab.error_sql.trim() == sql.trim() {
            tab.error.chars().take(2048).collect()
        } else {
            String::new()
        };
        let previous = last
            .filter(|turn| turn.range == range)
            .map(|turn| (turn.prompt.clone(), turn.message.clone()));
        let request = Request {
            dialect,
            schema: self.session().map(|s| s.schema.clone()),
            selection,
            sql: sql.into(),
            error,
            prompt: prompt.clone(),
            previous,
        };
        let mut events = request.start(self.settings.ai.clone());
        let a = self.tab_mut().assistant.as_mut().unwrap();
        a.error.clear();
        a.progress = "Thinking…".into();
        let prompt_id = a.prompt.entity_id();
        a.task = Some(cx.spawn_in(w, async move |view, cx| {
            let result = loop {
                match events.recv().await {
                    Some(Event::Done(answer)) => break answer,
                    None => break Err(anyhow::anyhow!("The AI request was interrupted.")),
                    Some(Event::Progress(status)) => {
                        let _ = view.update(cx, |s, cx| {
                            if let Some(a) = s
                                .tabs
                                .iter_mut()
                                .find(|t| t.id == id)
                                .and_then(|t| t.assistant.as_mut())
                                .filter(|a| a.prompt.entity_id() == prompt_id)
                            {
                                a.progress = status;
                                cx.notify();
                            }
                        });
                    }
                }
            };
            let _ = view.update_in(cx, |s, w, cx| {
                let active = s.tab().id == id && s.dialog.is_none() && s.menu.is_none();
                let Some(tab) = s.tabs.iter_mut().find(|t| t.id == id) else { return };
                let Some(a) = tab.assistant.as_mut().filter(|a| a.prompt.entity_id() == prompt_id) else {
                    return;
                };
                a.task = None;
                a.progress.clear();
                cx.notify();
                let answer = match result {
                    Ok(answer) => answer,
                    Err(e) => {
                        a.error = e.to_string();
                        return;
                    }
                };
                let editor = &tab.editor;
                let field = editor.read(cx);
                if tab.target != target
                    || editor.entity_id() != editor_id
                    || field.revision != revision
                    || field.composing()
                {
                    a.error = "The editor changed while AI was working. No changes made. Send your request again.".into();
                    return;
                }
                let input = a.prompt.read(cx);
                let untouched = input.value.trim() == prompt && !input.composing();
                let mut range = range;
                if let Some(sql) = answer.sql {
                    let old = &field.value[range.clone()];
                    let sql = replacement(old, &field.value[range.end..], &sql);
                    if old != sql {
                        editor.update(cx, |f, cx| f.edit_sql(range.clone(), &sql, w, cx));
                        range.end = range.start + sql.len();
                    }
                    if untouched {
                        a.compact = true;
                        if active && a.prompt.read(cx).focus.is_focused(w) {
                            editor.read(cx).focus.clone().focus(w, cx);
                        }
                    }
                }
                if untouched {
                    a.prompt.update(cx, |f, cx| f.set(String::new(), cx));
                }
                a.turn = Some(Turn {
                    revision: editor.read(cx).revision,
                    range,
                    selection,
                    prompt,
                    message: answer.message,
                });
            });
        }));
    }
}

impl Assistant {
    pub(crate) fn stale_summary(&self, revision: u64) -> bool {
        self.compact
            && self
                .turn
                .as_ref()
                .is_some_and(|turn| turn.revision != revision)
    }

    pub(crate) fn summary(&self, p: Theme, cx: &Cx) -> Div {
        let message = self
            .turn
            .as_ref()
            .map(|turn| turn.message.as_str())
            .filter(|text| !text.is_empty())
            .unwrap_or("SQL updated.");
        row()
            .h(px(SUMMARY_HEIGHT))
            .px(px(12.))
            .gap(px(7.))
            .flex_none()
            .bg(p.bar)
            .border_b_1()
            .border_color(p.line)
            .debug_selector(|| "assistant-summary".into())
            .child(icon("check", 14., p.green))
            .child(
                gap()
                    .id("assistant-summary-text")
                    .truncate()
                    .tooltip(ui::tip(p, message.to_owned()))
                    .child(message.to_owned()),
            )
            .child(
                btn(p, "zap", "Follow up", AskAi(Cmd::FollowUp), cx)
                    .debug_selector(|| "assistant-follow-up".into()),
            )
            .child(
                ui::icon_btn(p, "x", "Close SQL Assistant", AskAi(Cmd::Toggle), cx)
                    .debug_selector(|| "assistant-close".into()),
            )
    }
}

impl Workspace {
    pub(crate) fn assistant_panel(
        &self,
        a: &Assistant,
        side: f32,
        top: f32,
        width: f32,
        height: f32,
        cx: &Cx,
    ) -> impl IntoElement + use<> {
        let p = self.theme;
        let config = &self.settings.ai;
        let running = a.task.is_some();
        let title = row()
            .flex_none()
            .gap(px(7.))
            .h(px(26.))
            .child(if running {
                ui::spinner(p)
            } else {
                icon("zap", 15., p.blue)
            })
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("SQL Assistant"),
            )
            .child(gap().truncate().text_color(p.dim).child(if running {
                a.progress.clone()
            } else if config.enabled {
                config.model.clone()
            } else {
                String::new()
            }))
            .child(
                ui::icon_btn(p, "settings-2", "AI settings", AskAi(Cmd::Configure), cx)
                    .debug_selector(|| "assistant-settings".into()),
            )
            .child(
                ui::icon_btn(p, "x", "Close SQL Assistant", AskAi(Cmd::Toggle), cx)
                    .debug_selector(|| "assistant-close".into()),
            );
        let mut body = col()
            .absolute()
            .top(px(top + 6.))
            .left(px(side + 12.))
            .w(px((width - 24.).min(590.)))
            .gap(px(7.))
            .pt(px(6.))
            .px(px(12.))
            .pb(px(10.))
            .rounded(px(12.))
            .shadow_lg()
            .border_1()
            .border_color(p.line)
            .bg(p.bar)
            .debug_selector(|| "assistant-panel".into())
            .occlude()
            .child(title);
        if !config.enabled {
            return body.child(
                row()
                    .gap(px(12.))
                    .child(
                        gap().text_color(p.dim).whitespace_normal().child(
                            "Enable AI and choose a model in Settings to start writing SQL.",
                        ),
                    )
                    .child(
                        primary("Set up AI", AskAi(Cmd::Configure), cx)
                            .debug_selector(|| "assistant-setup".into()),
                    ),
            );
        }
        if let Some(turn) = &a.turn
            && turn.revision == self.tab().editor.read(cx).revision
            && !turn.message.is_empty()
        {
            body = body.child(
                div()
                    .id(("assistant-message", self.tab().id))
                    .max_h(px((height - top - 200.).clamp(60., 160.)))
                    .overflow_y_scroll()
                    .whitespace_normal()
                    .debug_selector(|| "assistant-message".into())
                    .child(turn.message.clone()),
            );
        }
        if !a.error.is_empty() {
            body = body.child(
                div()
                    .debug_selector(|| "assistant-error".into())
                    .whitespace_normal()
                    .text_color(if p.dark { rgb(0xff9898) } else { rgb(0xb32a2a) })
                    .child(a.error.clone()),
            );
        }
        let action = if running {
            btn(p, "square", "Stop", AskAi(Cmd::Stop), cx)
                .debug_selector(|| "assistant-stop".into())
        } else {
            let label = if a.turn.is_some() {
                "Ask again"
            } else {
                "Ask AI"
            };
            primary(label, AskAi(Cmd::Send), cx).debug_selector(|| "assistant-send".into())
        };
        let focus = a.prompt.read(cx).focus.clone();
        let prompt = row()
            .items_end()
            .h(px(90.))
            .w_full()
            .pl(px(9.))
            .pr(px(7.))
            .gap(px(7.))
            .rounded(px(7.))
            .debug_selector(|| "assistant-prompt".into())
            .bg(p.input)
            .border_1()
            .border_color(p.blue.opacity(0.65))
            .on_mouse_down(MouseButton::Left, move |_, w, cx| focus.focus(w, cx))
            .child(
                gap()
                    .h_full()
                    .debug_selector(|| "assistant-input".into())
                    .child(a.prompt.clone()),
            )
            .child(action.mb(px(7.)));
        body.child(prompt)
    }
}

#[cfg(test)]
mod tests {
    use super::replacement;

    #[test]
    fn edits_keep_statement_and_selection_boundaries() {
        assert_eq!(
            replacement("SELECT 1", "; SELECT 2", "SELECT 3;"),
            "SELECT 3"
        );
        assert_eq!(replacement("  x;\n", "SELECT 2", " y "), "  y;\n");
        assert_eq!(replacement("", "", "SELECT 1;"), "SELECT 1;");
    }
}
