use super::*;
use chrono::{Datelike, Local, Months, NaiveDate, NaiveTime, Timelike};
use regex::Regex;
use std::sync::LazyLock;

#[derive(Clone, Copy)]
pub(super) struct Kind {
    date: bool,
    time: bool,
    zone: bool,
}

impl Kind {
    pub fn for_column(col: &db::Column) -> Option<Self> {
        if !col.enum_values.is_empty() {
            return None;
        }
        static TYPE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)^(DATE|TIME|TIMETZ|DATETIME|TIMESTAMP|TIMESTAMPTZ)(?:\([0-9]+\))?(?: (WITH|WITHOUT) TIME ZONE)?$").unwrap()
        });
        let parts = TYPE.captures(col.ty.trim())?;
        let base = parts[1].to_ascii_uppercase();
        Some(Self {
            date: !matches!(base.as_str(), "TIME" | "TIMETZ"),
            time: base != "DATE",
            zone: base.ends_with("TZ")
                || parts
                    .get(2)
                    .is_some_and(|v| v.as_str().eq_ignore_ascii_case("WITH")),
        })
    }

    pub fn has_date(self) -> bool {
        self.date
    }

    pub fn hint(self) -> &'static str {
        match (self.date, self.time, self.zone) {
            (true, false, _) => "YYYY-MM-DD",
            (false, _, true) => "HH:mm:ss±HH:mm",
            (false, _, _) => "HH:mm:ss",
            (_, _, true) => "YYYY-MM-DD HH:mm:ss±HH:mm",
            _ => "YYYY-MM-DD HH:mm:ss",
        }
    }

    pub fn valid(self, value: &str) -> bool {
        self.parse(value).is_some()
    }

    fn parse(self, value: &str) -> Option<Parts> {
        static VALUE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
                r"^(?:([0-9]{4}-[0-9]{2}-[0-9]{2}))?",
                r"(?:([ T]?)([0-9]{2}:[0-9]{2}(?::[0-9]{2})?)",
                r"(\.[0-9]+)?(Z|[+-](?:[01][0-9]|2[0-3])(?::?[0-5][0-9](?::?[0-5][0-9])?)?)?)?$"
            ))
            .unwrap()
        });
        let c = VALUE.captures(value)?;
        let part = |i| c.get(i).map_or("", |m| m.as_str());
        if self.date != c.get(1).is_some()
            || self.time != c.get(3).is_some()
            || (self.date && self.time && part(2).is_empty())
            || (!self.date && !part(2).is_empty())
        {
            return None;
        }
        let mut parts = Parts::default();
        if self.date {
            parts.date = part(1).parse().ok()?;
        }
        if self.time {
            parts.time = NaiveTime::parse_from_str(
                part(3),
                if part(3).len() == 5 {
                    "%H:%M"
                } else {
                    "%H:%M:%S"
                },
            )
            .ok()?;
            parts.separator = part(2).to_owned();
            parts.suffix = format!("{}{}", part(4), part(5));
        }
        Some(parts)
    }

    fn format(self, value: &Parts) -> String {
        let mut result = String::new();
        if self.date {
            result.push_str(&value.date.to_string());
        }
        if self.time {
            if self.date {
                result.push_str(&value.separator);
            }
            result.push_str(&value.time.format("%H:%M:%S").to_string());
            result.push_str(&value.suffix);
        }
        result
    }

    fn now(self) -> Parts {
        let now = Local::now();
        Parts {
            date: now.date_naive(),
            time: now.time(),
            separator: " ".into(),
            suffix: if self.zone {
                now.format("%:z").to_string()
            } else {
                String::new()
            },
        }
    }
}

// Keep the original fractional digits and UTC offset when changing the
// calendar or a single clock component. The database still receives text.
#[derive(Clone, Default)]
struct Parts {
    date: NaiveDate,
    time: NaiveTime,
    separator: String,
    suffix: String,
}

impl Parts {
    fn step(&self, unit: usize, direction: i32) -> Self {
        let t = self.time;
        let wrap = |n: u32, limit| (n as i32 + direction).rem_euclid(limit) as u32;
        let time = match unit {
            0 => t.with_hour(wrap(t.hour(), 24)),
            1 => t.with_minute(wrap(t.minute(), 60)),
            _ => t.with_second(wrap(t.second(), 60)),
        }
        .unwrap();
        Self {
            time,
            ..self.clone()
        }
    }
}

impl Workspace {
    pub(super) fn temporal_picker(&self, kind: Kind, value: Option<&str>, cx: &Cx) -> Div {
        let p = self.theme;
        let parsed = value.and_then(|v| kind.parse(v));
        let now = kind.now();
        let mut parts = parsed.clone().unwrap_or_else(|| now.clone());
        if parsed.is_none() && kind.date {
            parts.time = NaiveTime::default();
        }
        let change = |element: Stateful<Div>, next: &Parts| {
            let text = kind.format(next);
            element.cursor_pointer().on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, _, w, cx| {
                    cx.stop_propagation();
                    if let Some(edit) = &mut s.edit {
                        edit.month = None;
                        edit.fields[edit.active]
                            .input
                            .update(cx, |f, cx| f.replace_all(&text, w, cx));
                        cx.notify();
                    }
                }),
            )
        };
        let mut panel = col()
            .debug_selector(|| "temporal-picker".into())
            .w(px(246.))
            .p(px(10.))
            .gap(px(6.));
        // PostgreSQL infinity, MySQL durations, and partial manual input have
        // no reliable calendar/clock representation. Never substitute "now".
        let manual = parsed.is_none() && value.is_some_and(|s| !s.is_empty());
        if manual {
            panel = panel.child(
                div()
                    .debug_selector(|| "temporal-manual".into())
                    .text_color(p.dim)
                    .child(kind.hint()),
            );
        }
        if kind.date && !manual {
            let start = self
                .edit
                .as_ref()
                .and_then(|d| d.month)
                .unwrap_or(parts.date)
                .with_day(1)
                .unwrap();
            let nav = |name: &'static str, hint: &'static str, month: Option<NaiveDate>| {
                row()
                    .size(px(24.))
                    .rounded(px(5.))
                    .justify_center()
                    .id(name)
                    .debug_selector(|| format!("month-{name}"))
                    .tooltip(ui::tip(p, hint))
                    .hover(move |r| r.bg(p.hover))
                    .cursor_pointer()
                    .child(icon(name, 14., p.dim))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(edit) = &mut s.edit {
                                edit.month = month;
                                cx.notify();
                            }
                        }),
                    )
            };
            panel = panel
                .child(
                    row()
                        .child(nav(
                            "chevron-left",
                            "Previous month",
                            start.checked_sub_months(Months::new(1)),
                        ))
                        .child(
                            gap()
                                .text_center()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(start.format("%B %Y").to_string()),
                        )
                        .child(nav(
                            "chevron-right",
                            "Next month",
                            start.checked_add_months(Months::new(1)),
                        )),
                )
                .child(
                    row().text_color(p.dim).text_size(px(11.)).children(
                        ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"]
                            .map(|day| gap().text_center().child(day)),
                    ),
                );
            let mut weeks = col();
            let offset = start.weekday().num_days_from_monday();
            for week in 0..6 {
                let mut line = row();
                for weekday in 0..7 {
                    let day = (week * 7 + weekday + 1u32).saturating_sub(offset);
                    let Some(date) = start.with_day(day) else {
                        line = line.child(gap());
                        continue;
                    };
                    let selected = parsed.is_some() && date == parts.date;
                    let button = gap()
                        .h(px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .id(("day", day))
                        .debug_selector(|| format!("day-{date}"))
                        .rounded(px(5.))
                        .when(date == now.date, |d| {
                            d.text_color(p.blue).font_weight(FontWeight::BOLD)
                        })
                        .when(selected, |d| d.bg(p.selected).text_color(p.blue))
                        .hover(|s| if selected { s } else { s.bg(p.hover) })
                        .child(day.to_string());
                    line = line.child(change(
                        button,
                        &Parts {
                            date,
                            ..parts.clone()
                        },
                    ));
                }
                weeks = weeks.child(line.h(px(24.)));
            }
            panel = panel.child(weeks);
        }
        if kind.time && !manual {
            let mut clock = row().gap(px(4.)).justify_center().when(kind.date, |d| {
                d.border_t_1().border_color(p.grid).pt(px(6.))
            });
            let t = parts.time;
            for (i, n) in [t.hour(), t.minute(), t.second()].into_iter().enumerate() {
                if i > 0 {
                    clock = clock.child(":");
                }
                let step = |name: &'static str, direction| {
                    change(
                        row()
                            .h(px(17.))
                            .w(px(45.))
                            .justify_center()
                            .rounded(px(4.))
                            .id((name, i))
                            .debug_selector(|| format!("clock-{i}-{name}"))
                            .tooltip(ui::tip(
                                p,
                                if direction > 0 {
                                    ["Increase hour", "Increase minute", "Increase second"][i]
                                } else {
                                    ["Decrease hour", "Decrease minute", "Decrease second"][i]
                                },
                            ))
                            .hover(move |r| r.bg(p.hover))
                            .child(icon(name, 13., p.dim)),
                        &parts.step(i, direction),
                    )
                };
                clock = clock.child(
                    col()
                        .items_center()
                        .rounded(px(5.))
                        .bg(p.input)
                        .child(step("chevron-up", 1))
                        .child(format!("{n:02}"))
                        .child(step("chevron-down", -1)),
                );
            }
            panel = panel.child(clock);
        }
        panel.child(
            row()
                .border_t_1()
                .border_color(p.grid)
                .pt(px(7.))
                .child(change(
                    row()
                        .id("set-now")
                        .h(px(25.))
                        .px(px(5.))
                        .text_color(p.blue)
                        .rounded(px(4.))
                        .hover(move |r| r.bg(p.hover))
                        .child(if kind.time { "Now" } else { "Today" }),
                    &now,
                ))
                .child(gap())
                .child(btn(p, "", "Cancel", Cancel, cx))
                .child(primary("Save", Submit, cx).debug_selector(|| "temporal-save".into())),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Kind, db};
    fn kind(ty: &str) -> Option<Kind> {
        Kind::for_column(&db::Column {
            ty: ty.into(),
            ..Default::default()
        })
    }
    #[test]
    fn temporal_edits_preserve_precision_offsets_and_dates() {
        for (ty, old, new) in [
            (
                "TIMESTAMPTZ(6)",
                "2024-02-29 13:59:04.005600+08",
                "2024-02-29 13:00:04.005600+08",
            ),
            (
                "timestamp(3) with time zone",
                "2025-01-02T12:09:30.010-03:30",
                "2025-01-02T12:10:30.010-03:30",
            ),
            ("TIMETZ", "23:32:59+00:00", "23:33:59+00:00"),
            ("TIME(3)", "08:05:01.010", "08:06:01.010"),
            ("DATETIME", "2025-06-02 12:19:37", "2025-06-02 12:20:37"),
        ] {
            let k = kind(ty).unwrap();
            assert_eq!(k.format(&k.parse(old).unwrap().step(1, 1)), new);
        }
        let d = kind("DATE").unwrap();
        assert!(d.valid("2024-02-29"));
        assert!(!d.valid("2025-02-29"));
        assert!(!d.valid("2024-02-29 00:00:00"));
        for ty in [
            "TEXT",
            "INTERVAL",
            "DATE[]",
            "timestamp_range",
            "VARCHAR(20)",
        ] {
            assert!(kind(ty).is_none());
        }
    }
}
