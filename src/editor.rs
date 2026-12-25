use super::*;
use regex::{Regex as Pattern, RegexBuilder};
use std::ops::Range;

mod snippets;

#[derive(Clone)]
pub(super) enum Cmd {
    Find(bool),
    CloseFind,
    ToggleReplace,
    Regex,
    Case,
    Step(bool),
    Replace(bool),
    Snippets,
    EditSnippet(Option<String>),
    InsertSnippet(String),
    DeleteSnippet(String),
}
use Cmd::*;

pub(super) struct FindBar {
    needle: Input,
    replacement: Input,
    replace: bool,
    regex: bool,
    case: bool,
    pattern: Option<Pattern>,
    error: Option<String>,
}

impl FindBar {
    pub fn height(&self) -> f32 {
        if self.replace { 76. } else { 40. }
    }
    fn compile(&self, cx: &App) -> Result<Option<Pattern>, regex::Error> {
        let s = &self.needle.read(cx).value;
        if s.is_empty() {
            return Ok(None);
        }
        let literal;
        let pattern = if self.regex {
            s
        } else {
            literal = regex::escape(s);
            &literal
        };
        RegexBuilder::new(pattern)
            .multi_line(true)
            .case_insensitive(!self.case)
            .build()
            .map(Some)
    }
    fn replacement(&self, text: &str, only: Option<Range<usize>>, cx: &App) -> Option<String> {
        let pattern = self.pattern.as_ref()?;
        let template = &self.replacement.read(cx).value;
        if let Some(target) = only {
            let captures = pattern.captures_at(text, target.start)?;
            if captures.get(0)?.range() != target {
                return None;
            }
            if !self.regex {
                return Some(template.clone());
            }
            let mut output = String::new();
            captures.expand(template, &mut output);
            return Some(output);
        }
        Some(
            if self.regex {
                pattern.replace_all(text, template.as_str())
            } else {
                pattern.replace_all(text, regex::NoExpand(template))
            }
            .into_owned(),
        )
    }
}

impl Tab {
    pub fn rescan(&mut self, select: bool, cx: &mut Cx) {
        let Some(bar) = &mut self.find else { return };
        if select {
            let pattern = bar.compile(cx);
            bar.error = pattern.as_ref().err().map(|e| {
                e.to_string()
                    .lines()
                    .last()
                    .unwrap_or("Invalid regex")
                    .to_owned()
            });
            bar.pattern = pattern.ok().flatten();
        }
        self.editor.update(cx, |f, cx| {
            f.matches = bar
                .pattern
                .as_ref()
                .map(|re| re.find_iter(&f.value).map(|m| m.range()).collect())
                .unwrap_or_default();
            if select && !f.matches.is_empty() {
                let i = f.matches.partition_point(|r| r.start < f.range().start) % f.matches.len();
                f.select_sql(f.matches[i].clone(), cx);
            }
            cx.notify();
        });
        cx.notify();
    }
}

impl Workspace {
    pub(super) fn editor_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Cx) {
        if self.dialog.is_some()
            || self.menu.is_some()
            || self.tabs.is_empty()
            || self.edit.is_some()
        {
            return;
        }
        let t = self.tab();
        if t.table.is_some() || t.history || t.expanded {
            return;
        }
        let k = &e.keystroke;
        let m = k.modifiers;
        let cmd = m.platform || m.control;
        let focused = |f: &Input| f.read(cx).focus.is_focused(w);
        let search = t.find.as_ref().is_some_and(|b| focused(&b.needle));
        let replace = t.find.as_ref().is_some_and(|b| focused(&b.replacement));
        if !search
            && !replace
            && !focused(&t.editor)
            && !(self.focus.is_focused(w) && t.data.cols.is_empty())
        {
            return;
        }
        if t.find.as_ref().is_some_and(|b| {
            (search && b.needle.read(cx).composing())
                || (replace && b.replacement.read(cx).composing())
        }) || t.editor.read(cx).composing()
        {
            return;
        }
        let action = match k.key.as_str() {
            "f" if cmd => Find(m.alt),
            "h" if m.control && !m.shift => Find(true),
            "g" if cmd && t.find.is_some() => Step(m.shift),
            "escape" if t.find.is_some() && self.completion.is_none() => CloseFind,
            "enter" if replace => Replace(cmd),
            "enter" if search => Step(m.shift),
            "tab" if (search || replace) && t.find.as_ref().is_some_and(|b| b.replace) => {
                let b = t.find.as_ref().unwrap();
                let field = if search { &b.replacement } else { &b.needle };
                field.read(cx).focus.clone().focus(w, cx);
                cx.stop_propagation();
                return;
            }
            _ => return,
        };
        self.editor_action(action, w, cx);
        cx.stop_propagation();
    }

    pub(super) fn editor_action(&mut self, cmd: Cmd, w: &mut Window, cx: &mut Cx) {
        self.dismiss_completion();
        let editor = self.tab().editor.clone();
        match cmd {
            Find(replace) => {
                let selected = editor.read(cx).selection();
                let seed = if selected.contains(['\r', '\n']) {
                    ""
                } else {
                    selected
                }
                .to_owned();
                if self.tab().find.is_none() {
                    let needle = Field::new(cx, &seed, "Find in SQL", false);
                    cx.subscribe(&needle, |s, f, _: &input::ValueChanged, cx| {
                        if let Some(tab) = s
                            .tabs
                            .iter_mut()
                            .find(|t| t.find.as_ref().is_some_and(|b| b.needle == f))
                        {
                            tab.rescan(true, cx)
                        }
                    })
                    .detach();
                    self.tab_mut().find = Some(FindBar {
                        needle,
                        replacement: Field::new(cx, "", "Replace with", false),
                        replace,
                        regex: false,
                        case: false,
                        pattern: None,
                        error: None,
                    });
                    self.tab_mut().rescan(true, cx);
                }
                let b = self.tab_mut().find.as_mut().unwrap();
                b.replace |= replace;
                b.needle.update(cx, |f, cx| {
                    if !seed.is_empty() && !b.regex && seed != f.value {
                        f.set(seed, cx)
                    }
                    f.select_all();
                    f.focus.focus(w, cx);
                    cx.notify();
                });
            }
            CloseFind => {
                self.tab_mut().find = None;
                editor.update(cx, |f, cx| {
                    f.matches.clear();
                    f.focus.focus(w, cx);
                    cx.notify()
                });
            }
            ToggleReplace => {
                if let Some(b) = self.tab_mut().find.as_mut() {
                    b.replace = !b.replace;
                    b.needle.read(cx).focus.clone().focus(w, cx);
                }
            }
            Regex | Case => {
                let Some(b) = self.tab_mut().find.as_mut() else {
                    return;
                };
                if matches!(cmd, Case) {
                    b.case = !b.case;
                } else {
                    b.regex = !b.regex;
                }
                self.tab_mut().rescan(true, cx);
            }
            Step(back) => {
                editor.update(cx, |f, cx| {
                    let n = f.matches.len();
                    if n == 0 {
                        return;
                    }
                    let i = f.matches.partition_point(|r| r.start < f.range().start);
                    let next = if back {
                        (i + n - 1) % n
                    } else {
                        (i + usize::from(f.matches.get(i) == Some(&f.range()))) % n
                    };
                    f.select_sql(f.matches[next].clone(), cx);
                });
            }
            Replace(all) => {
                let Some(b) = self.tab().find.as_ref() else {
                    return;
                };
                let f = editor.read(cx);
                if f.matches.is_empty() {
                    return;
                }
                let r = if all { 0..f.value.len() } else { f.range() };
                let Some(output) = b.replacement(&f.value, (!all).then(|| r.clone()), cx) else {
                    return self.editor_action(Step(false), w, cx);
                };
                let focus = b.replacement.read(cx).focus.clone();
                editor.update(cx, |f, cx| {
                    f.replace_sql(r.clone(), &output, w, cx);
                    if !all && let Some(pattern) = &b.pattern {
                        let at = f.cursor;
                        let next = pattern
                            .find_iter(&f.value)
                            .find(|m| m.start() > at || (!r.is_empty() && m.start() == at))
                            .or_else(|| pattern.find(&f.value));
                        if let Some(m) = next {
                            f.select_sql(m.range(), cx)
                        }
                    }
                });
                focus.focus(w, cx);
            }
            _ => self.snippet_action(cmd, w, cx),
        }
        cx.notify();
    }

    pub(super) fn find_view(&self, b: &FindBar, cx: &Cx) -> Div {
        let p = self.theme;
        let f = self.tab().editor.read(cx);
        let n = f.matches.len();
        let index = f
            .matches
            .binary_search_by_key(&f.range().start, |r| r.start)
            .ok()
            .filter(|&i| f.matches[i] == f.range())
            .map_or(0, |i| i + 1);
        let enable = |cmd| if n == 0 { Noop } else { SqlEdit(cmd) };
        let line = || row().flex_none().h(px(28.)).gap(px(4.));
        col()
            .flex_none()
            .h(px(b.height()))
            .bg(p.bar)
            .px(px(12.))
            .pt(px(6.))
            .gap(px(8.))
            .border_b_1()
            .border_color(p.line)
            .child(
                line()
                    .child(
                        btn(
                            p,
                            if b.replace {
                                "chevron-down"
                            } else {
                                "chevron-right"
                            },
                            "",
                            SqlEdit(ToggleReplace),
                            cx,
                        )
                        .debug_selector(|| "find-toggle-replace".into())
                        .tooltip(ui::tip(
                            p,
                            if b.replace {
                                "Hide replace"
                            } else {
                                "Show replace"
                            },
                        )),
                    )
                    .child(field_box(p, &b.needle).debug_selector(|| "find-input".into()))
                    .child(
                        ui::toggle_btn(p, "", "Aa", SqlEdit(Case), b.case, cx)
                            .tooltip(ui::tip(p, "Match case")),
                    )
                    .child(
                        ui::toggle_btn(p, "", ".*", SqlEdit(Regex), b.regex, cx)
                            .tooltip(ui::tip(p, "Regular expression")),
                    )
                    .child(
                        div()
                            .id("find-status")
                            .flex_none()
                            .w(px(86.))
                            .text_center()
                            .truncate()
                            .when_some(b.error.as_ref(), |d, error| {
                                d.tooltip(ui::tip(p, error.clone()))
                            })
                            .text_color(if b.error.is_some() {
                                rgb(0xe34853)
                            } else {
                                p.dim
                            })
                            .child(if b.error.is_some() {
                                "Invalid regex".to_owned()
                            } else {
                                format!("{index} / {n}")
                            }),
                    )
                    .child(
                        btn(p, "arrow-up", "", enable(Step(true)), cx)
                            .tooltip(ui::tip(p, "Previous match  Shift+Enter")),
                    )
                    .child(
                        btn(p, "arrow-down", "", enable(Step(false)), cx)
                            .tooltip(ui::tip(p, "Next match  Enter")),
                    )
                    .child(
                        btn(p, "x", "", SqlEdit(CloseFind), cx)
                            .tooltip(ui::tip(p, "Close search  Esc")),
                    ),
            )
            .when(b.replace, |d| {
                d.child(
                    line()
                        .pl(px(28.))
                        .child(
                            field_box(p, &b.replacement).debug_selector(|| "replace-input".into()),
                        )
                        .child(btn(p, "", "Replace", enable(Replace(false)), cx))
                        .child(btn(p, "", "Replace All", enable(Replace(true)), cx)),
                )
            })
    }
}
