//! Lex only for editor boundaries and suggestions. Run All passes the original
//! script to the driver's native batch implementation.
pub mod diagnostic;
mod scope;
pub mod structure;
#[cfg(test)]
mod tests;
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    statement_spans(sql, d, tokens(sql, d))
}

fn statement_spans(sql: &str, d: Dialect, tokens: Vec<Token>) -> Vec<Range<usize>> {
    let mut out = vec![];
    let mut start = 0;
    let mut code = false;
    let mut create = false;
    let mut routine = false;
    let mut depth = 0usize;
    let mut after_end = false;
    for t in tokens {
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

#[cfg(test)]
pub fn current(sql: &str, cursor: usize, d: Dialect) -> Option<&str> {
    Some(&sql[current_range(sql, cursor, d)?])
}
pub fn current_range(sql: &str, cursor: usize, d: Dialect) -> Option<Range<usize>> {
    let ranges = statements(sql, d);
    let cursor = sql.floor_char_boundary(cursor);
    let range = ranges
        .iter()
        .find(|r| {
            r.contains(&cursor)
                || (r.end <= cursor
                    && sql[r.end..cursor]
                        .bytes()
                        .all(|c| matches!(c, b' ' | b'\t'))
                    && sql[cursor..].starts_with(char::is_whitespace))
        })
        .or_else(|| ranges.last().filter(|r| sql[r.end..].trim().is_empty()))?;
    let text = &sql[range.clone()];
    let start = range.end - text.trim_start().len();
    Some(start..start + text.trim().len())
}

pub struct Suggestion {
    pub label: String,
    pub insert: String,
    pub detail: String,
}
pub struct Completion {
    pub range: Range<usize>,
    pub items: Vec<Suggestion>,
    pub index: usize,
}
const KEYWORDS: &str = "SELECT FROM WHERE JOIN LEFT RIGHT INNER OUTER CROSS FULL ON AS AND OR NOT NULL IS LIKE IN BETWEEN EXISTS ORDER BY GROUP HAVING LIMIT OFFSET ASC DESC DISTINCT UNION ALL WITH RECURSIVE CASE WHEN THEN ELSE END OVER PARTITION INSERT INTO VALUES UPDATE SET DELETE CREATE TABLE VIEW INDEX ALTER DROP PRIMARY KEY FOREIGN REFERENCES DEFAULT UNIQUE CHECK BEGIN COMMIT ROLLBACK EXPLAIN TRUE FALSE";
const FUNCTIONS: &str = "COUNT SUM AVG MIN MAX COALESCE NULLIF CAST ROUND LOWER UPPER LENGTH SUBSTR TRIM REPLACE ABS CONCAT";

fn name(text: &str) -> String {
    if text.starts_with(['"', char::from(96), '['])
        && text.len() >= 2
        && text.ends_with(if text.starts_with('[') {
            "]"
        } else {
            &text[..1]
        })
    {
        let q = &text[..1];
        text[1..text.len() - 1].replace(&q.repeat(2), q)
    } else {
        text.into()
    }
}
fn identifier(text: &str, d: Dialect) -> String {
    if text.starts_with(|c: char| c.is_ascii_digit())
        || text.chars().any(|c| !c.is_alphanumeric() && c != '_')
        || (d == Dialect::Pg && text.chars().any(char::is_uppercase))
        || KEYWORDS
            .split_whitespace()
            .chain([
                "USER", "VALUE", "SCHEMA", "DATABASE", "COLUMN", "ROW", "ROWS", "TRIGGER",
                "INTERVAL",
            ])
            .any(|k| text.eq_ignore_ascii_case(k))
    {
        crate::ident(text)
    } else {
        text.into()
    }
}

#[cfg(test)]
pub fn complete(
    sql: &str,
    at: usize,
    d: Dialect,
    schema: &crate::Schema,
    namespace: &str,
    explicit: bool,
) -> Option<Completion> {
    complete_with_snippets(sql, at, d, schema, namespace, explicit, &Default::default())
}
pub fn complete_with_snippets(
    sql: &str,
    at: usize,
    d: Dialect,
    schema: &crate::Schema,
    namespace: &str,
    explicit: bool,
    snippets: &std::collections::BTreeMap<String, String>,
) -> Option<Completion> {
    if !sql.is_char_boundary(at) || (!explicit && sql.len() > 256_000) {
        return None;
    }
    let spans = statements(sql, d);
    let span = spans
        .iter()
        .find(|r| r.contains(&at) || (r.end == at && !sql[r.start..r.end].ends_with(';')));
    let offset = span.map_or_else(|| spans.last().map_or(0, |r| r.end), |r| r.start);
    let source = &sql[offset..span.map_or(sql.len(), |r| r.end)];
    let pos = at.checked_sub(offset)?;
    let tokens = tokens(source, d);
    let mut start = pos;
    let mut end = pos;
    for token in &tokens {
        if token.range.start < pos && token.range.end >= pos {
            match token.kind {
                Kind::Comment | Kind::String | Kind::Quoted => return None,
                Kind::Word => {
                    start = token.range.start;
                    end = token.range.end;
                }
                _ => {}
            }
        }
    }
    let prefix = source[start..pos].to_lowercase();
    if prefix.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let parts = tokens
        .iter()
        .filter(|t| !matches!(t.kind, Kind::String | Kind::Comment))
        .collect::<Vec<_>>();
    let before = parts.partition_point(|t| t.range.end <= start);
    let get = |i: usize| parts.get(i).map_or("", |t| &source[t.range.clone()]);
    let prev = before.checked_sub(1).map_or("", get);
    let normalized = |text: &str| {
        if d == Dialect::Pg && !text.starts_with('"') {
            text.to_ascii_lowercase()
        } else {
            name(text)
        }
    };
    let qualifier = (prev == "." && before >= 2).then(|| normalized(get(before - 2)));
    let qualified_ns = (qualifier.is_some() && before >= 4 && get(before - 3) == ".")
        .then(|| normalized(get(before - 4)));
    if !explicit && qualifier.is_none() && prefix.chars().count() < 2 {
        return None;
    }
    let table_context = matches!(
        prev.to_ascii_uppercase().as_str(),
        "FROM" | "JOIN" | "UPDATE" | "INTO" | "TABLE" | "REFERENCES"
    );
    // Keep the lexical fallback for DML and incomplete statements the parser
    // cannot recover. Never collect aliases across subquery boundaries.
    let parsed = (parts.len() <= 4096)
        .then(|| scope::resolve(source, start..end, d, schema, namespace))
        .flatten();
    let fallback = parsed.is_none();
    let mut context = parsed.unwrap_or_default();
    if fallback {
        let mut depth = 0usize;
        for i in 0..parts.len() {
            match get(i) {
                "(" => depth += 1,
                ")" => depth = depth.saturating_sub(1),
                _ => {}
            }
            if depth != 0 {
                continue;
            }
            if !matches!(
                get(i).to_ascii_uppercase().as_str(),
                "FROM" | "JOIN" | "UPDATE" | "INTO"
            ) {
                continue;
            }
            let mut j = i + 1;
            let mut ns = namespace.to_string();
            if get(j + 1) == "." {
                ns = normalized(get(j));
                j += 2;
            }
            let table = normalized(get(j));
            if table.is_empty() || table == "(" {
                continue;
            }
            j += 1;
            if get(j).eq_ignore_ascii_case("AS") {
                j += 1
            }
            let alias = if parts
                .get(j)
                .is_some_and(|t| matches!(t.kind, Kind::Word | Kind::Quoted))
                && !KEYWORDS
                    .split_whitespace()
                    .any(|s| s.eq_ignore_ascii_case(get(j)))
            {
                normalized(get(j))
            } else {
                table.clone()
            };
            let mut rel = scope::Relation::table(schema, namespace, &ns, table, d);
            rel.alias = alias;
            context.tables.push(rel);
        }
    }
    let mut items = Vec::new();
    let matches = |label: &str| {
        prefix.is_empty()
            || label
                .get(..prefix.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(&prefix))
            || (!label.is_ascii() && label.to_lowercase().starts_with(&prefix))
    };
    let mut seen = std::collections::HashSet::new();
    let mut add = |label: &str, detail: &str, insert: String| {
        if items.len() < 100
            && matches(label)
            && (explicit || insert != source[start..end])
            && seen.insert(insert.clone())
        {
            items.push(Suggestion {
                label: label.into(),
                detail: detail.into(),
                insert,
            });
        }
    };
    if qualifier.is_none() {
        for (key, body) in snippets {
            if matches(key) {
                add(key, "Snippet", body.clone())
            }
        }
    }
    let target = qualifier.as_deref();
    let schema_prefix = target
        .filter(|q| {
            qualified_ns.is_none() && !context.tables.iter().any(|r| scope::same(&r.alias, q, d))
        })
        .and_then(|ns| scope::namespace(schema, namespace, ns, d));
    if let Some(common) = &context.using {
        for col in common {
            add(col, "USING", identifier(col, d));
        }
    } else if !table_context && schema_prefix.is_none() {
        if let Some(q) = target
            && (qualified_ns.is_some() || context.tables.is_empty())
            && let Some(cols) = scope::namespace(
                schema,
                namespace,
                qualified_ns.as_deref().unwrap_or(namespace),
                d,
            )
            .and_then(|s| scope::columns(s, q, d))
        {
            context.tables = vec![scope::Relation::new(q.to_owned(), cols.clone())];
        }
        if target.is_none()
            && let Some(output) = &context.outputs
        {
            for col in output.columns() {
                add(col, "Output", identifier(col, d))
            }
        }
        for rel in &context.tables {
            let alias = &rel.alias;
            if target.is_some_and(|q| !scope::same(alias, q, d)) {
                continue;
            }
            for c in rel.columns().iter().filter(|c| matches(c)).take(100) {
                let insert = if target.is_none() && context.tables.len() > 1 && !alias.is_empty() {
                    format!("{}.{}", identifier(alias, d), identifier(c, d))
                } else {
                    identifier(c, d)
                };
                add(c, alias, insert);
            }
        }
        if qualifier.is_none() {
            for keyword in KEYWORDS.split_whitespace().chain(
                match d {
                    Dialect::Pg => "RETURNING ILIKE CONFLICT LATERAL",
                    Dialect::My => "DUPLICATE REPLACE SHOW DESCRIBE",
                    Dialect::Lite => "RETURNING PRAGMA CONFLICT",
                }
                .split_whitespace(),
            ) {
                add(keyword, "Keyword", keyword.into());
            }
            for fun in FUNCTIONS.split_whitespace() {
                let suffix = if source[end..].trim_start().starts_with('(') {
                    ""
                } else {
                    "()"
                };
                add(fun, "Function", format!("{fun}{suffix}"));
            }
        }
    }
    if context.using.is_none() && (target.is_none() || schema_prefix.is_some()) {
        if target.is_none() {
            for rel in &context.ctes {
                add(&rel.alias, "CTE", identifier(&rel.alias, d));
            }
        }
        let schema = schema_prefix.unwrap_or(schema);
        for table in schema.tables.iter().filter(|t| matches(t)).take(100) {
            add(table, "Table", identifier(table, d));
        }
        for view in schema.views.iter().filter(|t| matches(t)).take(100) {
            add(view, "View", identifier(view, d));
        }
        if target.is_none() && table_context {
            for ns in schema.namespaces.keys().filter(|k| matches(k)).take(100) {
                add(ns, "Schema", identifier(ns, d));
            }
        }
    }

    (!items.is_empty()).then_some(Completion {
        range: offset + start..offset + end,
        items,
        index: 0,
    })
}

#[cfg(test)]
mod lexical_tests {
    use super::{Dialect::*, current, statements};
    #[test]
    fn caret_at_separator_and_trailing_comment() {
        let text = "SELECT 1;   \nDELETE FROM x; -- end";
        for cursor in [8, 9, 10, 12] {
            assert_eq!(current(text, cursor, Pg), Some("SELECT 1;"));
        }
        assert_eq!(current(text, 13, Pg), Some("DELETE FROM x;"));
        assert_eq!(current(text, text.len(), Pg), None);
    }
    #[test]
    fn scoped_completion_quotes_identifiers_and_ignores_literals() {
        let schema = crate::Schema {
            tables: vec!["Order".into(), "orders".into()],
            views: vec!["sales".into()],
            columns: std::collections::HashMap::from([
                ("Order".into(), vec!["订单编号".into(), "Order ID".into()]),
                ("orders".into(), vec!["total".into(), "user".into()]),
            ]),
            ..Default::default()
        };
        let suggest = |s: &str| {
            let pos = s.find('|').unwrap();
            super::complete(&s.replace('|', ""), pos, Pg, &schema, "public", true)
        };
        for (text, expected) in [
            ("SELECT a.订| FROM public.\"Order\" AS a", "订单编号"),
            ("SELECT o.or| FROM \"Order\" o", "\"Order ID\""),
            ("SELECT * FROM public.sa|", "sales"),
            ("SELECT t.| FROM orders t", "total"),
            (
                "SELECT 1 FROM orders t; SELECT t.| FROM \"Order\" t",
                "订单编号",
            ),
            (
                "SELECT to| FROM orders o JOIN \"Order\" a ON 1=1",
                "o.total",
            ),
            ("SELECT t.us| FROM orders t", "\"user\""),
            ("SELECT cou|(*)", "COUNT"),
            ("SELECT * FROM ord|", "\"Order\""),
        ] {
            let c = suggest(text).unwrap();
            assert_eq!(c.items[0].insert, expected, "{text}");
        }
        for text in [
            "-- se|",
            "SELECT 'fo|'",
            "SELECT $$ fo| $$",
            "/* co| */",
            "SELECT x.| FROM orders t",
        ] {
            assert!(suggest(text).is_none(), "{text}");
        }
        let c = suggest("SELECT t.to|tal FROM orders t").unwrap();
        assert_eq!(c.range, 9..14);
    }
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
