//! Staged edits reference the unchanged, visible result page until Apply or Discard.
use super::*;
use anyhow::{Context as _, Result, ensure};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone)]
pub(super) enum Change {
    Delete,
    Update(BTreeMap<usize, Option<String>>),
}
pub(super) type Changes = BTreeMap<usize, Change>;

#[derive(Default)]
pub(super) struct Draft {
    pub selected: BTreeSet<usize>,
    anchor: Option<usize>,
    pub pending: Changes,
}

#[derive(Clone, Copy)]
pub(super) enum Cmd {
    Start,
    Toggle(usize, bool),
    All,
    Edit,
    Delete,
    Undo,
    Discard,
    Apply,
}

impl Tab {
    pub(super) fn pending_rows(&self) -> bool {
        self.row_draft.is_some() || self.batch.as_ref().is_some_and(|b| !b.pending.is_empty())
    }
    pub(super) fn can_batch(&self) -> bool {
        !self.data.rows.is_empty()
            && self
                .data
                .editable
                .as_ref()
                .is_some_and(|s| s.join.is_none())
    }
    fn batch_columns(&self) -> Vec<String> {
        self.data
            .editable
            .iter()
            .flat_map(|s| &s.fields)
            .enumerate()
            .filter(|(i, f)| {
                !f.readonly
                    && !f.key
                    && !f.linked
                    && !self.hidden.contains(i)
                    && self.data.cols[*i].ty != "BLOB"
            })
            .map(|(_, f)| f.name.clone())
            .collect()
    }
}

impl Workspace {
    pub(super) fn batch_action(&mut self, cmd: Cmd, w: &mut Window, cx: &mut Cx) -> Result<()> {
        ensure!(
            self.active_busy().is_none(),
            "Wait for the current operation"
        );
        let t = self.tab_mut();
        if matches!(cmd, Cmd::Start) {
            ensure!(
                t.batch.is_none() && t.can_batch(),
                "Select an editable table first"
            );
            t.inspect = false;
            t.batch = Some(Draft::default());
            self.focus.focus(w, cx);
            return Ok(());
        }
        let b = t.batch.as_mut().context("Start a batch first")?;
        match cmd {
            Cmd::Start => unreachable!(),
            Cmd::Toggle(r, shift) => {
                ensure!(r < t.data.rows.len(), "Select a row");
                if shift && let Some(from) = b.anchor {
                    b.selected.extend(from.min(r)..=from.max(r));
                } else {
                    if !b.selected.insert(r) {
                        b.selected.remove(&r);
                    }
                    b.anchor = Some(r);
                }
            }
            Cmd::All => {
                if b.selected.len() == t.data.rows.len() {
                    b.selected.clear()
                } else {
                    b.selected.extend(0..t.data.rows.len());
                }
                b.anchor = None;
            }
            Cmd::Edit => {
                let count = b.selected.len();
                ensure!(count > 0, "Select rows first");
                ensure!(
                    !b.selected
                        .iter()
                        .any(|r| matches!(b.pending.get(r), Some(Change::Delete))),
                    "Undo deletion before editing these rows"
                );
                let columns = t.batch_columns();
                let first = columns
                    .first()
                    .context("No editable non-key columns are visible")?;
                let name = t
                    .selected
                    .and_then(|(_, i)| t.data.editable.as_ref()?.fields.get(i))
                    .map(|f| &f.name)
                    .filter(|n| columns.contains(n))
                    .unwrap_or(first)
                    .clone();
                let mut d = Dialog::new(
                    Form::BatchValue(columns),
                    &format!("Set Value · {count} selected"),
                    "Stage changes",
                );
                d.field("Column", &name, cx);
                d.field("Value", "", cx);
                self.show_dialog(d, w, cx);
            }
            Cmd::Delete | Cmd::Undo => {
                for r in &b.selected {
                    if matches!(cmd, Cmd::Undo) {
                        b.pending.remove(r);
                    } else {
                        b.pending.insert(*r, Change::Delete);
                    }
                }
                b.selected.clear();
                b.anchor = None;
            }
            Cmd::Discard => {
                t.batch = None;
                self.load_active(cx);
            }
            Cmd::Apply => {
                ensure!(!b.pending.is_empty(), "No changes to apply");
                let deletes = b
                    .pending
                    .values()
                    .filter(|c| matches!(c, Change::Delete))
                    .count();
                if deletes > 0 {
                    let mut d = Dialog::new(Form::BatchDelete, "Apply Changes", "Apply");
                    let table = &t.data.editable.as_ref().unwrap().base.table;
                    d.info = format!(
                        "Apply changes to {} / {table}?\nUpdates: {}    Deletions: {deletes}",
                        t.target.db,
                        b.pending.len() - deletes
                    );
                    self.show_dialog(d, w, cx);
                } else {
                    self.apply_batch(w, cx)?
                }
            }
        }
        Ok(())
    }

    pub(super) fn stage_value(&mut self, d: &Dialog, cx: &App) -> Result<()> {
        let t = self.tab_mut();
        let name = d.val(0, cx);
        ensure!(
            t.batch_columns().iter().any(|n| n == name),
            "Select an editable column"
        );
        let src = t.data.editable.as_ref().context("Read-only results")?;
        let i = src
            .fields
            .iter()
            .position(|f| f.name == name)
            .context("Unknown column")?;
        let value = (!d.option).then(|| d.val(1, cx).to_owned());
        row_edit::parse_value(&t.data, i, value.as_deref(), src.dialect.is_some())
            .map_err(|(_, e)| anyhow::anyhow!(e))?;
        let b = t.batch.as_mut().context("No pending batch")?;
        for r in &b.selected {
            let change = b
                .pending
                .entry(*r)
                .or_insert_with(|| Change::Update(Default::default()));
            if let Change::Update(fields) = change {
                if value == t.data.rows[*r][i] {
                    fields.remove(&i);
                } else {
                    fields.insert(i, value.clone());
                }
                if fields.is_empty() {
                    b.pending.remove(r);
                }
            }
        }
        b.selected.clear();
        b.anchor = None;
        Ok(())
    }

    pub(super) fn batch_footer(&self, bar: Div, b: &Draft, cx: &Cx) -> Div {
        let p = self.theme;
        if let Some((_, label)) = self.row_write().filter(|(id, _)| *id == self.tab().id) {
            return bar.gap(px(8.)).child(ui::spinner(p)).child(label);
        }
        let n = b.selected.len();
        let pending = b.pending.len();
        let action = |cmd| if n > 0 { Batch(cmd) } else { Noop };
        bar.child(div().flex_none().mr(px(5.)).child(format!("{n} selected")))
            .child(
                btn(p, "pencil", "Set value", action(Cmd::Edit), cx)
                    .debug_selector(|| "batch-edit".into()),
            )
            .child(btn(p, "trash", "Delete", action(Cmd::Delete), cx))
            .child(ui::icon_btn(
                p,
                "undo-2",
                "Undo changes to selected rows",
                if b.selected.iter().any(|r| b.pending.contains_key(r)) {
                    Batch(Cmd::Undo)
                } else {
                    Noop
                },
                cx,
            ))
            .child(gap())
            .child(btn(
                p,
                "",
                if pending == 0 { "Done" } else { "Discard" },
                Batch(Cmd::Discard),
                cx,
            ))
            .when(pending > 0, |bar| {
                bar.child(
                    primary(&format!("Apply ({pending})"), Batch(Cmd::Apply), cx)
                        .h(px(24.))
                        .debug_selector(|| "batch-apply".into()),
                )
            })
    }
}
