use gpui::prelude::*;
use gpui::*;
use regex::Regex;
use std::{ops::Range, sync::LazyLock};
use unicode_segmentation::UnicodeSegmentation;

pub struct Field {
    pub value: String,
    pub focus: FocusHandle,
    pub size: f32,
    pub hint: String,
    pub masked: bool,
    sql: bool,
    pub multiline: bool,
    pub grid_cell: bool,
    anchor: usize,
    cursor: usize,
    marked: Option<Range<usize>>,
    layout: Vec<(usize, Point<Pixels>, ShapedLine)>,
    scroll: Point<Pixels>,
    line_height: f32,
    reveal: bool,
    selecting: bool,
    undo: Vec<(String, usize)>,
    redo: Vec<(String, usize)>,
}

impl Field {
    pub fn new(cx: &mut App, value: &str, hint: &str, sql: bool) -> Entity<Self> {
        cx.new(|cx| Self {
            value: value.into(),
            focus: cx.focus_handle(),
            size: if sql { 14. } else { 13. },
            hint: hint.into(),
            masked: false,
            sql,
            multiline: sql,
            grid_cell: false,
            cursor: 0,
            anchor: 0,
            marked: None,
            layout: vec![],
            scroll: Point::default(),
            line_height: 25.2,
            reveal: false,
            selecting: false,
            undo: vec![],
            redo: vec![],
        })
    }
    fn range(&self) -> Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }
    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.cursor = self.value.len();
    }
    pub fn selection(&self) -> &str {
        &self.value[self.range()]
    }
    pub fn replace_all(&mut self, text: &str, w: &mut Window, cx: &mut Context<Self>) {
        if self.value != text {
            let pos = self.cursor;
            self.select_all();
            self.edit(None, text, w, cx);
            self.cursor = text.floor_char_boundary(pos.min(text.len()));
            self.anchor = self.cursor;
            w.notify_text_selection_changed(&self.focus);
        }
        self.focus.focus(w, cx);
    }
    pub fn set(&mut self, s: String, cx: &mut Context<Self>) {
        self.value = s;
        self.cursor = 0;
        self.anchor = 0;
        self.scroll = Point::default();
        self.marked = None;
        self.undo.clear();
        self.redo.clear();
        cx.notify();
    }
    fn byte(&self, n: usize) -> usize {
        let mut len = 0;
        for (i, c) in self.value.char_indices() {
            len += c.len_utf16();
            if len > n {
                return i;
            }
        }
        self.value.len()
    }
    fn units(&self, i: usize) -> usize {
        self.value[..i].encode_utf16().count()
    }
    fn utf16(&self, r: Range<usize>) -> Range<usize> {
        self.units(r.start)..self.units(r.end)
    }
    fn leading(&self) -> Pixels {
        px(if self.sql { self.line_height } else { 20. })
    }
    fn index(&self, p: Point<Pixels>) -> usize {
        self.layout
            .iter()
            .rev()
            .find(|(_, o, _)| p.y >= o.y)
            .or(self.layout.first())
            .map_or(0, |(n, o, l)| {
                self.value.floor_char_boundary(
                    (*n + l.closest_index_for_x(p.x - o.x)).min(self.value.len()),
                )
            })
    }
    fn edit(
        &mut self,
        range: Option<Range<usize>>,
        s: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let r = range
            .map(|r| self.byte(r.start)..self.byte(r.end))
            .or(self.marked.take())
            .unwrap_or(self.range());
        let s = if self.multiline {
            s.replace("\r\n", "\n")
        } else {
            s.replace(['\n', '\r'], " ")
        };
        if self.undo.len() >= 80 || self.undo.len() * self.value.len() > 16_000_000 {
            self.undo.remove(0);
        }
        self.undo.push((self.value.clone(), self.cursor));
        self.redo.clear();
        self.value.replace_range(r.clone(), &s);
        self.cursor = r.start + s.len();
        self.anchor = self.cursor;
        self.reveal = true;
        w.notify_text_input_changed(&self.focus);
        cx.notify();
        r.start
    }
    fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.marked.is_some() {
            return;
        }
        let key = e.keystroke.key.as_str();
        let m = e.keystroke.modifiers;
        let cmd = m.platform || m.control;
        let pos = self.cursor;
        let pre = &self.value[..pos];
        let post = &self.value[pos..];
        let prev = || pre.grapheme_indices(true).next_back().map_or(0, |(i, _)| i);
        let next = || pos + post.graphemes(true).next().map_or(0, str::len);
        let start = pre.rfind('\n').map_or(0, |i| i + 1);
        let end = pos + post.find('\n').unwrap_or(post.len());
        let r = self.range();
        let mut dest = None;
        match key {
            "a" if cmd => self.select_all(),
            "c" | "x" if cmd => {
                if !r.is_empty() && !self.masked {
                    cx.write_to_clipboard(ClipboardItem::new_string(self.selection().into()));
                    if key == "x" {
                        self.edit(None, "", w, cx);
                    }
                }
            }
            "v" if cmd => {
                if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    self.edit(None, &text, w, cx);
                }
            }
            "z" if cmd => {
                let (from, to) = if m.shift {
                    (&mut self.redo, &mut self.undo)
                } else {
                    (&mut self.undo, &mut self.redo)
                };
                if let Some((s, i)) = from.pop() {
                    to.push((std::mem::replace(&mut self.value, s), self.cursor));
                    self.cursor = i;
                    self.anchor = i;
                    w.notify_text_input_changed(&self.focus);
                }
            }
            "home" if cmd => dest = Some(0),
            "end" if cmd => dest = Some(self.value.len()),
            "left" | "home" => {
                dest = Some(if cmd || key == "home" {
                    start
                } else if !m.shift && !r.is_empty() {
                    r.start
                } else {
                    prev()
                })
            }
            "right" | "end" => {
                dest = Some(if cmd || key == "end" {
                    end
                } else if !m.shift && !r.is_empty() {
                    r.end
                } else {
                    next()
                })
            }
            "up" | "down" if self.multiline => {
                let col = self.value[start..pos].chars().count();
                let base = if key == "up" {
                    if cmd || start == 0 {
                        0
                    } else {
                        self.value[..start - 1].rfind('\n').map_or(0, |i| i + 1)
                    }
                } else if cmd {
                    self.value.len()
                } else {
                    (end + 1).min(self.value.len())
                };
                dest = Some(if key == "up" && (start == 0 || cmd) {
                    0
                } else {
                    base + self.value[base..]
                        .chars()
                        .take_while(|c| *c != '\n')
                        .take(col)
                        .map(char::len_utf8)
                        .sum::<usize>()
                });
            }
            "backspace" | "delete" => {
                if r.is_empty() {
                    self.anchor = if key == "backspace" {
                        if cmd { start } else { prev() }
                    } else {
                        next()
                    }
                }
                self.edit(None, "", w, cx);
            }
            "enter" | "tab"
                if self.multiline && !cmd && (!self.grid_cell || (key == "enter" && m.shift)) =>
            {
                self.edit(None, if key == "tab" { "    " } else { "\n" }, w, cx);
            }
            _ => return,
        }
        if let Some(i) = dest {
            self.cursor = i;
            if !m.shift {
                self.anchor = i
            }
        }
        self.reveal = true;
        w.notify_text_selection_changed(&self.focus);
        cx.stop_propagation();
        cx.notify();
    }

    fn paint(&mut self, b: Bounds<Pixels>, w: &mut Window, cx: &mut Context<Self>) {
        w.handle_input(&self.focus, ElementInputHandler::new(b, cx.entity()), cx);
        let focus = self.focus.is_focused(w);
        let style = w.text_style();
        let dark = style.color.l > 0.55;
        let height = f32::from(w.viewport_size().height);
        self.line_height = (height * 0.028 / 0.89).clamp(self.size * 1.4, self.size * 1.83);
        let lead = self.leading();
        let gutter = if self.sql {
            px(66.)
        } else if self.grid_cell {
            px(0.)
        } else {
            px(1.)
        };
        let pad = if self.sql {
            px(if height <= 721. {
                10.
            } else {
                (height * 0.018 / 0.89).clamp(10., 18.)
            })
        } else if self.multiline {
            px(5.)
        } else {
            (b.size.height - lead) / 2.
        };
        let starts: Vec<_> = std::iter::once(0)
            .chain(self.value.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        let line_idx = starts.partition_point(|n| *n <= self.cursor) - 1;
        let top = lead * line_idx as f32;
        let height = (b.size.height - pad * 2.).max(lead);
        if self.reveal {
            self.scroll.y = self.scroll.y.clamp((top + lead - height).max(px(0.)), top);
        }
        self.scroll.y = self
            .scroll
            .y
            .clamp(px(0.), (lead * starts.len() as f32 - height).max(px(0.)));
        let first = (self.scroll.y / lead).floor() as usize;
        let mut max_width = px(0.);
        self.layout.clear();
        let run = TextRun {
            len: 0,
            font: style.font(),
            color: style.color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let mut highlight = highlighter(&self.value, &run, dark);
        let dim = rgb(if dark { 0x929eb4 } else { 0x808797 }).into();
        for (i, &start) in starts.iter().enumerate().skip(first) {
            let y = b.top() + pad + lead * i as f32 - self.scroll.y;
            if y > b.bottom() {
                break;
            }
            let end = starts.get(i + 1).map_or(self.value.len(), |n| n - 1);
            let s = &self.value[start..end];
            let mask;
            let text = if self.value.is_empty() {
                &self.hint
            } else if self.masked {
                mask = "*".repeat(s.len());
                &mask
            } else {
                s
            };
            let runs = if self.value.is_empty() {
                vec![TextRun {
                    len: text.len(),
                    color: dim,
                    ..run.clone()
                }]
            } else if self.sql {
                highlight(start..end)
            } else {
                vec![TextRun {
                    len: text.len(),
                    ..run.clone()
                }]
            };
            let line =
                w.text_system()
                    .shape_line(text.to_string().into(), px(self.size), &runs, None);
            max_width = max_width.max(line.width);
            if self.reveal && i == line_idx {
                let x = line.x_for_index(self.cursor - start);
                self.scroll.x = self
                    .scroll
                    .x
                    .clamp((x - b.size.width + gutter + px(6.)).clamp(px(0.), x), x);
            }
            if self.sql {
                if i == line_idx && focus {
                    w.paint_quad(fill(
                        Bounds::new(point(b.left(), y), size(b.size.width, lead)),
                        rgba(0x7799cc14),
                    ));
                }
                let number = (i + 1).to_string();
                let num = w.text_system().shape_line(
                    number.clone().into(),
                    px(self.size - 1.),
                    &[TextRun {
                        len: number.len(),
                        color: if i == line_idx && focus {
                            run.color
                        } else {
                            dim
                        },
                        ..run.clone()
                    }],
                    None,
                );
                let _ = num.paint(
                    point(b.left() + gutter - px(23.) - num.width, y),
                    lead,
                    TextAlign::Left,
                    None,
                    w,
                    cx,
                );
            }
            self.layout.push((start, point(b.left() + gutter, y), line));
        }
        self.reveal = false;
        self.scroll.x = self.scroll.x.clamp(
            px(0.),
            (max_width + gutter + px(6.) - b.size.width).max(px(0.)),
        );
        let selection = self.range();
        let clip = Bounds::new(
            point(b.left() + gutter, b.top()),
            size((b.size.width - gutter).max(px(0.)), b.size.height),
        );
        w.with_content_mask(Some(ContentMask { bounds: clip }), |w| {
            for (n, origin, l) in &mut self.layout {
                origin.x -= self.scroll.x;
                let end = *n + l.text.len();
                if focus && selection.start <= end && selection.end >= *n {
                    let x = origin.x + l.x_for_index(selection.start.clamp(*n, end) - *n);
                    let right = origin.x + l.x_for_index(selection.end.clamp(*n, end) - *n);
                    w.paint_quad(fill(
                        Bounds::new(
                            point(x, origin.y + px(1.)),
                            size((right - x).max(px(1.5)), lead - px(2.)),
                        ),
                        if selection.is_empty() {
                            rgba(0x559cffef)
                        } else {
                            rgba(0x3985ef77)
                        },
                    ));
                }
                let _ = l.paint(*origin, lead, TextAlign::Left, None, w, cx);
            }
        });
    }
}

static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"--[^\n]*|(?s:/\*.*?(?:\*/|\z))|'(?:''|[^'])*(?:'|\z)|"(?:""|[^"])*(?:"|\z)|\b\d+(?:\.\d+)?\b|\b[a-zA-Z_]\w*\b"#).unwrap()
});

// Tokenize the entire source so a visible line can start inside a string or block comment.
// Only allocate shaped runs for the lines being painted.
pub(super) fn highlighter<'a>(
    sql: &'a str,
    base: &'a TextRun,
    dark: bool,
) -> impl FnMut(Range<usize>) -> Vec<TextRun> + 'a {
    let mut tokens = TOKEN.find_iter(sql).peekable();
    let mut table = false;
    move |range| {
        let mut runs = vec![];
        let mut last = range.start;
        while let Some(&m) = tokens.peek() {
            if m.start() >= range.end {
                break;
            }
            let text = m.as_str();
            let identifier = text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_');
            let upper = if identifier {
                text.to_ascii_uppercase()
            } else {
                String::new()
            };
            let after_table = table;
            if m.end() <= range.end {
                tokens.next();
                if !text.starts_with(['-', '/']) {
                    table = matches!(
                        upper.as_str(),
                        "FROM" | "JOIN" | "INTO" | "TABLE" | "UPDATE"
                    );
                }
            }
            if m.end() <= last {
                continue;
            }
            if m.start() > last {
                runs.push(TextRun {
                    len: m.start() - last,
                    ..base.clone()
                });
            }
            let mut run = TextRun {
                len: m.end().min(range.end) - m.start().max(last),
                ..base.clone()
            };
            let colors = if text.starts_with(['-', '/']) {
                Some((0x8cb99b, 0x6d9278))
            } else if text.starts_with(['\'', '"']) {
                Some((0x77d8b5, 0x098353))
            } else if text.as_bytes()[0].is_ascii_digit() {
                Some((0xffab78, 0xcc641f))
            } else if matches!(
                upper.as_str(),
                "BEGIN"
                    | "COMMIT"
                    | "ROLLBACK"
                    | "TRANSACTION"
                    | "RETURNING"
                    | "CAST"
                    | "EXPLAIN"
                    | "PLAN"
                    | "QUERY"
                    | "SELECT"
                    | "DISTINCT"
                    | "ALL"
                    | "AS"
                    | "FROM"
                    | "JOIN"
                    | "INNER"
                    | "CROSS"
                    | "ON"
                    | "LEFT"
                    | "RIGHT"
                    | "OUTER"
                    | "FULL"
                    | "WHERE"
                    | "ORDER"
                    | "BY"
                    | "ASC"
                    | "DESC"
                    | "LIMIT"
                    | "OFFSET"
                    | "IS"
                    | "NOT"
                    | "IN"
                    | "NULL"
                    | "AND"
                    | "OR"
                    | "BETWEEN"
                    | "LIKE"
                    | "GROUP"
                    | "HAVING"
                    | "WITH"
                    | "UNION"
                    | "WHEN"
                    | "THEN"
                    | "ELSE"
                    | "END"
                    | "CASE"
                    | "OVER"
                    | "IF"
                    | "EXISTS"
                    | "INTO"
                    | "INSERT"
                    | "VALUES"
                    | "UPDATE"
                    | "SET"
                    | "DELETE"
                    | "CREATE"
                    | "DROP"
                    | "VIEW"
                    | "TABLE"
                    | "ALTER"
                    | "DEFAULT"
                    | "INDEX"
                    | "PRIMARY"
                    | "FOREIGN"
                    | "REFERENCES"
                    | "UNIQUE"
                    | "KEY"
                    | "TRUE"
                    | "FALSE"
            ) {
                run.font.weight = FontWeight::SEMIBOLD;
                Some((0xcf9aff, 0x8b39c4))
            } else if sql[..m.start()].ends_with('.') {
                Some((0x82bbff, 0x125abb))
            } else if sql[m.end()..].trim_start().starts_with('(') {
                Some((0x6ed6cf, 0x047e81))
            } else if after_table {
                Some((0x82bbff, 0x1565bf))
            } else {
                None
            };
            if let Some((d, l)) = colors {
                run.color = rgb(if dark { d } else { l }).into();
            }
            runs.push(run);
            last = m.end();
            if last >= range.end {
                break;
            }
        }
        if last < range.end {
            runs.push(TextRun {
                len: range.end - last,
                ..base.clone()
            });
        }
        runs
    }
}

impl Render for Field {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        div()
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus)
            .cursor_text()
            .when(self.sql, |v| {
                v.font_family(if cfg!(target_os = "macos") {
                    "Menlo"
                } else {
                    "monospace"
                })
            })
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &MouseDownEvent, w, cx| {
                    s.focus.focus(w, cx);
                    s.selecting = true;
                    s.cursor = s.index(e.position);
                    if !e.modifiers.shift {
                        s.anchor = s.cursor
                    }
                    if e.click_count == 2 {
                        let word = |c: char| !c.is_alphanumeric() && c != '_';
                        s.anchor = s.value[..s.cursor]
                            .rmatch_indices(word)
                            .next()
                            .map_or(0, |(n, v)| n + v.len());
                        s.cursor += s.value[s.cursor..]
                            .find(word)
                            .unwrap_or(s.value.len() - s.cursor);
                    }
                    if e.click_count >= 3 {
                        s.cursor = s.value.len();
                        s.anchor = 0;
                    }
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| {
                if s.selecting && e.dragging() {
                    s.cursor = s.index(e.position);
                    cx.notify()
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _, _, _| s.selecting = false),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|s, _, _, _| s.selecting = false),
            )
            .when(self.multiline, |d| {
                d.on_scroll(cx.listener(|s, e: &ScrollEvent, _, cx| {
                    s.scroll -= e.delta.pixel_delta(s.leading());
                    cx.notify()
                }))
            })
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, w, cx| entity.update(cx, |s, cx| s.paint(bounds, w, cx)),
                )
                .size_full(),
            )
    }
}

impl EntityInputHandler for Field {
    fn text_for_range(
        &mut self,
        r: Range<usize>,
        adj: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let r = self.byte(r.start)..self.byte(r.end);
        *adj = Some(self.utf16(r.clone()));
        self.value.get(r).map(String::from)
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.utf16(self.range()),
            reversed: self.cursor < self.anchor,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.clone().map(|r| self.utf16(r))
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None
    }
    fn replace_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        s: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit(r, s, w, cx);
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        s: &str,
        sel: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start = self.edit(r, s, w, cx);
        if !s.is_empty() {
            self.marked = Some(start..self.cursor)
        }
        if let Some(sel) = sel {
            let base = self.units(start);
            self.anchor = self.byte(base + sel.start);
            self.cursor = self.byte(base + sel.end);
        }
    }
    fn bounds_for_range(
        &mut self,
        r: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let pos = self.byte(r.start);
        let (n, p, l) = self.layout.iter().rev().find(|(n, _, _)| *n <= pos)?;
        Some(Bounds::new(
            point(p.x + l.x_for_index(pos - *n), p.y),
            size(px(1.), self.leading()),
        ))
    }
    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.units(self.index(p)))
    }
}
