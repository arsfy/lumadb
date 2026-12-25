use super::*;
use anyhow::{Context as _, Result, ensure};
use dialogs::{Cmd::*, box_view, error, footer, heading, muted, secondary, steps};

#[derive(Default)]
pub struct Transfer {
    pub skip: HashSet<usize>,
    pub changed: bool,
    file: String,
    pub(super) bytes: Vec<u8>,
    pub(super) source: Output,
    pub(super) scope: Option<Target>,
    pub(super) table: Option<String>,
    pub(super) columns: Vec<String>,
    preview: String,
}
const FIRST: usize = 4;
impl Transfer {
    fn delimiter(&self, choice: &str) -> u8 {
        match choice {
            "Tab" => b'\t',
            "Semicolon" => b';',
            "Pipe" => b'|',
            "Auto detect" => {
                let line = self.bytes.split(|c| *c == b'\n').next().unwrap_or_default();
                (*b"\t;|,")
                    .into_iter()
                    .max_by_key(|c| line.iter().filter(|x| *x == c).count())
                    .unwrap()
            }
            _ => b',',
        }
    }
    fn parse(&mut self, choice: &str, headers: bool) -> Result<()> {
        let mut rdr = csv::ReaderBuilder::new()
            .delimiter(self.delimiter(choice))
            .has_headers(headers)
            .from_reader(self.bytes.as_slice());
        let mut data = Output::default();
        for (i, s) in rdr.headers()?.iter().enumerate() {
            let name = if headers && !s.trim().is_empty() {
                s.trim().trim_start_matches('\u{feff}').to_owned()
            } else {
                format!("column_{}", i + 1)
            };
            data.cols.push(db::Column {
                name,
                ..Default::default()
            });
        }
        ensure!(
            !data.cols.is_empty() && data.cols.len() <= 512,
            "Choose a CSV file with 1–512 columns"
        );
        for row in rdr.records() {
            let record = row?;
            ensure!(
                (data.rows.len() + 1) * data.cols.len() <= 500000,
                "Import up to 500,000 cells at once"
            );
            data.rows
                .push(record.into_iter().map(|s| Some(s.to_owned())).collect());
        }
        data.total = data.rows.len();
        self.source = data;
        self.skip.clear();
        self.changed = false;
        Ok(())
    }
}
impl Dialog {
    pub(super) fn transfer_bytes(&self, limit: usize, cx: &App) -> Result<Vec<u8>> {
        let t = self.transfer.as_ref().unwrap();
        if self.val(1, cx) == "SQL" {
            return Ok(t.preview.as_bytes().to_vec());
        }
        let indices: Vec<_> = (0..t.source.cols.len())
            .filter(|i| !t.skip.contains(i))
            .collect();
        ensure!(!indices.is_empty(), "Include at least one column");
        let mut names = HashSet::new();
        let mut out = Output::default();
        for &i in &indices {
            let name = self.val(FIRST + i, cx).trim();
            ensure!(
                !name.is_empty() && names.insert(name.to_lowercase()),
                "Give each included column a distinct name"
            );
            out.cols.push(db::Column {
                name: name.to_owned(),
                ..t.source.cols[i].clone()
            });
        }
        let importing = matches!(self.kind, Form::Import);
        if !importing && self.val(1, cx) == "JSON" {
            out.rows = t
                .source
                .rows
                .iter()
                .take(limit)
                .map(|row| indices.iter().map(|&i| row[i].clone()).collect())
                .collect();
            return out.export(true, &(0..indices.len()).collect::<Vec<_>>());
        }
        let mut writer = csv::WriterBuilder::new()
            .delimiter(if importing {
                b','
            } else {
                t.delimiter(self.val(2, cx))
            })
            .from_writer(Vec::new());
        if self.option || importing {
            writer.write_record(out.cols.iter().map(|c| &c.name))?;
        }
        for row in t.source.rows.iter().take(limit) {
            writer.write_record(indices.iter().map(|&i| row[i].as_deref().unwrap_or("")))?;
        }
        Ok(writer.into_inner()?)
    }
}
impl Workspace {
    pub(super) fn transfer_dialog(&self, importing: bool, cx: &mut App) -> Dialog {
        let mut d = if importing {
            Dialog::new(Form::Import, "Import File", "Import")
        } else {
            Dialog::new(Form::Export, "Export Data", "Export")
        };
        let tab = self.tab();
        d.option = true;
        d.field(
            if importing {
                "Target table name"
            } else {
                "File name"
            },
            if importing { "" } else { &tab.title },
            cx,
        );
        d.field(
            "Format",
            if !importing && tab.data.cols.is_empty() {
                "SQL"
            } else {
                "CSV"
            },
            cx,
        );
        d.field(
            "Delimiter",
            if importing { "Auto detect" } else { "Comma" },
            cx,
        );
        d.field(
            "Rows",
            &format!("Current page ({})", tab.data.rows.len()),
            cx,
        );
        d.transfer = Some(Transfer {
            changed: true,
            ..Default::default()
        });
        d
    }
    pub(super) fn choose_file(&mut self, cx: &mut Cx) {
        let append = self
            .dialog
            .as_ref()
            .and_then(|d| d.transfer.as_ref())
            .is_some_and(|t| t.table.is_some());
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                if append {
                    "Open CSV"
                } else {
                    "Open CSV or SQL"
                }
                .into(),
            ),
        });
        self.import_paths(async move { picker.await? }, cx);
    }
    fn import_paths(
        &mut self,
        picker: impl std::future::Future<Output = Result<Option<Vec<PathBuf>>>> + 'static,
        cx: &mut Cx,
    ) {
        let token = self.dialog.as_ref().unwrap().fields[0].1.clone();
        cx.spawn(async move |view, cx| {
            let result: Result<_> = async {
                let Some(paths) = picker.await? else {
                    return Ok(None);
                };
                ensure!(paths.len() == 1, "Choose one file at a time");
                let path = paths.first().context("Choose a file")?;
                ensure!(path.is_file(), "Choose a regular CSV or SQL file");
                ensure!(
                    path.metadata()?.len() <= 4 * 1024 * 1024,
                    "Import files up to 4 MB"
                );
                let ext = path
                    .extension()
                    .and_then(|v| v.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                ensure!(
                    matches!(ext.as_str(), "csv" | "sql"),
                    "Choose a CSV or SQL file"
                );
                let bytes = std::fs::read(path)?;
                let stem = path
                    .file_stem()
                    .and_then(|v| v.to_str())
                    .unwrap_or("import")
                    .to_owned();
                Ok(Some((stem, ext, bytes)))
            }
            .await;
            let _ = view.update(cx, |s, cx| {
                if let Some(d) = s.dialog.as_mut()
                    && matches!(d.kind, Form::Import)
                    && d.page == 0
                    && d.fields[0].1 == token
                {
                    match result {
                        Ok(Some((stem, ext, bytes))) => {
                            let t = d.transfer.as_mut().unwrap();
                            if t.table.is_some() && ext != "csv" {
                                d.error = "Choose a CSV file to append rows".into();
                                cx.notify();
                                return;
                            }
                            t.file = format!("{stem}.{ext}");
                            t.bytes = bytes;
                            t.changed = true;
                            if t.table.is_none() {
                                d.fields[0].1.update(cx, |f, cx| f.set(stem, cx));
                            }
                            d.fields[1]
                                .1
                                .update(cx, |f, cx| f.set(ext.to_uppercase(), cx));
                            d.error.clear();
                        }
                        Err(e) => d.error = e.to_string(),
                        _ => {}
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }
    pub(super) fn transfer_next(&mut self, cx: &mut Cx) {
        let Some(mut d) = self.dialog.take() else {
            return;
        };
        d.error.clear();
        let result = (|| -> Result<()> {
            let importing = matches!(d.kind, Form::Import);
            if d.page == 0 {
                let values = d.values(cx);
                let t = d.transfer.as_mut().unwrap();
                if importing {
                    ensure!(!t.bytes.is_empty(), "Choose a CSV or SQL file first");
                    if values[1] == "SQL" {
                        t.preview = String::from_utf8(t.bytes.clone())?;
                        d.page = 2;
                        return Ok(());
                    }
                }
                ensure!(!values[0].trim().is_empty(), "Enter a name");
                if !importing && values[1] == "SQL" {
                    t.preview = self.tab().editor.read(cx).value.clone();
                    ensure!(
                        !t.preview.trim().is_empty(),
                        "Enter SQL in the editor before exporting"
                    );
                    d.page = 2;
                    return Ok(());
                }
                if t.changed {
                    if importing {
                        t.parse(&values[2], d.option)?;
                    } else if t.scope.is_some() {
                        t.changed = false;
                    } else {
                        let tab = self.tab();
                        let out = &tab.data;
                        if values[3].starts_with("All")
                            && out.total > out.rows.len()
                            && let Some(rows) = &out.local_rows
                        {
                            t.source = Output {
                                cols: out.cols.clone(),
                                rows: rows.clone(),
                                ..Default::default()
                            };
                            let mut page = out.page.clone();
                            page.index = 0;
                            page.size = rows.len();
                            t.source.refine(page);
                        } else if values[3].starts_with("All") && out.total > out.rows.len() {
                            let db = self
                                .session()
                                .and_then(|s| s.db.as_ref())
                                .context("Database busy")?;
                            t.source = db.execute(
                                &out.source,
                                Page {
                                    size: out.total,
                                    index: 0,
                                    ..out.page.clone()
                                },
                                Default::default(),
                            )?;
                        } else {
                            t.source = Output {
                                cols: out.cols.clone(),
                                rows: out.rows.clone(),
                                ..Default::default()
                            };
                        }
                        t.skip = tab.hidden.clone();
                        t.changed = false;
                    }
                    let mut used = HashSet::new();
                    let mut names = vec![];
                    for (i, col) in t.source.cols.iter().enumerate() {
                        let mut name = col.name.trim().to_owned();
                        if name.is_empty() {
                            name = format!("column_{}", i + 1);
                        }
                        if importing && t.table.is_some() {
                            name = t
                                .columns
                                .iter()
                                .find(|n| {
                                    n.eq_ignore_ascii_case(&name)
                                        && !used.contains(&n.to_lowercase())
                                })
                                .cloned()
                                .unwrap_or_default();
                            if name.is_empty() {
                                t.skip.insert(i);
                            }
                        } else {
                            let original = name.clone();
                            let mut n = 2;
                            while used.contains(&name.to_lowercase()) {
                                name = format!("{original}_{n}");
                                n += 1;
                            }
                        }
                        used.insert(name.to_lowercase());
                        names.push(name);
                    }
                    d.fields.truncate(FIRST);
                    for name in names {
                        d.field("Column", &name, cx);
                    }
                }
                d.page = 1;
            } else {
                let preview = String::from_utf8(d.transfer_bytes(8, cx)?)?;
                let t = d.transfer.as_mut().unwrap();
                if importing && let Some(table) = &t.table {
                    db::import_csv(table, preview.as_bytes(), Some(&t.columns))?;
                }
                t.preview = preview;
                d.page = 2;
            }
            Ok(())
        })();
        if let Err(e) = result {
            d.error = e.to_string();
        }
        self.dialog = Some(d);
    }
    pub(super) fn submit_transfer(
        &mut self,
        d: &Dialog,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Result<()> {
        let t = d.transfer.as_ref().unwrap();
        let target = t.scope.clone().unwrap_or_else(|| self.tab().target.clone());
        let name = d.val(0, cx).trim().to_owned();
        if matches!(d.kind, Form::Import) {
            if d.val(1, cx) == "SQL" {
                self.query(
                    target,
                    name,
                    d.transfer.as_ref().unwrap().preview.clone(),
                    cx,
                );
                self.toast("Review the SQL, then Run to apply", cx);
            } else {
                let bytes = d.transfer_bytes(usize::MAX, cx)?;
                let table = t.table.as_ref().unwrap_or(&name);
                let sql = if t.table.is_some() {
                    db::import_csv(table, &bytes, Some(&t.columns))?
                } else {
                    db::csv_script(table, &bytes)?
                };
                self.apply_write_at(target.clone(), &sql, cx)?;
                self.opened
                    .extend([target.key(), format!("{}Tables", target.key())]);
                self.action(Table(target, table.clone(), false), w, cx);
            }
        } else {
            ensure!(
                !name.contains(['/', '\\']),
                "Enter a file name without a path"
            );
            self.save_file(
                &format!(
                    "{}.{}",
                    name.rsplit_once('.')
                        .filter(|(_, ext)| matches!(
                            ext.to_ascii_lowercase().as_str(),
                            "csv" | "sql" | "json"
                        ))
                        .map_or(name.as_str(), |(stem, _)| stem),
                    d.val(1, cx).to_lowercase()
                ),
                d.transfer_bytes(usize::MAX, cx)?,
                cx,
            );
        }
        Ok(())
    }
    pub(super) fn transfer_view(&self, d: &Dialog, height: f32, cx: &Cx) -> Div {
        let p = self.theme;
        let t = d.transfer.as_ref().unwrap();
        let importing = matches!(d.kind, Form::Import);
        let sql = d.val(1, cx) == "SQL";
        let target = t.scope.as_ref().unwrap_or(&self.tab().target);
        let n = t.source.cols.len();
        let count = n.saturating_sub(t.skip.len());
        let mut content = col()
            .flex_none()
            .gap(px(14.))
            .px(px(22.))
            .pb(px(18.))
            .child(
                steps(
                    p,
                    if sql && importing {
                        &["Source", "Preview"]
                    } else if sql {
                        &["Destination", "Preview"]
                    } else if importing {
                        &["Source", "Mapping", "Preview"]
                    } else {
                        &["Destination", "Columns", "Preview"]
                    },
                    if sql { d.page.min(1) } else { d.page },
                    false,
                )
                .pb(px(13.))
                .border_b_1()
                .border_color(p.line),
            )
            .child(
                row()
                    .gap(px(9.))
                    .child(icon("database", 14., p.dim))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(self.settings.profiles[target.profile].name.clone()),
                    )
                    .child(muted(p, format!("/   {}", target.db)))
                    .child(gap())
                    .when(d.page != 0, |r| {
                        r.child(muted(
                            p,
                            if importing {
                                t.file.clone()
                            } else {
                                format!("{}.{}", d.val(0, cx), d.val(1, cx).to_lowercase())
                            },
                        ))
                    }),
            );
        if d.page == 0 {
            let check = hit(
                row()
                    .flex_1()
                    .gap(px(7.))
                    .child(ui::checkbox(p, d.option, false))
                    .child(if importing {
                        "First row contains column names"
                    } else {
                        "Include column names"
                    }),
                OptionToggle,
                cx,
            );
            let delim = d.combo(
                2,
                if importing {
                    &["Auto detect", "Comma", "Tab", "Semicolon", "Pipe"]
                } else {
                    &["Comma", "Tab", "Semicolon", "Pipe"]
                },
                p,
                cx,
            );
            if importing {
                let empty = t.file.is_empty();
                content = content.child(hit(
                    box_view(p)
                        .on_drop(cx.listener(|s, paths: &ExternalPaths, _, cx| {
                            s.import_paths(
                                std::future::ready(Ok(Some(paths.paths().to_vec()))),
                                cx,
                            );
                        }))
                        .h(px(122.))
                        .items_center()
                        .justify_center()
                        .border_color(p.selected)
                        .gap(px(6.))
                        .child(icon("file-text", 28., p.blue))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(14.))
                                .child(if empty {
                                    if t.table.is_some() {
                                        "Drop a CSV file here"
                                    } else {
                                        "Drop a CSV or SQL file here"
                                    }
                                    .to_owned()
                                } else {
                                    t.file.clone()
                                }),
                        )
                        .child(muted(
                            p,
                            if empty {
                                "Browse files · Up to 4 MB".to_owned()
                            } else {
                                format!(
                                    "{:.1} KB · Choose another file",
                                    t.bytes.len() as f32 / 1024.
                                )
                            },
                        )),
                    Panel(ChooseFile),
                    cx,
                ));
                if !sql {
                    content = content
                        .child(
                            row()
                                .gap(px(16.))
                                .when_else(
                                    t.table.is_some(),
                                    |r| {
                                        r.child(
                                            gap()
                                                .truncate()
                                                .child(format!("Append to {}", d.val(0, cx))),
                                        )
                                    },
                                    |r| r.child(d.input(0, p, cx)),
                                )
                                .child(delim),
                        )
                        .child(check.flex_none().h(px(27.)))
                        .child(muted(
                            p,
                            if t.table.is_some() {
                                "Map CSV fields to existing columns before appending."
                            } else {
                                "CSV imports create a table with text columns."
                            },
                        ));
                }
            } else {
                let out = if t.scope.is_some() {
                    &t.source
                } else {
                    &self.tab().data
                };
                content =
                    content.child(row().gap(px(16.)).child(d.input(0, p, cx)).child(d.combo(
                        1,
                        if t.scope.is_some() || self.tab().table.is_some() || self.tab().history {
                            &["CSV", "JSON"]
                        } else if out.cols.is_empty() {
                            &["SQL"]
                        } else {
                            &["CSV", "JSON", "SQL"]
                        },
                        p,
                        cx,
                    )));
                if d.val(1, cx) == "CSV" {
                    content =
                        content.child(row().gap(px(16.)).child(delim).child(check.mt(px(20.))));
                }
                if sql {
                    content = content.child(muted(p, "Export the current SQL editor contents."));
                } else {
                    content = content
                        .when(t.scope.is_none(), |r| {
                            r.child(
                                d.combo(
                                    3,
                                    &[
                                        &format!("Current page ({})", out.rows.len()),
                                        &format!("All matching rows ({})", out.total),
                                    ],
                                    p,
                                    cx,
                                )
                                .flex_none(),
                            )
                        })
                        .child(muted(
                            p,
                            format!(
                                "{} rows · {} source columns",
                                if d.val(3, cx).starts_with("All") {
                                    out.total
                                } else {
                                    out.rows.len()
                                },
                                out.cols.len()
                            ),
                        ));
                }
            }
        } else if d.page == 1 {
            content = content.child(
                row()
                    .child(muted(p, format!("{count} of {n} columns selected")))
                    .child(gap())
                    .child(hit(
                        div().text_color(p.blue).child("Select All"),
                        Panel(Include(None)),
                        cx,
                    )),
            );
            let mut grid = box_view(p).bg(p.bg).text_size(px(12.)).child(
                row()
                    .bg(p.head)
                    .h(px(27.))
                    .px(px(10.))
                    .text_color(p.dim)
                    .child(div().w(px(65.)).child("Include"))
                    .child(div().w(px(160.)).child("Source column"))
                    .child(div().w(px(193.)).child("Sample value"))
                    .child(if importing {
                        "Target column"
                    } else {
                        "Export name"
                    }),
            );
            let mut list = col().max_h(px(260.)).id("mapping").overflow_y_scroll();
            for (i, c) in t.source.cols.iter().enumerate() {
                let sample = if t.source.rows.is_empty() {
                    String::new()
                } else {
                    t.source.visible(0, i)
                };
                list = list.child(
                    row()
                        .flex_none()
                        .h(px(36.))
                        .px(px(10.))
                        .border_t_1()
                        .border_color(p.grid)
                        .child(hit(
                            row()
                                .id(("include-column", i))
                                .w(px(65.))
                                .h_full()
                                .pl(px(17.))
                                .tooltip(ui::tip(
                                    p,
                                    if t.skip.contains(&i) {
                                        "Include column"
                                    } else {
                                        "Exclude column"
                                    },
                                ))
                                .child(ui::checkbox(p, !t.skip.contains(&i), false)),
                            Panel(Include(Some(i))),
                            cx,
                        ))
                        .child(div().w(px(160.)).truncate().child(c.name.clone()))
                        .child(div().w(px(193.)).truncate().child(sample))
                        .when_else(
                            importing && t.table.is_some(),
                            |r| {
                                r.child(hit(
                                    row()
                                        .flex_1()
                                        .h(px(29.))
                                        .rounded(px(5.))
                                        .border_1()
                                        .border_color(p.line)
                                        .px(px(8.))
                                        .child(
                                            gap().truncate().child(
                                                if d.val(FIRST + i, cx).is_empty() {
                                                    "Choose column"
                                                } else {
                                                    d.val(FIRST + i, cx)
                                                }
                                                .to_owned(),
                                            ),
                                        )
                                        .child(icon("chevron-down", 13., p.dim)),
                                    Panel(Options(FIRST + i, t.columns.clone())),
                                    cx,
                                ))
                            },
                            |r| r.child(field_box(p, &d.fields[FIRST + i].1)),
                        ),
                );
            }
            grid = grid.child(list);
            content = content.child(grid);
        } else {
            content = content.child(muted(
                p,
                if sql {
                    if importing {
                        "SQL script · Review before running"
                    } else {
                        "SQL script · Editor contents"
                    }
                    .into()
                } else {
                    format!(
                        "{}{} rows · {count} columns · First 8 shown",
                        if importing {
                            format!(
                                "{} {} · ",
                                if t.table.is_some() {
                                    "Append to"
                                } else {
                                    "Create"
                                },
                                d.val(0, cx)
                            )
                        } else {
                            String::new()
                        },
                        t.source.rows.len()
                    )
                },
            ));
            let mut preview = col()
                .id("data-preview")
                .max_h(px(260.))
                .overflow_y_scroll()
                .overflow_x_scroll();
            if importing && !sql {
                for (i, record) in csv::ReaderBuilder::new()
                    .has_headers(false)
                    .from_reader(t.preview.as_bytes())
                    .records()
                    .flatten()
                    .enumerate()
                {
                    preview = preview.child(
                        row()
                            .flex_none()
                            .h(px(27.))
                            .border_b_1()
                            .border_color(p.line)
                            .when(i == 0, |r| r.bg(p.head))
                            .children(record.iter().map(|v| {
                                div()
                                    .w(px((638. / count.max(1) as f32).max(85.)))
                                    .px(px(9.))
                                    .truncate()
                                    .child(v.to_owned())
                            })),
                    );
                }
            } else {
                preview = preview
                    .p(px(12.))
                    .font_family("Menlo")
                    .line_height(px(20.))
                    .child(t.preview.chars().take(8000).collect::<String>());
            }
            content = content.child(box_view(p).text_size(px(12.)).bg(p.bg).child(preview));
        }
        col()
            .w(px(686.))
            .child(heading(p, d, cx))
            .child(
                col()
                    .max_h(px(height - 160.))
                    .id("transfer")
                    .overflow_y_scroll()
                    .child(content),
            )
            .child(error(d))
            .child(
                footer(p)
                    .child(secondary(p, "Cancel", Cancel, cx))
                    .child(gap())
                    .when(d.page > 0, |r| {
                        r.child(secondary(
                            p,
                            "Back",
                            Panel(Category(if sql { 0 } else { d.page - 1 })),
                            cx,
                        ))
                    })
                    .child(primary(
                        if d.page < 2 {
                            "Next  →"
                        } else if sql && importing {
                            "Open in Query"
                        } else {
                            &d.button
                        },
                        Submit,
                        cx,
                    )),
            )
    }
}
#[cfg(test)]
mod tests {
    use super::Transfer;
    #[test]
    fn import_delimiter_and_headers() {
        let mut t = Transfer {
            bytes: b"id;note\n1;\"a,b\"\n2;c\n".to_vec(),
            ..Default::default()
        };
        t.parse("Auto detect", true).unwrap();
        assert_eq!(t.source.visible(0, 1), "a,b");
        t.parse("Semicolon", false).unwrap();
        assert_eq!(t.source.cols[0].name, "column_1");
        assert_eq!(t.source.rows.len(), 3);
    }
}
