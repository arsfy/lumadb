use super::{Dialect, Kind, statement_spans, tokens};
use std::collections::BTreeMap;

#[derive(Default)]
pub struct Structure {
    // Byte offsets in the unmodified buffer. None means an unpaired bracket.
    pub brackets: BTreeMap<usize, Option<usize>>,
    // Start of the header line to end of the last hidden line.
    pub blocks: BTreeMap<usize, usize>,
}

impl Structure {
    pub fn parse(text: &str, dialect: Dialect) -> Self {
        let mut out = Self::default();
        let mut pairs = Vec::new();
        let mut words = Vec::new();
        let mut block = |start: usize, end: usize| {
            if !text[start..end].contains('\n') {
                return;
            }
            let first = text[..start].rfind('\n').map_or(0, |i| i + 1);
            let last = end + text[end..].find('\n').unwrap_or(text.len() - end);
            out.blocks
                .entry(first)
                .and_modify(|v| *v = (*v).max(last))
                .or_insert(last);
        };
        let tokens = tokens(text, dialect);
        for token in &tokens {
            let r = token.range.clone();
            let s = &text[r.clone()];
            match token.kind {
                Kind::Comment => block(r.start, r.end),
                Kind::Word if s.eq_ignore_ascii_case("case") || s.eq_ignore_ascii_case("begin") => {
                    words.push(r.start)
                }
                Kind::Word if s.eq_ignore_ascii_case("end") => {
                    if let Some(start) = words.pop() {
                        block(start, r.end)
                    }
                }
                Kind::Symbol if "()[]{}".contains(s) => {
                    out.brackets.insert(r.start, None);
                    match s {
                        "(" => pairs.push((")", r.start)),
                        "[" => pairs.push(("]", r.start)),
                        "{" => pairs.push(("}", r.start)),
                        _ => {
                            if let Some((close, start)) = pairs.pop()
                                && close == s
                            {
                                out.brackets.insert(start, Some(r.start));
                                out.brackets.insert(r.start, Some(start));
                                block(start, r.end);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        for span in statement_spans(text, dialect, tokens) {
            let s = &text[span.clone()];
            let start = span.end - s.trim_start().len();
            block(start, start + s.trim().len());
        }
        out
    }
    pub fn adjacent(&self, cursor: usize) -> Option<(usize, Option<usize>)> {
        let (&pos, &other) = self.brackets.range(..=cursor).next_back()?;
        (cursor - pos <= 1).then_some((pos, other))
    }
}

pub fn snippet_prefix(text: &str, at: usize, dialect: Dialect) -> Option<std::ops::Range<usize>> {
    let token = tokens(text, dialect)
        .into_iter()
        .find(|t| t.range.end >= at)?;
    (token.kind == Kind::Word
        && token.range.end == at
        && !text[..token.range.start].trim_end().ends_with('.'))
    .then_some(token.range)
}

#[cfg(test)]
mod tests {
    use super::{Dialect::*, Structure, snippet_prefix};
    #[test]
    fn nested_blocks_and_dialect_quoting() {
        let sql = "SELECT (\n  f(')', $$($$, /*)*/ [1])\n);\nSELECT (";
        let parsed = Structure::parse(sql, Pg);
        let start = sql.find('(').unwrap();
        let end = sql.find(");").unwrap();
        assert_eq!(parsed.adjacent(start + 1), Some((start, Some(end))));
        assert_eq!(parsed.adjacent(end), Some((end, Some(start))));
        assert_eq!(parsed.blocks[&0], end + 2);
        assert_eq!(parsed.adjacent(sql.len()), Some((sql.len() - 1, None)));
        assert_eq!(parsed.brackets.len(), 7);
        assert!(
            Structure::parse("SELECT [)] -- (", Lite)
                .brackets
                .is_empty()
        );
        assert!(snippet_prefix("SELECT 'qq'", 10, My).is_none());
        assert!(snippet_prefix("-- qq", 5, Pg).is_none());
        assert!(snippet_prefix("a.qq", 4, Lite).is_none());
    }
}
