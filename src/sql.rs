//! Lex only for editor boundaries and suggestions. Run All passes the original
//! script to the driver's native batch implementation.
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    Pg,
    My,
    Lite,
}
impl Dialect {
    pub fn for_engine(kind: &str) -> Self {
        match kind {
            "PostgreSQL" => Self::Pg,
            "MySQL" => Self::My,
            _ => Self::Lite,
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Word,
    Symbol,
    Comment,
    Quoted,
    String,
}
struct Token {
    kind: Kind,
    range: Range<usize>,
}

fn tokens(s: &str, d: Dialect) -> Vec<Token> {
    use Kind::*;
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let start = i;
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let tail = &s[i..];
        let kind = if (tail.starts_with("--")
            && (d != Dialect::My || b.get(i + 2).is_none_or(u8::is_ascii_whitespace)))
            || (d == Dialect::My && c == b'#')
        {
            i += tail.find(['\r', '\n']).unwrap_or(tail.len());
            Comment
        } else if tail.starts_with("/*") {
            i += 2;
            let mut depth = 1;
            while i < b.len() && depth > 0 {
                if b[i..].starts_with(b"*/") {
                    depth -= 1;
                    i += 2
                } else if d == Dialect::Pg && b[i..].starts_with(b"/*") {
                    depth += 1;
                    i += 2
                } else {
                    i += 1
                }
            }
            Comment
        } else if c == b'$'
            && d == Dialect::Pg
            && let Some(tag) = dollar_tag(tail)
        {
            i += tag.len();
            i = s[i..].find(tag).map_or(s.len(), |n| i + n + tag.len());
            String
        } else if matches!(c, b'\'' | b'"')
            || (c == 96 && d != Dialect::Pg)
            || (c == b'[' && d == Dialect::Lite)
        {
            let delimiter = if c == b'[' { b']' } else { c };
            let escapes = d == Dialect::Pg
                && c == b'\''
                && i > 0
                && matches!(b[i - 1], b'e' | b'E')
                && (i < 2 || !word(b[i - 2]));
            i += 1;
            while i < b.len() {
                if b[i] == delimiter {
                    i += 1;
                    if delimiter == b']' || b.get(i) != Some(&delimiter) {
                        break;
                    }
                    i += 1;
                } else if escapes && b[i] == b'\\' && i + 1 < b.len() {
                    i += 2;
                } else {
                    i += 1
                }
            }
            if c == b'\'' { String } else { Quoted }
        } else if word(c) {
            i += 1;
            while i < b.len() && word(b[i]) {
                i += 1
            }
            Word
        } else {
            i += 1;
            Symbol
        };
        out.push(Token {
            kind,
            range: start..i,
        });
    }
    out
}
fn word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c >= 128 || matches!(c, b'_' | b'$')
}
fn dollar_tag(text: &str) -> Option<&str> {
    let end = text[1..].find('$')? + 1;
    let tag = &text[1..end];
    if tag.as_bytes().first().is_some_and(u8::is_ascii_digit) || !tag.bytes().all(word) {
        return None;
    }
    Some(&text[..=end])
}

pub fn statements(sql: &str, d: Dialect) -> Vec<Range<usize>> {
    let mut out = vec![];
    let mut start = 0;
    let mut code = false;
    let mut create = false;
    let mut routine = false;
    let mut depth = 0usize;
    let mut after_end = false;
    for t in tokens(sql, d) {
        if t.kind == Kind::Comment {
            continue;
        }
        let text = &sql[t.range.clone()];
        if text == ";" && depth == 0 {
            if code {
                out.push(start..t.range.end);
            }
            start = t.range.end;
            code = false;
            create = false;
            routine = false;
            after_end = false;
            continue;
        }
        if !code {
            create = text.eq_ignore_ascii_case("create");
            code = true;
        }
        if create && t.kind == Kind::Word {
            let term = text.to_ascii_uppercase();
            if term == "TRIGGER"
                || (d != Dialect::Lite
                    && matches!(term.as_str(), "FUNCTION" | "PROCEDURE" | "EVENT"))
            {
                routine = true;
            }
            if routine {
                if term == "END" {
                    depth = depth.saturating_sub(1);
                } else if term == "BEGIN"
                    || (!after_end
                        && depth > 0
                        && (term == "CASE"
                            || d == Dialect::My
                                && matches!(term.as_str(), "IF" | "LOOP" | "REPEAT" | "WHILE")))
                {
                    depth += 1;
                }
                after_end = term == "END";
            }
        }
    }
    if code {
        out.push(start..sql.len());
    }
    out
}

pub fn current(sql: &str, cursor: usize, d: Dialect) -> Option<&str> {
    let ranges = statements(sql, d);
    let cursor = cursor.min(sql.len());
    let range = ranges
        .iter()
        .find(|r| r.contains(&cursor))
        .or_else(|| ranges.last().filter(|r| sql[r.end..].trim().is_empty()))?;
    Some(sql[range.clone()].trim())
}

#[cfg(test)]
mod tests {
    use super::{Dialect::*, current, statements};
    #[test]
    fn quoted_delimiters_and_routines() {
        for (d, s) in [
            (
                Pg,
                "/* outer /* ; */ ; */ SELECT 'a;''水', E'it\\'s;';\nSELECT 2;",
            ),
            (Pg, "DO $body$ BEGIN PERFORM ';'; END; $body$; SELECT 2;"),
            (My, "# ;\nSELECT 1 AS `a;b`; SELECT 2;"),
            (
                Lite,
                "CREATE TRIGGER t AFTER INSERT ON x BEGIN UPDATE x SET a=CASE WHEN new.b THEN ';' END; SELECT 1; END; SELECT 2;",
            ),
            (Lite, "SELECT ';' AS [a;b]; -- ;\n SELECT 2;"),
        ] {
            assert_eq!(statements(s, d).len(), 2, "{s}");
            assert!(
                current(s, s.find("SELECT 2").unwrap(), d)
                    .unwrap()
                    .ends_with("SELECT 2;")
            );
            assert!(current(s, s.len(), d).unwrap().ends_with("SELECT 2;"));
        }
        assert!(current("-- ;\n/*skip*/", 0, Pg).is_none());
    }
}
