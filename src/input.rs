mod editor;
use gpui::prelude::*;
use gpui::*;
use regex::Regex;
use std::{ops::Range, sync::LazyLock, time::Duration};
use unicode_segmentation::UnicodeSegmentation;

// A CRLF is one line break but occupies two bytes in the stored value.
pub(super) static CELL_BREAK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\r\n|[\r\n\x85\u{2028}\u{2029}]").unwrap());

pub(super) struct ValueChanged;
impl EventEmitter<ValueChanged> for Field {}

// Keep the timer in the painted element so it stops when the field loses focus
// or leaves the screen. Notifying Field itself would retrigger SQL completion.
struct CaretBlink {
    visible: bool,
    _timer: Task<()>,
}

impl CaretBlink {
    fn new(cx: &mut Context<Self>) -> Self {
        let timer = cx.spawn(async move |blink, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                if blink
                    .update(cx, |state, cx| {
                        state.visible = !state.visible;
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            visible: true,
            _timer: timer,
        }
    }
}

#[derive(Clone, Copy)]
enum EditKind {
    Insert,
    Paste,
    Delete { backwards: bool, to_start: bool },
}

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
    pub(super) cursor: usize,
    suggest: bool,
    marked: Option<Range<usize>>,
    layout: Vec<(usize, Point<Pixels>, ShapedLine)>,
    scroll: Point<Pixels>,
    reveal: bool,
    selecting: bool,
    drag_position: Option<Point<Pixels>>,
    // A masked field paints one ASCII marker per grapheme. Map hit tests
    // back to source byte offsets, not byte offsets in the mask.
    mask_offsets: Vec<usize>,
    editor: editor::Editor,
    pub(crate) dialect: crate::sql::Dialect,
    pub(crate) matches: Vec<Range<usize>>,
    pub(crate) diagnostic: Option<Range<usize>>,
    pub(crate) revision: u64,
    undo: Vec<editor::Snapshot>,
    redo: Vec<editor::Snapshot>,
}

impl Field {
    pub fn new(cx: &mut App, value: &str, hint: &str, sql: bool) -> Entity<Self> {
        cx.new(|cx| Self {
            value: value.into(),
            focus: cx.focus_handle(),
            size: if sql {
                super::Settings::DEFAULT_FONT
            } else {
                super::ui::FONT_SIZE
            },
            hint: hint.into(),
            masked: false,
            sql,
            multiline: sql,
            grid_cell: false,
            cursor: 0,
            suggest: false,
            anchor: 0,
            marked: None,
            layout: vec![],
            scroll: Point::default(),
            reveal: false,
            selecting: false,
            drag_position: None,
            mask_offsets: vec![],
            editor: Default::default(),
            dialect: crate::sql::Dialect::Lite,
            matches: vec![],
            diagnostic: None,
            revision: 0,
            undo: vec![],
            redo: vec![],
        })
    }
    pub(super) fn set_dialect(&mut self, d: crate::sql::Dialect) {
        if self.dialect != d {
            self.editor.handles.clear();
            self.dialect = d;
            self.editor.syntax = None;
            self.editor.collapsed.clear()
        }
    }
    pub(super) fn can_complete(&self, explicit: bool) -> bool {
        self.sql
            && self.editor.extra.is_empty()
            && (explicit || self.suggest)
            && self.anchor == self.cursor
            && self.marked.is_none()
            && !self.selecting
    }
    pub(super) fn caret(&self) -> Option<Point<Pixels>> {
        let (start, origin, line) = self
            .layout
            .iter()
            .rev()
            .find(|(n, _, _)| *n <= self.cursor)?;
        Some(point(
            origin.x + line.x_for_index(line.text.floor_char_boundary(self.cursor - *start)),
            origin.y + self.leading(),
        ))
    }
    pub(super) fn complete(
        &mut self,
        r: Range<usize>,
        text: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.value.get(r.clone()).is_none() {
            return;
        }
        self.edit(Some(self.utf16(r)), text, w, cx);
        self.suggest = false;
        if text.ends_with("()") {
            self.cursor -= 1;
            self.anchor = self.cursor;
        }
        self.focus.focus(w, cx);
        w.notify_text_selection_changed(&self.focus);
    }
    pub(super) fn range(&self) -> Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }
    pub(super) fn restore_cursor(&mut self, cursor: usize, anchor: usize) {
        self.editor.extra.clear();
        self.cursor = self.value.floor_char_boundary(cursor.min(self.value.len()));
        self.anchor = self.value.floor_char_boundary(anchor.min(self.value.len()));
        self.reveal = true;
    }
    pub(super) fn anchor(&self) -> usize {
        self.anchor
    }
    pub fn select_all(&mut self) {
        self.editor.extra.clear();
        self.anchor = 0;
        self.cursor = self.value.len();
    }
    pub fn selection(&self) -> &str {
        &self.value[self.range()]
    }
    pub(super) fn composing(&self) -> bool {
        self.marked.is_some()
    }
    pub(super) fn replace_sql(
        &mut self,
        range: Range<usize>,
        sql: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit_sql(range, sql, w, cx);
        self.focus.focus(w, cx);
    }
    pub(super) fn edit_sql(
        &mut self,
        range: Range<usize>,
        sql: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit(Some(self.utf16(range)), sql, w, cx);
        self.suggest = false;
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
        self.end_drag();
        self.value = s;
        self.editor = Default::default();
        self.changed(cx);
        self.suggest = false;
        self.cursor = 0;
        self.anchor = 0;
        self.scroll = Point::default();
        self.reveal = true;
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
    pub(super) fn leading(&self) -> Pixels {
        px(if self.sql {
            (self.size * 1.55).round()
        } else {
            17.
        })
    }
    fn display_index(&self, byte: usize) -> usize {
        if self.mask_offsets.is_empty() {
            byte
        } else {
            self.mask_offsets
                .partition_point(|n| *n <= byte)
                .saturating_sub(1)
        }
    }
    fn end_drag(&mut self) {
        self.selecting = false;
        self.drag_position = None;
    }
    fn index(&self, p: Point<Pixels>) -> usize {
        self.layout
            .iter()
            .rev()
            .find(|(_, o, _)| p.y >= o.y)
            .or(self.layout.first())
            .map_or(0, |(n, o, l)| {
                let index = *n + l.closest_index_for_x(p.x - o.x);
                self.mask_offsets
                    .get(index)
                    .copied()
                    .unwrap_or_else(|| self.value.floor_char_boundary(index.min(self.value.len())))
            })
    }
    fn line_ranges(&self) -> Vec<Range<usize>> {
        let mut lines = Vec::new();
        let mut start = 0;
        if self.grid_cell {
            for br in CELL_BREAK.find_iter(&self.value) {
                lines.push(start..br.start());
                start = br.end();
            }
        } else {
            for (end, _) in self.value.match_indices('\n') {
                lines.push(start..end);
                start = end + 1;
            }
        }
        lines.push(start..self.value.len());
        lines
    }
    pub(super) fn expanded_cell(&self) -> bool {
        self.grid_cell && self.multiline && CELL_BREAK.is_match(&self.value)
    }
    fn edit(
        &mut self,
        range: Option<Range<usize>>,
        s: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        self.apply_edit(range, s, EditKind::Insert, w, cx)
    }
    fn apply_edit(
        &mut self,
        range: Option<Range<usize>>,
        s: &str,
        kind: EditKind,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let snapshot = self.snapshot();
        if let EditKind::Delete {
            backwards,
            to_start,
        } = kind
        {
            let key = if backwards { "backspace" } else { "delete" };
            self.move_cursors(key, to_start, false, true);
        }
        let explicit = range
            .map(|r| self.byte(r.start)..self.byte(r.end))
            .or(self.marked.take());
        let multi = explicit.is_none() && !self.editor.extra.is_empty();
        let r = explicit.unwrap_or(self.range());
        let s = if self.grid_cell && self.multiline {
            s.to_owned()
        } else if self.multiline {
            s.replace("\r\n", "\n")
        } else {
            s.replace(['\n', '\r'], " ")
        };
        if self.undo.len() >= 80 || self.undo.len() * self.value.len() > 16_000_000 {
            self.undo.remove(0);
        }
        self.undo.push(snapshot);
        self.redo.clear();
        self.suggest = self.sql && s.chars().count() <= 1;
        if multi {
            self.multi_edit(&s, matches!(kind, EditKind::Paste));
        } else {
            self.editor.extra.clear();
            self.value.replace_range(r.clone(), &s);
            self.cursor = r.start + s.len();
            self.anchor = self.cursor;
        }
        self.changed(cx);
        self.reveal = true;
        w.notify_text_input_changed(&self.focus);
        cx.notify();
        if multi {
            self.cursor - s.len()
        } else {
            r.start
        }
    }
    // GPUI reports the marked range for the primary cursor only. Replay each
    // composition update from the same selections so a commit is one undo step.
    fn edit_input(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        if !self.editor.extra.is_empty() {
            let target = self.marked.clone().unwrap_or_else(|| self.range());
            if range.as_ref().is_none_or(|r| *r == self.utf16(target)) {
                if self.marked.take().is_some()
                    && let Some(original) = self.undo.pop()
                {
                    self.restore(original);
                }
                return self.edit(None, text, w, cx);
            }
        }
        self.edit(range, text, w, cx)
    }
    fn move_cursors(&mut self, key: &str, cmd: bool, shift: bool, deleting: bool) {
        let move_one = |(a, c)| {
            let pos = self.destination(a, c, key, cmd, shift);
            if deleting {
                if a == c { (pos, c) } else { (a, c) }
            } else if shift {
                (a, pos)
            } else {
                (pos, pos)
            }
        };
        let primary = move_one((self.anchor, self.cursor));
        self.editor.extra = self.editor.extra.iter().copied().map(move_one).collect();
        (self.anchor, self.cursor) = primary;
    }
    fn destination(&self, anchor: usize, pos: usize, key: &str, cmd: bool, shift: bool) -> usize {
        let pre = &self.value[..pos];
        let post = &self.value[pos..];
        let prev = || pre.grapheme_indices(true).next_back().map_or(0, |(i, _)| i);
        let next = || pos + post.graphemes(true).next().map_or(0, str::len);
        let (start, end) = if self.grid_cell {
            (
                CELL_BREAK.find_iter(pre).last().map_or(0, |m| m.end()),
                pos + CELL_BREAK.find(post).map_or(post.len(), |m| m.start()),
            )
        } else {
            (
                pre.rfind('\n').map_or(0, |i| i + 1),
                pos + post.find('\n').unwrap_or(post.len()),
            )
        };
        let r = anchor.min(pos)..anchor.max(pos);
        match key {
            "home" if cmd => 0,
            "end" if cmd => self.value.len(),
            "left" | "home" => {
                if cmd || key == "home" {
                    start
                } else if !shift && !r.is_empty() {
                    r.start
                } else {
                    prev()
                }
            }
            "right" | "end" => {
                if cmd || key == "end" {
                    end
                } else if !shift && !r.is_empty() {
                    r.end
                } else {
                    next()
                }
            }
            "up" | "down" if self.expanded_cell() || !self.editor.collapsed.is_empty() => {
                let mut lines = self.line_ranges();
                self.filter_folds(&mut lines);
                let current = lines.partition_point(|r| r.start <= pos) - 1;
                let col = self.value[start..pos].chars().count();
                let adjacent = current.checked_add_signed(if key == "up" { -1 } else { 1 });
                if let Some(line) = adjacent.and_then(|i| lines.get(i)).filter(|_| !cmd) {
                    line.start
                        + self.value[line.clone()]
                            .chars()
                            .take(col)
                            .map(char::len_utf8)
                            .sum::<usize>()
                } else if key == "up" {
                    0
                } else {
                    self.value.len()
                }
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
                if key == "up" && (start == 0 || cmd) {
                    0
                } else {
                    base + self.value[base..]
                        .chars()
                        .take_while(|c| *c != '\n')
                        .take(col)
                        .map(char::len_utf8)
                        .sum::<usize>()
                }
            }
            "backspace" => {
                if cmd {
                    start
                } else {
                    prev()
                }
            }
            "delete" => next(),
            _ => pos,
        }
    }
    fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.marked.is_some() {
            return;
        }
        self.suggest = false;
        let key = e.keystroke.key.as_str();
        let m = e.keystroke.modifiers;
        let cmd = m.platform || m.control;
        let r = self.range();
        match key {
            "a" if cmd => self.select_all(),
            "c" | "x" if cmd => {
                if (!r.is_empty() || !self.editor.extra.is_empty()) && !self.masked {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        self.selections()
                            .into_iter()
                            .map(|r| &self.value[r])
                            .collect::<Vec<_>>()
                            .join("\n"),
                    ));
                    if key == "x" {
                        self.edit(None, "", w, cx);
                    }
                }
            }
            "v" if cmd => {
                if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    self.apply_edit(None, &text, EditKind::Paste, w, cx);
                }
            }
            "z" if cmd => {
                let old = if m.shift {
                    self.redo.pop()
                } else {
                    self.undo.pop()
                };
                if let Some(old) = old {
                    let snapshot = self.snapshot();
                    if m.shift {
                        self.undo.push(snapshot)
                    } else {
                        self.redo.push(snapshot)
                    }
                    self.restore(old);
                    self.changed(cx);
                    w.notify_text_input_changed(&self.focus);
                }
            }
            "escape" if !self.editor.extra.is_empty() => self.editor.extra.clear(),
            "d" if cmd && self.sql => self.select_next(),
            "\\" if cmd && m.shift && self.sql => {
                if let Some((_, Some(partner))) = self
                    .editor
                    .syntax
                    .as_ref()
                    .and_then(|s| s.adjacent(self.cursor))
                {
                    self.restore_cursor(partner, partner);
                }
            }
            "left" | "right" | "home" | "end" | "up" | "down" | "backspace" | "delete"
                if self.multiline || !matches!(key, "up" | "down") =>
            {
                if matches!(key, "backspace" | "delete") {
                    self.apply_edit(
                        None,
                        "",
                        EditKind::Delete {
                            backwards: key == "backspace",
                            to_start: cmd,
                        },
                        w,
                        cx,
                    );
                } else {
                    self.move_cursors(key, cmd, m.shift, false);
                }
            }
            "enter" | "tab"
                if self.multiline && !cmd && (!self.grid_cell || (key == "enter" && m.shift)) =>
            {
                self.edit(None, if key == "tab" { "    " } else { "\n" }, w, cx);
            }
            _ => return,
        }
        self.reveal = true;
        w.notify_text_selection_changed(&self.focus);
        cx.stop_propagation();
        cx.notify();
    }

    fn caret_visible(&self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if !w.is_window_active() {
            return false;
        }
        if self.selecting || self.marked.is_some() || cx.reduce_motion() {
            return true;
        }
        w.with_global_id(("caret", cx.entity_id()).into(), |id, w| {
            w.with_element_state_mut(id, |slot: &mut Option<Entity<CaretBlink>>, _| {
                if self.reveal {
                    *slot = None;
                }
                slot.get_or_insert_with(|| cx.new(CaretBlink::new))
                    .read(cx)
                    .visible
            })
        })
    }

    fn paint(&mut self, b: Bounds<Pixels>, w: &mut Window, cx: &mut Context<Self>) {
        w.handle_input(&self.focus, ElementInputHandler::new(b, cx.entity()), cx);
        let focus = self.focus.is_focused(w);
        if !focus {
            self.end_drag();
        }
        if self.selecting {
            // Div::on_mouse_move only fires inside its hitbox. Capture moves for
            // this selection even when the pointer crosses into another field.
            let field = cx.weak_entity();
            w.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let _ = field.update(cx, |s, cx| {
                    if !s.selecting {
                        return;
                    }
                    if e.pressed_button == Some(MouseButton::Left) {
                        s.drag_position = Some(e.position);
                    } else {
                        s.end_drag();
                    }
                    cx.notify();
                });
            });
        }
        let style = w.text_style();
        let dark = style.color.l > 0.55;
        let lead = self.leading();
        let gutter = if self.sql {
            px(54.)
        } else if self.grid_cell {
            px(0.)
        } else {
            px(1.)
        };
        let pad = if self.sql {
            px(9.)
        } else if self.multiline && (!self.grid_cell || self.expanded_cell()) {
            px(5.)
        } else {
            (b.size.height - lead) / 2.
        };
        let clip = Bounds::new(
            point(b.left() + gutter, b.top()),
            size((b.size.width - gutter).max(px(0.)), b.size.height),
        )
        .intersect(&w.content_mask().bounds);
        let old_scroll = self.scroll;
        let drag = self
            .drag_position
            .filter(|_| clip.size.width > px(0.) && clip.size.height > px(0.));
        if let Some(pos) = drag {
            self.reveal = false;
            self.scroll.x += drag_step(pos.x, clip.left(), clip.right());
            if self.multiline {
                self.scroll.y += drag_step(pos.y, clip.top(), clip.bottom());
            }
        }
        self.mask_offsets.clear();
        if self.masked && !self.value.is_empty() {
            self.mask_offsets
                .extend(self.value.grapheme_indices(true).map(|(i, _)| i));
            self.mask_offsets.push(self.value.len());
        }
        let mut lines = self.line_ranges();
        let numbers = self.visible_lines(&mut lines);
        let line_idx = lines.partition_point(|line| line.start <= self.cursor) - 1;
        let top = lead * line_idx as f32;
        let height = (b.size.height - pad * 2.).max(lead);
        if self.reveal {
            self.scroll.y = self.scroll.y.clamp((top + lead - height).max(px(0.)), top);
        }
        self.scroll.y = self
            .scroll
            .y
            .clamp(px(0.), (lead * lines.len() as f32 - height).max(px(0.)));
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
        for (i, &Range { start, end }) in lines.iter().enumerate().skip(first) {
            let y = b.top() + pad + lead * i as f32 - self.scroll.y;
            if y > b.bottom() {
                break;
            }
            let s = &self.value[start..end];
            let mask;
            let text = if self.value.is_empty() {
                &self.hint
            } else if self.masked {
                mask = "*".repeat(self.display_index(end) - self.display_index(start));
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
            if !self.value.is_empty() {
                max_width = max_width.max(line.width);
            }
            if self.reveal && i == line_idx {
                let x =
                    line.x_for_index(self.display_index(self.cursor) - self.display_index(start));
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
                let number = numbers.get(i).copied().unwrap_or(i + 1).to_string();
                let error = self
                    .diagnostic
                    .as_ref()
                    .is_some_and(|r| (start..=end).contains(&r.start));
                if self
                    .editor
                    .syntax
                    .as_ref()
                    .unwrap()
                    .blocks
                    .contains_key(&start)
                {
                    let collapsed = self.editor.collapsed.contains(&start);
                    let x = b.left() + gutter - px(15.);
                    self.editor.handles.push((
                        Bounds::new(point(x - px(2.), y), size(px(17.), lead)),
                        start,
                    ));
                    let symbol = if collapsed { "▸" } else { "▾" };
                    let glyph = w.text_system().shape_line(
                        symbol.into(),
                        px(self.size),
                        &[TextRun {
                            len: symbol.len(),
                            color: if collapsed { rgb(0x559cff).into() } else { dim },
                            ..run.clone()
                        }],
                        None,
                    );
                    let _ = glyph.paint(point(x, y), lead, TextAlign::Left, None, w, cx);
                    if collapsed {
                        w.paint_quad(fill(
                            Bounds::new(point(b.left(), y), size(b.size.width, lead)),
                            rgba(0x559cff18),
                        ));
                    }
                }
                let num = w.text_system().shape_line(
                    number.clone().into(),
                    px(self.size - 1.),
                    &[TextRun {
                        len: number.len(),
                        color: if error {
                            rgb(0xed4848).into()
                        } else if i == line_idx && focus {
                            run.color
                        } else {
                            dim
                        },
                        ..run.clone()
                    }],
                    None,
                );
                let _ = num.paint(
                    point(b.left() + gutter - px(17.) - num.width, y),
                    lead,
                    TextAlign::Left,
                    None,
                    w,
                    cx,
                );
            }
            self.layout.push((start, point(b.left() + gutter, y), line));
        }
        self.scroll.x = self.scroll.x.clamp(
            px(0.),
            (max_width + gutter + px(6.) - b.size.width).max(px(0.)),
        );
        for (_, origin, _) in &mut self.layout {
            origin.x -= self.scroll.x;
        }
        if let Some(pos) = drag {
            // Recompute the endpoint using this frame's scrolled text layout.
            let p = point(
                pos.x.clamp(clip.left(), clip.right()),
                pos.y.clamp(clip.top(), clip.bottom()),
            );
            let next = self.index(p);
            if next != self.cursor {
                self.cursor = next;
                w.notify_text_selection_changed(&self.focus);
            }
            if self.scroll != old_scroll {
                w.request_animation_frame();
            }
        }
        let range = self.range();
        let blink = focus
            && (range.is_empty() || !self.editor.extra.is_empty())
            && self.caret_visible(w, cx);
        let show_selection = focus && (!range.is_empty() || blink);
        self.reveal = false;
        let selection = self.display_index(range.start)..self.display_index(range.end);
        w.with_content_mask(Some(ContentMask { bounds: clip }), |w| {
            for (n, origin, l) in &self.layout {
                let start = self.display_index(*n);
                let end = start + l.text.len();
                if self.sql {
                    self.paint_marks(start, *origin, l, blink, w);
                }
                if show_selection && selection.start <= end && selection.end >= start {
                    let x = origin.x + l.x_for_index(selection.start.clamp(start, end) - start);
                    let right = origin.x + l.x_for_index(selection.end.clamp(start, end) - start);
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
                if self.editor.collapsed.contains(n) {
                    let label = " … ";
                    let folded = w.text_system().shape_line(
                        label.into(),
                        px(self.size),
                        &[TextRun {
                            len: label.len(),
                            color: rgb(0x559cff).into(),
                            background_color: Some(rgba(0x559cff28).into()),
                            ..run.clone()
                        }],
                        None,
                    );
                    let _ = folded.paint(
                        point(origin.x + l.width + px(5.), origin.y),
                        lead,
                        TextAlign::Left,
                        None,
                        w,
                        cx,
                    );
                }
            }
        });
    }
}

// Faster when the pointer moves farther past the edge, capped so a
// selection can still be adjusted precisely on long lines.
fn drag_step(at: Pixels, lo: Pixels, hi: Pixels) -> Pixels {
    let delta = f32::from(at - at.clamp(lo, hi));
    if delta == 0. {
        return px(0.);
    }
    px(delta.signum() * (delta.abs() * 0.28).clamp(2., 32.))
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
                    s.suggest = false;
                    if s.sql && s.marked.is_none() {
                        if let Some(&(_, start)) = s
                            .editor
                            .handles
                            .iter()
                            .find(|(b, _)| b.contains(&e.position))
                        {
                            s.toggle_fold(start);
                            cx.notify();
                            return;
                        }
                        if e.modifiers.alt {
                            s.toggle_cursor(s.index(e.position));
                            cx.notify();
                            return;
                        }
                        s.editor.extra.clear();
                    }
                    s.selecting = true;
                    s.drag_position = None;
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
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    if s.selecting {
                        s.end_drag();
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    if s.selecting {
                        s.end_drag();
                        cx.notify();
                    }
                }),
            )
            .when(
                self.multiline && (!self.grid_cell || self.expanded_cell()),
                |d| {
                    d.on_scroll(cx.listener(|s, e: &ScrollEvent, _, cx| {
                        s.suggest = false;
                        s.scroll -= e.delta.pixel_delta(s.leading());
                        if s.grid_cell {
                            cx.stop_propagation();
                        }
                        cx.notify()
                    }))
                },
            )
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
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        s: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit_input(r, s, w, cx);
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        s: &str,
        sel: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start = self.edit_input(r, s, w, cx);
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
            point(
                p.x + l.x_for_index(self.display_index(pos) - self.display_index(*n)),
                p.y,
            ),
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

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::Field;
    use gpui::{
        App, Context, Entity, Modifiers, MouseButton::Left, Pixels, Point, TestAppContext,
        VisualTestContext, Window, div, point, prelude::*, px,
    };
    struct Host(Entity<Field>);
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().p(px(100.)).child(
                div()
                    .debug_selector(|| "viewport".into())
                    .w(px(194.))
                    .h(px(86.))
                    .child(self.0.clone()),
            )
        }
    }
    fn field<'a>(
        cx: &'a mut TestAppContext,
        text: &str,
        sql: bool,
        mask: bool,
    ) -> (Entity<Field>, &'a mut VisualTestContext) {
        let (host, cx) = cx.add_window_view(|_, cx| {
            let f = Field::new(cx, text, "", sql);
            f.update(cx, |s, _| s.masked = mask);
            Host(f)
        });
        let input = cx.update(|_, cx| host.read(cx).0.clone());
        (input, cx)
    }
    fn frames(cx: &mut VisualTestContext, n: usize) {
        for _ in 0..n {
            cx.update(|w, cx| w.simulate_next_frame(cx));
            cx.run_until_parked();
        }
    }
    fn state(f: &Entity<Field>, cx: &mut VisualTestContext) -> (Point<Pixels>, usize, usize) {
        cx.update(|_, cx: &mut App| {
            let s = f.read(cx);
            (s.scroll, s.anchor, s.cursor)
        })
    }
    fn has_quad(cx: &mut VisualTestContext, color: u32) -> bool {
        cx.update(|w, _| {
            w.painted_quads()
                .iter()
                .any(|q| q.background.as_solid() == Some(gpui::rgba(color).into()))
        })
    }

    #[gpui::test]
    fn caret_blinks_without_triggering_field_observers(cx: &mut TestAppContext) {
        let clock = cx.executor();
        let (f, cx) = field(cx, "SELECT 1", true, false);
        cx.update(|w, cx| {
            cx.set_reduce_motion(false);
            w.activate_window();
            f.read(cx).focus.clone().focus(w, cx);
        });
        cx.run_until_parked();
        let caret = 0x559cffef;
        assert!(has_quad(cx, caret));
        let observe = cx.update(|_, cx| cx.observe(&f, |_, _| panic!("blink notified the editor")));
        for visible in [false, true, false] {
            clock.advance_clock(super::Duration::from_millis(510));
            cx.run_until_parked();
            assert_eq!(has_quad(cx, caret), visible);
        }
        drop(observe);
        cx.simulate_input("a");
        assert!(has_quad(cx, caret));
        clock.advance_clock(super::Duration::from_millis(400));
        cx.simulate_keystrokes("right");
        clock.advance_clock(super::Duration::from_millis(200));
        cx.run_until_parked();
        assert!(has_quad(cx, caret));
        cx.simulate_keystrokes("shift-right");
        for _ in 0..2 {
            clock.advance_clock(super::Duration::from_millis(510));
            cx.run_until_parked();
            assert!(has_quad(cx, 0x3985ef77));
            assert!(!has_quad(cx, caret));
        }
        cx.simulate_keystrokes("left");
        assert!(has_quad(cx, caret));
        cx.update(|w, cx| w.blur(cx));
        cx.run_until_parked();
        assert!(!has_quad(cx, caret));
    }

    #[gpui::test]
    fn masked_caret_restarts_on_click_and_respects_reduced_motion(cx: &mut TestAppContext) {
        let clock = cx.executor();
        let (_, cx) = field(cx, "secret", false, true);
        cx.update(|w, cx| {
            cx.set_reduce_motion(false);
            w.activate_window();
        });
        cx.run_until_parked();
        let pos = cx.debug_bounds("viewport").unwrap().center();
        cx.simulate_click(pos, Modifiers::default());
        assert!(has_quad(cx, 0x559cffef));
        clock.advance_clock(super::Duration::from_millis(510));
        cx.run_until_parked();
        assert!(!has_quad(cx, 0x559cffef));
        cx.simulate_click(pos, Modifiers::default());
        assert!(has_quad(cx, 0x559cffef));
        cx.update(|w, cx| {
            cx.set_reduce_motion(true);
            w.refresh();
        });
        cx.run_until_parked();
        clock.advance_clock(super::Duration::from_millis(510));
        cx.run_until_parked();
        assert!(has_quad(cx, 0x559cffef));
    }

    #[gpui::test]
    fn drag_outside_keeps_scrolling_then_reverses(cx: &mut TestAppContext) {
        let text = "0123456789".repeat(40);
        let (f, cx) = field(cx, &text, false, false);
        let b = cx.debug_bounds("viewport").unwrap();
        let y = b.center().y;
        let right = point(b.right() + px(60.), y);
        let left = point(b.left() - px(60.), y);
        cx.simulate_mouse_down(b.center(), Left, Modifiers::default());
        let (_, anchor, _) = state(&f, cx);
        assert!(anchor > 0);
        cx.simulate_mouse_move(right, Some(Left), Modifiers::default());
        let (initial, _, i) = state(&f, cx);
        assert!(initial.x > px(0.) && i > anchor, "{initial:?} {i}");
        frames(cx, 5);
        let (next, a, j) = state(&f, cx);
        assert_eq!(a, anchor);
        assert!(next.x > initial.x && j > i, "{initial:?} {next:?}");
        cx.simulate_mouse_move(b.center(), Some(Left), Modifiers::default());
        let still = state(&f, cx);
        frames(cx, 3);
        assert_eq!(state(&f, cx), still);
        cx.simulate_mouse_move(left, Some(Left), Modifiers::default());
        frames(cx, 16);
        assert_eq!(state(&f, cx), (Point::default(), anchor, 0));
        cx.simulate_mouse_up(left, Left, Modifiers::default());
        cx.simulate_mouse_move(right, Some(Left), Modifiers::default());
        frames(cx, 3);
        assert_eq!(state(&f, cx), (Point::default(), anchor, 0));
    }
    #[gpui::test]
    fn drag_stops_at_text_end_and_ignores_placeholder_width(cx: &mut TestAppContext) {
        let text = "abcdefghij".repeat(5);
        let (f, cx) = field(cx, &text, false, false);
        let b = cx.debug_bounds("viewport").unwrap();
        let end = point(b.right() + px(120.), b.center().y);
        let start = point(b.left() + px(1.), b.center().y);
        cx.simulate_mouse_down(start, Left, Modifiers::default());
        cx.simulate_mouse_move(end, Some(Left), Modifiers::default());
        frames(cx, 20);
        let at_end = state(&f, cx);
        assert_eq!((at_end.1, at_end.2), (0, text.len()));
        assert!(at_end.0.x > px(0.));
        frames(cx, 5);
        assert_eq!(state(&f, cx), at_end);
        cx.simulate_mouse_up(end, Left, Modifiers::default());
        cx.update(|_, cx| {
            f.update(cx, |s, cx| {
                s.hint = "A long placeholder ".repeat(12);
                s.set(String::new(), cx);
            })
        });
        cx.run_until_parked();
        cx.simulate_mouse_down(start, Left, Modifiers::default());
        cx.simulate_mouse_move(end, Some(Left), Modifiers::default());
        frames(cx, 3);
        assert_eq!(state(&f, cx), (Point::default(), 0, 0));
        cx.simulate_mouse_up(end, Left, Modifiers::default());
    }
    #[gpui::test]
    fn release_outside_stops_midway(cx: &mut TestAppContext) {
        let (f, cx) = field(cx, &"行文字".repeat(120), false, false);
        let b = cx.debug_bounds("viewport").unwrap();
        let p = point(b.right() + px(25.), b.center().y);
        cx.simulate_mouse_down(b.center(), Left, Modifiers::default());
        cx.simulate_mouse_move(p, Some(Left), Modifiers::default());
        cx.simulate_mouse_up(p, Left, Modifiers::default());
        let before = state(&f, cx);
        assert!(before.0.x > px(0.));
        frames(cx, 10);
        assert_eq!(state(&f, cx), before);
        cx.update(|_, cx| assert!(!f.read(cx).selection().is_empty()));
    }
    #[gpui::test]
    fn sql_drag_scrolls_both_axes_and_keeps_anchor(cx: &mut TestAppContext) {
        let text = (0..40)
            .map(|_| "SELECT 'abcdefghijklmnopqrstuvwxyz0123456789';")
            .collect::<Vec<_>>()
            .join("\n");
        let (f, cx) = field(cx, &text, true, false);
        let b = cx.debug_bounds("viewport").unwrap();
        cx.simulate_mouse_down(b.center(), Left, Modifiers::default());
        let (_, anchor, _) = state(&f, cx);
        let end = point(b.right() + px(45.), b.bottom() + px(55.));
        cx.simulate_mouse_move(end, Some(Left), Modifiers::default());
        frames(cx, 6);
        let (scroll, a, cursor) = state(&f, cx);
        assert_eq!(anchor, a);
        assert!(scroll.y > px(0.) && scroll.x > px(0.));
        assert!(text[..cursor].lines().count() > 3);
        let start = point(b.left() - px(22.), b.top() - px(58.));
        cx.simulate_mouse_move(start, Some(Left), Modifiers::default());
        frames(cx, 18);
        cx.simulate_mouse_up(start, Left, Modifiers::default());
        assert_eq!(state(&f, cx), (Point::default(), anchor, 0));
    }
    #[gpui::test]
    fn masked_unicode_and_keyboard_reveal(cx: &mut TestAppContext) {
        let text = "测👩‍💻e\u{301}".repeat(35);
        let (f, cx) = field(cx, &text, false, true);
        let b = cx.debug_bounds("viewport").unwrap();
        let x = cx.update(|_, cx| {
            let s = f.read(cx);
            let (_, origin, line) = &s.layout[0];
            assert_eq!(line.text.len(), 105);
            origin.x + line.x_for_index(2)
        });
        cx.simulate_click(point(x, b.center().y), Modifiers::default());
        assert_eq!(state(&f, cx).2, "测👩‍💻".len());
        cx.simulate_keystrokes("shift-end");
        let (scroll, _, index) = state(&f, cx);
        assert_eq!(index, text.len());
        assert!(scroll.x > px(0.));
        cx.simulate_keystrokes("home");
        assert_eq!(state(&f, cx), (Point::default(), 0, 0));
    }
}
