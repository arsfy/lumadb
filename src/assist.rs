use super::*;

impl Workspace {
    pub(super) fn update_completion(&mut self, explicit: bool, cx: &mut Cx) {
        let t = self.tab();
        let f = t.editor.read(cx);
        self.completion =
            if !t.history && !t.expanded && t.table.is_none() && f.can_complete(explicit) {
                let p = self.profile();
                let ns = match p.kind.as_str() {
                    "PostgreSQL" => t.target.schema_name(p),
                    "SQLite" => "main",
                    _ => &t.target.db,
                };
                sql::complete(
                    &f.value,
                    f.cursor,
                    sql::Dialect::for_engine(&p.kind),
                    self.session()
                        .map(|s| &s.schema)
                        .unwrap_or(&Schema::default()),
                    ns,
                    explicit,
                )
            } else {
                None
            };
        cx.notify()
    }
    fn accept_completion(&mut self, i: usize, w: &mut Window, cx: &mut Cx) {
        if let Some(c) = self.completion.take()
            && let Some(item) = c.items.get(i)
        {
            self.tab()
                .editor
                .update(cx, |f, cx| f.complete(c.range, &item.insert, w, cx));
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
        if k.modifiers.control && k.key == "space" {
            self.update_completion(true, cx);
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
        let pos = self.tab().editor.read(cx).caret()?;
        let p = self.theme;
        let h = c.items.len().min(7) as f32 * 28. + 10.;
        let x = f32::from(pos.x).clamp(4., (width - 324.).max(4.));
        let y = f32::from(pos.y);
        let y = if y + h <= height {
            y
        } else {
            (y - 26. - h).max(0.)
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
                    c.index = if e.delta.pixel_delta(px(28.)).y > px(0.) {
                        c.index.saturating_sub(1)
                    } else {
                        (c.index + 1).min(c.items.len() - 1)
                    };
                    cx.stop_propagation();
                    cx.notify();
                }
            }));
        for (i, item) in c.items.iter().enumerate().skip(offset).take(7) {
            let glyph = match item.detail.as_str() {
                "Table" | "View" => "table-2",
                "Keyword" | "Function" => "square-terminal",
                _ => "columns-3",
            };
            panel = panel.child(
                row()
                    .debug_selector(|| format!("sql-suggestion-{i}"))
                    .h(px(28.))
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
