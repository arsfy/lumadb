use super::*;

impl Workspace {
    pub(super) fn dismiss_completion(&mut self) {
        // Dropping the foreground task cancels its timer / delivery even if a
        // metadata read is already finishing on the background executor.
        self.completion_task = None;
        self.completion = None;
    }

    pub(super) fn update_completion(&mut self, explicit: bool, cx: &mut Cx) {
        self.dismiss_completion();
        cx.notify();
        let tab = self.tab();
        let field = tab.editor.read(cx);
        if tab.history
            || tab.expanded
            || tab.table.is_some()
            || !field.can_complete(explicit)
            || field.value.len() > if explicit { 1_048_576 } else { 256_000 }
        {
            return;
        }
        if !explicit {
            let mut prev = field.value[..field.cursor].chars().rev();
            let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
            let last = prev.next();
            if last != Some('.')
                && !(last.is_some_and(word) && prev.next().is_some_and(|c| word(c) || c == '.'))
            {
                return;
            }
        }
        let id = tab.id;
        let at = field.cursor;
        let profile = self.profile();
        let dialect = sql::Dialect::for_engine(&profile.kind);
        let ns = match dialect {
            sql::Dialect::Pg => tab.target.schema_name(profile),
            sql::Dialect::Lite => "main",
            sql::Dialect::My => &tab.target.db,
        }
        .to_owned();
        let snippets = self.settings.snippets.clone();
        let snapshot = self.session().map(|s| s.schema.clone());
        self.completion_task = Some(cx.spawn(async move |view, cx| {
            if !explicit {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(55))
                    .await;
            }
            let Ok(Some(text)) = view.update(cx, |s, cx| {
                let t = s.tab();
                let f = t.editor.read(cx);
                (t.id == id && f.cursor == at && f.can_complete(true)).then(|| f.value.clone())
            }) else {
                let _ = view.update(cx, |s, _| s.completion_task = None);
                return;
            };
            let schema = snapshot.clone().unwrap_or_default();
            let result = cx
                .background_executor()
                .spawn(async move {
                    sql::complete_with_snippets(
                        &text, at, dialect, &schema, &ns, explicit, &snippets,
                    )
                })
                .await;
            let _ = view.update(cx, |s, cx| {
                let t = s.tab();
                let f = t.editor.read(cx);
                let same_catalog = match (&snapshot, s.session()) {
                    (None, None) => true,
                    (Some(old), Some(session)) => Arc::ptr_eq(old, &session.schema),
                    _ => false,
                };
                if same_catalog
                    && t.id == id
                    && f.cursor == at
                    && f.can_complete(true)
                    && s.menu.is_none()
                    && s.dialog.is_none()
                {
                    s.completion = result;
                    cx.notify();
                }
                s.completion_task = None;
            });
        }));
    }
    fn accept_completion(&mut self, i: usize, w: &mut Window, cx: &mut Cx) {
        if let Some(c) = self.completion.take()
            && let Some(item) = c.items.get(i)
        {
            self.tab().editor.update(cx, |f, cx| {
                if item.detail == "Snippet" {
                    f.replace_sql(c.range, &item.insert, w, cx)
                } else {
                    f.complete(c.range, &item.insert, w, cx)
                }
            });
        }
        cx.notify()
    }
    pub(super) fn editor_focused(&self, w: &Window, cx: &App) -> bool {
        self.dialog.is_none()
            && self.menu.is_none()
            && !self.tabs.is_empty()
            && !self.tab().history
            && self.tab().table.is_none()
            && self.tab().editor.read(cx).focus.is_focused(w)
    }
    pub(super) fn completion_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Cx) {
        if !self.editor_focused(w, cx) {
            return;
        }
        let k = &e.keystroke;
        if k.key == "tab"
            && k.modifiers == Modifiers::default()
            && self.completion.as_ref().is_none_or(|c| c.index == 0)
            && self.expand_snippet(w, cx)
        {
            self.dismiss_completion();
        } else if k.modifiers.control && k.key == "space" {
            self.update_completion(true, cx);
        } else if k.key == "escape" && self.completion_task.is_some() {
            self.dismiss_completion();
        } else if let Some(c) = self.completion.as_mut() {
            if k.modifiers.control || k.modifiers.platform || k.modifiers.alt || k.modifiers.shift {
                self.completion = None;
                cx.notify();
                return;
            }
            let i = c.index;
            let count = c.items.len();
            match k.key.as_str() {
                "down" => c.index = (i + 1) % count,
                "up" => c.index = (i + count - 1) % count,
                "enter" | "tab" => self.accept_completion(i, w, cx),
                "escape" => self.completion = None,
                _ => return,
            }
        } else {
            return;
        }
        cx.notify();
        cx.stop_propagation();
    }
    pub(super) fn completion_view(&self, width: f32, height: f32, cx: &Cx) -> Option<Div> {
        let c = self.completion.as_ref()?;
        const ROW_HEIGHT: f32 = 25.;
        let editor = self.tab().editor.read(cx);
        let pos = editor.caret()?;
        let p = self.theme;
        let h = c.items.len().min(7) as f32 * ROW_HEIGHT + 10.;
        let x = f32::from(pos.x).clamp(4., (width - 324.).max(4.));
        let y = f32::from(pos.y);
        let y = if y + h <= height {
            y
        } else {
            (y - f32::from(editor.leading()) - h).max(0.)
        };
        let offset = (c.index.saturating_sub(3)).min(c.items.len().saturating_sub(7));
        let mut panel = col()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(320.))
            .p(px(4.))
            .bg(p.bar)
            .rounded_md()
            .shadow_lg()
            .border_1()
            .border_color(p.line)
            .occlude()
            .debug_selector(|| "sql-completion".into())
            .on_scroll(cx.listener(|s, e: &ScrollEvent, _, cx| {
                if let Some(c) = &mut s.completion {
                    let index = if e.delta.pixel_delta(px(ROW_HEIGHT)).y > px(0.) {
                        c.index.saturating_sub(1)
                    } else {
                        (c.index + 1).min(c.items.len() - 1)
                    };
                    cx.stop_propagation();
                    if c.index != index {
                        c.index = index;
                        cx.notify();
                    }
                }
            }));
        for (i, item) in c.items.iter().enumerate().skip(offset).take(7) {
            let glyph = match item.detail.as_str() {
                "Snippet" => "file-braces",
                "Table" | "View" => "table-2",
                "Keyword" | "Function" => "square-terminal",
                _ => "columns-3",
            };
            panel = panel.child(
                row()
                    .id(("sql-suggestion", i))
                    .debug_selector(|| format!("sql-suggestion-{i}"))
                    .h(px(ROW_HEIGHT))
                    .rounded_sm()
                    .px(px(6.))
                    .gap(px(7.))
                    .cursor_pointer()
                    .hover(move |el| el.bg(p.hover))
                    .when(c.index == i, |el| el.bg(p.selected))
                    .child(icon(glyph, 14., p.blue))
                    .child(div().flex_1().truncate().child(item.label.clone()))
                    .child(
                        div()
                            .max_w(px(100.))
                            .truncate()
                            .text_color(p.dim)
                            .text_size(px(11.))
                            .child(item.detail.clone()),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, _, w, cx| {
                            s.accept_completion(i, w, cx);
                            cx.stop_propagation();
                        }),
                    ),
            );
        }
        Some(panel)
    }
}
