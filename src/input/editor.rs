use super::*;
use crate::sql::structure::Structure;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Editor {
    pub extra: Vec<(usize, usize)>,
    pub syntax: Option<Structure>,
    pub collapsed: BTreeSet<usize>,
    pub handles: Vec<(Bounds<Pixels>, usize)>,
}

pub(super) struct Snapshot {
    text: String,
    primary: (usize, usize),
    extra: Vec<(usize, usize)>,
}

fn ordered((a, b): (usize, usize)) -> Range<usize> {
    a.min(b)..a.max(b)
}

impl Field {
    pub(super) fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.value.clone(),
            primary: (self.anchor, self.cursor),
            extra: self.editor.extra.clone(),
        }
    }
    pub(super) fn restore(&mut self, snapshot: Snapshot) {
        self.value = snapshot.text;
        (self.anchor, self.cursor) = snapshot.primary;
        self.editor.extra = snapshot.extra;
        self.editor.collapsed.clear();
    }
    pub(super) fn changed(&mut self, cx: &mut Context<Self>) {
        self.revision += 1;
        self.diagnostic = None;
        self.matches.clear();
        self.editor.syntax = None;
        self.editor.handles.clear();
        cx.emit(ValueChanged);
    }
    pub(crate) fn select_sql(&mut self, r: Range<usize>, cx: &mut Context<Self>) {
        self.suggest = false;
        self.restore_cursor(r.end, r.start);
        cx.notify();
    }
    pub(super) fn toggle_cursor(&mut self, at: usize) {
        if let Some(i) = self.editor.extra.iter().position(|&pair| {
            let r = ordered(pair);
            (r.start..=r.end).contains(&at)
        }) {
            self.editor.extra.remove(i);
        } else if !(self.range().start..=self.range().end).contains(&at) {
            self.editor.extra.push((at, at));
        }
    }
    pub(super) fn select_next(&mut self) {
        if self.range().is_empty() {
            let delim = |c: char| !c.is_alphanumeric() && c != '_';
            self.anchor = self.value[..self.cursor]
                .rmatch_indices(delim)
                .next()
                .map_or(0, |(i, c)| i + c.len());
            self.cursor += self.value[self.cursor..]
                .find(delim)
                .unwrap_or(self.value.len() - self.cursor);
            return;
        }
        let word = self.selection();
        let from = self.range().end;
        let ranges = self.selections();
        let next = self
            .value
            .match_indices(word)
            .map(|(i, _)| i..i + word.len())
            .filter(|r| !ranges.iter().any(|s| r.start < s.end && s.start < r.end))
            .min_by_key(|r| (r.start < from, r.start));
        if let Some(r) = next {
            self.editor.extra.push((self.anchor, self.cursor));
            self.anchor = r.start;
            self.cursor = r.end;
        }
    }
    pub(super) fn selections(&self) -> Vec<Range<usize>> {
        let mut ranges: Vec<_> = self
            .editor
            .extra
            .iter()
            .copied()
            .map(ordered)
            .chain([self.range()])
            .collect();
        ranges.sort_by_key(|r| (r.start, r.end));
        ranges
    }
    // All edits use the original coordinates. Build the result in one pass so
    // a changing UTF-8 length never shifts a later selection.
    pub(super) fn multi_edit(&mut self, text: &str, paste: bool) {
        let primary = self.range();
        let mut ranges: Vec<Range<usize>> = vec![];
        let mut primary_index = 0;
        for r in self.selections() {
            if let Some(last) = ranges.last_mut()
                && (r.start < last.end
                    || r.start == last.start
                    || (r.is_empty() && r.start == last.end))
            {
                last.end = last.end.max(r.end);
            } else {
                ranges.push(r.clone());
            }
            if r == primary {
                primary_index = ranges.len() - 1;
            }
        }
        let parts: Vec<_> = if paste {
            text.split('\n').collect()
        } else {
            vec![]
        };
        let mut result = String::with_capacity(self.value.len());
        let mut pos = 0;
        self.editor.extra.clear();
        for (i, r) in ranges.iter().enumerate() {
            result.push_str(&self.value[pos..r.start]);
            result.push_str(if parts.len() == ranges.len() {
                parts[i]
            } else {
                text
            });
            pos = r.end;
            let at = result.len();
            if i == primary_index {
                self.anchor = at;
                self.cursor = at
            } else {
                self.editor.extra.push((at, at))
            }
        }
        result.push_str(&self.value[pos..]);
        self.value = result;
    }
    pub(super) fn toggle_fold(&mut self, start: usize) {
        if !self.editor.collapsed.remove(&start) {
            self.editor.collapsed.insert(start);
            let end = self.editor.syntax.as_ref().unwrap().blocks[&start];
            let line_end = start + self.value[start..].find('\n').unwrap();
            if self.range().end > line_end && self.range().start <= end {
                self.restore_cursor(line_end, line_end);
            }
            self.editor.extra.clear();
        }
    }
    pub(super) fn visible_lines(&mut self, lines: &mut Vec<Range<usize>>) -> Vec<usize> {
        self.editor.handles.clear();
        if !self.sql {
            return vec![];
        }
        let syntax = self
            .editor
            .syntax
            .get_or_insert_with(|| Structure::parse(&self.value, self.dialect));
        self.editor.collapsed.retain(|start| {
            let Some(&end) = syntax.blocks.get(start) else {
                return false;
            };
            let line = lines.partition_point(|r| r.start <= *start) - 1;
            let hidden = lines[line].end + 1..=end;
            !hidden.contains(&self.cursor) && !hidden.contains(&self.anchor)
        });
        self.filter_folds(lines)
    }
    pub(super) fn filter_folds(&self, lines: &mut Vec<Range<usize>>) -> Vec<usize> {
        let Some(syntax) = &self.editor.syntax else {
            return vec![];
        };
        if self.editor.collapsed.is_empty() {
            return vec![];
        }
        let mut numbers = vec![];
        let mut hidden_until = 0;
        let mut number = 0;
        lines.retain(|line| {
            number += 1;
            if line.start < hidden_until {
                return false;
            }
            if self.editor.collapsed.contains(&line.start) {
                hidden_until = syntax.blocks[&line.start] + 1;
            }
            numbers.push(number);
            true
        });
        numbers
    }
    pub(super) fn paint_marks(
        &self,
        start: usize,
        origin: Point<Pixels>,
        line: &ShapedLine,
        blink: bool,
        w: &mut Window,
    ) {
        let end = start + line.text.len();
        let lead = self.leading();
        let mut mark = |r: Range<usize>, color, underline| {
            if r.start > end || r.end < start || (r.end == start && !r.is_empty()) {
                return;
            }
            let x = origin.x + line.x_for_index(r.start.max(start) - start);
            let right = origin.x + line.x_for_index(r.end.min(end) - start);
            let h = if underline { px(2.) } else { lead - px(2.) };
            w.paint_quad(fill(
                Bounds::new(
                    point(x, origin.y + lead - h - px(1.)),
                    size((right - x).max(px(2.)), h),
                ),
                rgba(color),
            ));
        };
        let first = self.matches.partition_point(|r| r.end < start);
        for r in self.matches[first..].iter().take_while(|r| r.start <= end) {
            mark(
                r.clone(),
                if *r == self.range() {
                    0xff9933a0
                } else {
                    0xffcd3255
                },
                false,
            );
        }
        if let Some((a, b)) = self
            .editor
            .syntax
            .as_ref()
            .and_then(|s| s.adjacent(self.cursor))
        {
            mark(
                a..a + 1,
                if b.is_some() { 0x38baa978 } else { 0xff554477 },
                false,
            );
            if let Some(b) = b {
                mark(b..b + 1, 0x38baa978, false)
            }
        }
        for &pair in &self.editor.extra {
            let r = ordered(pair);
            if !r.is_empty() {
                mark(r, 0x3985ef77, false)
            } else if blink {
                mark(r, 0x559cffef, false)
            }
        }
        if let Some(r) = &self.diagnostic {
            mark(r.clone(), 0xed4848ff, true)
        }
    }
}
