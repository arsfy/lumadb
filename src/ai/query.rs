use super::agent::{Answer, Event, Request};
use crate::*;
use std::ops::Range;

#[derive(Clone, Copy)]
pub(crate) enum Cmd {
    Toggle,
    Configure,
    Send,
    Stop,
    Apply,
}

struct Proposal {
    original: String,
    range: Range<usize>,
    selection: bool,
    prompt: String,
    answer: Answer,
}

pub(crate) struct Assistant {
    prompt: Input,
    task: Option<Task<()>>,
    progress: String,
    error: String,
    proposal: Option<Proposal>,
}

impl Workspace {
    pub(crate) fn assistant_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Cx) {
        let Some(a) = &self.tab().assistant else {
            return;
        };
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
                    proposal: None,
                });
            }
            Cmd::Send => self.ask_ai(cx),
            Cmd::Stop => {
                if let Some(a) = &mut self.tab_mut().assistant {
                    a.task = None;
                    a.progress.clear();
                    a.prompt.read(cx).focus.clone().focus(w, cx);
                }
            }
            Cmd::Apply => {
                let Some(a) = &mut self.tab_mut().assistant else {
                    return;
                };
                let Some(p) = &a.proposal else { return };
                if a.task.is_some() || p.answer.sql.is_empty() {
                    return;
                }
                if editor.read(cx).value != p.original {
                    a.error = "The editor has changed. Ask again or copy the suggestion.".into();
                    return;
                }
                editor.update(cx, |f, cx| {
                    f.replace_sql(p.range.clone(), &p.answer.sql, w, cx)
                });
                self.tab_mut().assistant = None;
            }
        }
    }

    fn ask_ai(&mut self, cx: &mut Cx) {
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
        let selection = !field.selection().is_empty();
        let dialect = self.profile().kind.clone();
        let range = if selection {
            field.range()
        } else {
            sql::current_range(
                &field.value,
                field.cursor,
                sql::Dialect::for_engine(&dialect),
            )
            .unwrap_or(field.cursor..field.cursor)
        };
        let sql = &field.value[range.clone()];
        if prompt.len() > 16 * 1024 || sql.len() > 32 * 1024 {
            self.tab_mut().assistant.as_mut().unwrap().error =
                "Shorten the prompt or select a smaller SQL fragment.".into();
            return;
        }
        let original = field.value.clone();
        let error = if !sql.is_empty() && tab.error_sql.trim() == sql.trim() {
            tab.error.chars().take(2048).collect()
        } else {
            String::new()
        };
        let previous = a
            .proposal
            .as_ref()
            .filter(|p| p.original == original && p.range == range)
            .map(|p| {
                (
                    p.prompt.clone(),
                    format!("{}\n{}", p.answer.message, p.answer.sql),
                )
            });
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
        a.task = Some(cx.spawn(async move |view, cx| {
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
                            {
                                a.progress = status;
                                cx.notify();
                            }
                        });
                    }
                }
            };
            let _ = view.update(cx, |s, cx| {
                let Some(a) = s
                    .tabs
                    .iter_mut()
                    .find(|t| t.id == id)
                    .and_then(|t| t.assistant.as_mut())
                else {
                    return;
                };
                if a.prompt.entity_id() != prompt_id {
                    return;
                }
                a.task = None;
                a.progress.clear();
                match result {
                    Ok(mut answer) => {
                        if !answer.sql.is_empty()
                            && original[range.clone()].trim_end().ends_with(';')
                            && !answer.sql.ends_with(';')
                        {
                            answer.sql.push(';');
                        }
                        if a.prompt.read(cx).value.trim() == prompt {
                            a.prompt.update(cx, |f, cx| f.set(String::new(), cx));
                        }
                        a.proposal = Some(Proposal {
                            original,
                            range,
                            selection,
                            prompt,
                            answer,
                        });
                    }
                    Err(e) => a.error = e.to_string(),
                }
                cx.notify();
            });
        }));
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
        if let Some(proposal) = &a.proposal {
            let answer = &proposal.answer;
            let mut preview = col()
                .gap(px(7.))
                .p(px(10.))
                .bg(p.input)
                .rounded(px(7.))
                .id(("sql-suggestion", self.tab().id))
                .overflow_y_scroll()
                .overflow_x_scroll()
                .max_h(px((height - top - 248.).clamp(96., 260.)))
                .debug_selector(|| "assistant-preview".into())
                .child(
                    div()
                        .flex_none()
                        .text_color(p.dim)
                        .truncate()
                        .child(proposal.prompt.clone()),
                );
            if !answer.message.is_empty() {
                preview = preview.child(
                    div()
                        .flex_none()
                        .whitespace_normal()
                        .child(answer.message.clone()),
                );
            }
            if !answer.sql.is_empty() {
                preview = preview.child(ui::sql_code(p, &answer.sql, 12.));
            }
            body = body.child(preview);
            if !answer.sql.is_empty() && !running {
                let apply = if proposal.range.is_empty() {
                    "Insert SQL"
                } else if proposal.selection {
                    "Replace selection"
                } else {
                    "Replace statement"
                };
                body = body.child(
                    row()
                        .gap(px(8.))
                        .child(
                            gap()
                                .text_color(p.dim)
                                .child("Review before applying · SQL won’t run"),
                        )
                        .child(
                            btn(p, "copy", "Copy", Copy(answer.sql.clone()), cx)
                                .debug_selector(|| "assistant-copy".into()),
                        )
                        .child(
                            primary(apply, AskAi(Cmd::Apply), cx)
                                .debug_selector(|| "assistant-apply".into()),
                        ),
                );
            }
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
            let label = if a.proposal.is_some() {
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
