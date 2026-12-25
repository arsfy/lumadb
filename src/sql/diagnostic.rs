use super::{Dialect, statements, tokens};
use sqlx::postgres::{PgDatabaseError, PgErrorPosition};
use std::ops::Range;

#[derive(Debug)]
pub struct Location {
    message: String,
    offset: usize,
}
impl std::fmt::Display for Location {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

fn unique(text: &str, part: &str) -> Option<usize> {
    if part.is_empty() {
        return None;
    }
    let mut hits = text.match_indices(part);
    let (at, _) = hits.next()?;
    hits.next().is_none().then_some(at)
}

fn mysql(text: &str, message: &str) -> Option<usize> {
    let (description, line) = message.rsplit_once(" at line ")?;
    let line = line.parse::<usize>().ok()?.checked_sub(1)?;
    let start = text
        .split_inclusive('\n')
        .take(line)
        .map(str::len)
        .sum::<usize>();
    let tail = text.get(start..)?;
    if let Some((_, near)) = description.split_once(" near '")
        && let Some(near) = near.strip_suffix('\'')
    {
        if near.is_empty() {
            return Some(text.trim_end().len());
        }
        if let Some(pos) = tail.find(near)
            && !tail[..pos].contains('\n')
        {
            return Some(start + pos);
        }
    }
    Some(text.len() - tail.trim_start().len())
}

// A driver may execute a generated COUNT or paginated wrapper. Keep only
// positions inside the user's SQL and preserve the original driver error.
pub fn remote_offset(
    error: &sqlx::Error,
    executed: &str,
    source: &str,
    completed: usize,
) -> Option<usize> {
    let db = error.as_database_error()?;
    let offset = if let Some(pg) = db.try_downcast_ref::<PgDatabaseError>() {
        let PgErrorPosition::Original(position) = pg.position()? else {
            return None;
        };
        executed
            .char_indices()
            .map(|(i, _)| i)
            .chain([executed.len()])
            .nth(position.checked_sub(1)?)?
    } else {
        let start = if completed == 0 {
            0
        } else {
            statements(executed, Dialect::My).get(completed)?.start
        };
        start + mysql(&executed[start..], db.message())?
    };
    if source == executed {
        return Some(offset);
    }
    let base = crate::db::statement_start(source)
        .trim_end_matches(';')
        .trim_end();
    let sql_start = source.trim_end().len() - crate::db::statement_start(source).len();
    if let Some(at) = executed.rfind(base) {
        let inner = offset.checked_sub(at)?;
        return (inner <= base.len()).then_some(sql_start + inner);
    }
    // A direct table count only shares the FROM clause.
    let from = base.to_ascii_uppercase().find(" FROM ")?;
    let suffix = &base[from..];
    let inner = offset.checked_sub(executed.rfind(suffix)?)?;
    (inner <= suffix.len()).then_some(sql_start + from + inner)
}

pub fn located(error: anyhow::Error, offset: Option<usize>) -> anyhow::Error {
    let Some(offset) = offset else { return error };
    let message = error.to_string();
    error.context(Location { message, offset })
}

pub fn range(error: &anyhow::Error, sql: &str, dialect: Dialect) -> Option<Range<usize>> {
    let pos = if let Some(loc) = error.downcast_ref::<Location>() {
        loc.offset
    } else {
        let (cause, completed) = error
            .downcast_ref::<crate::db::BatchFailure>()
            .map_or((error, 0), |e| (&e.cause, e.completed.len()));
        match cause.downcast_ref::<rusqlite::Error>()? {
            rusqlite::Error::SqlInputError {
                sql: fragment,
                offset,
                ..
            } => {
                let base = sql
                    .strip_suffix(fragment)
                    .map(str::len)
                    .or_else(|| unique(sql, fragment))?;
                base + usize::try_from(*offset).ok()?
            }
            rusqlite::Error::SqliteFailure(_, Some(message)) => {
                let span = statements(sql, Dialect::Lite).get(completed)?.clone();
                let text = &sql[span.clone()];
                if message == "incomplete input" {
                    span.start + text.trim_end().len()
                } else {
                    let word = [
                        "no such table: ",
                        "no such column: ",
                        "no such function: ",
                        "ambiguous column name: ",
                    ]
                    .into_iter()
                    .find_map(|s| message.strip_prefix(s))?;
                    span.start + unique(text, word)?
                }
            }
            _ => return None,
        }
    };
    let tail = sql.get(pos..)?;
    let end = tokens(tail, dialect)
        .first()
        .filter(|t| t.range.start == 0)
        .map_or_else(
            || tail.chars().next().map_or(0, char::len_utf8),
            |t| t.range.end,
        );
    Some(pos..pos + end)
}

#[cfg(test)]
mod tests {
    use super::mysql;
    #[test]
    fn mysql_line_and_near() {
        let sql = "select '水',\n abc xyz";
        assert_eq!(mysql(sql, "syntax near 'xyz' at line 2"), sql.find("xyz"));
        assert_eq!(mysql(sql, "syntax near '' at line 2"), Some(sql.len()));
    }
}
