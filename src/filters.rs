//! Grid filters are data, never fragments of SQL. Local results (including
//! RETURNING) use the same predicates without replaying their source.
use crate::{Page, literal, server::Dialect};
use anyhow::{Result, ensure};

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Op {
    #[default]
    Contains,
    Excludes,
    Equals,
    Different,
    Starts,
    Ends,
    Null,
    NotNull,
    Empty,
    NotEmpty,
}
use Op::*;

impl Op {
    pub const ALL: [Self; 10] = [
        Contains, Excludes, Equals, Different, Starts, Ends, Null, NotNull, Empty, NotEmpty,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Contains => "Contains",
            Excludes => "Does not contain",
            Equals => "Equals",
            Different => "Does not equal",
            Starts => "Starts with",
            Ends => "Ends with",
            Null => "Is NULL",
            NotNull => "Is not NULL",
            Empty => "Is empty",
            NotEmpty => "Is not empty",
        }
    }
    pub fn needs_value(self) -> bool {
        !matches!(self, Null | NotNull | Empty | NotEmpty)
    }
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterJoin {
    And,
    Or,
}

impl FilterJoin {
    pub fn label(self) -> &'static str {
        match self {
            Self::And => "AND",
            Self::Or => "OR",
        }
    }

    pub fn toggle(&mut self) {
        *self = match self {
            Self::And => Self::Or,
            Self::Or => Self::And,
        };
    }
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Predicate {
    /// Connects this predicate to its predecessor. The first always uses And.
    pub join: FilterJoin,
    pub field: Option<usize>,
    pub op: Op,
    pub value: String,
}

impl Predicate {
    pub fn new(field: Option<usize>, op: Op, value: impl Into<String>) -> Self {
        Self {
            join: FilterJoin::And,
            field,
            op,
            value: if op.needs_value() {
                value.into()
            } else {
                String::new()
            },
        }
    }
    pub fn matches(&self, value: Option<&str>) -> bool {
        let Some(v) = value else {
            return self.op == Null
                || self.op == Contains && "null".contains(&self.value.to_lowercase());
        };
        match self.op {
            Null => false,
            NotNull => true,
            Empty => v.is_empty(),
            NotEmpty => !v.is_empty(),
            Equals => v == self.value,
            Different => v != self.value,
            Contains | Excludes => {
                v.to_lowercase().contains(&self.value.to_lowercase()) == (self.op == Contains)
            }
            Starts => v.to_lowercase().starts_with(&self.value.to_lowercase()),
            Ends => v.to_lowercase().ends_with(&self.value.to_lowercase()),
        }
    }
    fn sql(&self, expression: &str, dialect: Option<Dialect>) -> String {
        let mysql = dialect == Some(Dialect::MySql);
        let cast = if mysql { "CHAR" } else { "TEXT" };
        let text = format!("CAST({expression} AS {cast})");
        let needle = literal(&self.value);
        match self.op {
            Null => format!("{expression} IS NULL"),
            NotNull => format!("{expression} IS NOT NULL"),
            Empty | NotEmpty => {
                let op = if self.op == Empty { "=" } else { ">" };
                format!("length({text}){op}0")
            }
            Equals | Different => {
                let op = if self.op == Equals { "=" } else { "<>" };
                match dialect {
                    Some(Dialect::MySql) => {
                        format!("CAST({text} AS BINARY){op}CAST({needle} AS BINARY)")
                    }
                    Some(Dialect::Postgres) => format!("{text}{op}{needle}"),
                    None => format!("{text} COLLATE BINARY {op} {needle}"),
                }
            }
            Contains | Excludes | Starts => {
                let haystack = if self.op == Contains {
                    format!("coalesce({text},'NULL')")
                } else {
                    text
                };
                let at = match dialect {
                    Some(Dialect::MySql) => format!("LOCATE(lower({needle}),lower({haystack}))"),
                    Some(Dialect::Postgres) => format!("strpos(lower({haystack}),lower({needle}))"),
                    None => format!("instr(lower({haystack}),lower({needle}))"),
                };
                let test = match self.op {
                    Starts => "=1",
                    Excludes => "=0",
                    _ => ">0",
                };
                format!("{at}{test}")
            }
            Ends => match dialect {
                None => format!("substr(lower({text}),-length({needle}))=lower({needle})"),
                Some(_) => format!("right(lower({text}),char_length({needle}))=lower({needle})"),
            },
        }
    }
}

impl Page {
    // Match SQL precedence in both the local evaluator and generated queries.
    pub fn filter_groups(&self) -> impl Iterator<Item = &[Predicate]> {
        self.filters
            .chunk_by(|_, next| next.join == FilterJoin::And)
    }

    pub fn where_sql(&self, expressions: &[String], dialect: Option<Dialect>) -> Result<String> {
        let mut groups = vec![];
        for group in self.filter_groups() {
            let mut terms = vec![];
            for filter in group {
                ensure!(
                    !filter.value.contains('\0'),
                    "A filter cannot contain a NUL byte"
                );
                let parts = expressions
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| filter.field.is_none_or(|f| f == *i))
                    .map(|(_, expr)| filter.sql(expr, dialect))
                    .collect::<Vec<_>>();
                ensure!(!parts.is_empty(), "Filter field no longer exists");
                terms.push(format!("({})", parts.join(" OR ")));
            }
            groups.push(terms.join(" AND "));
        }
        Ok(if groups.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", groups.join(" OR "))
        })
    }

    pub fn order_terms(&self) -> Vec<String> {
        self.sort
            .iter()
            .map(|(i, desc)| format!("{} {}", i + 1, if *desc { "DESC" } else { "ASC" }))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_sql_preserves_all_column_groups_and_literal_values() {
        let mut second = Predicate::new(Some(0), Equals, "don't");
        second.join = FilterJoin::Or;
        let page = Page {
            filters: vec![
                Predicate::new(Some(1), Null, ""),
                second,
                Predicate::new(None, NotNull, ""),
            ],
            ..Default::default()
        };
        for (dialect, equality) in [
            (Some(Dialect::Postgres), "CAST(a AS TEXT)='don''t'"),
            (
                Some(Dialect::MySql),
                "CAST(CAST(a AS CHAR) AS BINARY)=CAST('don''t' AS BINARY)",
            ),
            (None, "CAST(a AS TEXT) COLLATE BINARY = 'don''t'"),
        ] {
            let sql = page.where_sql(&["a".into(), "b".into()], dialect).unwrap();
            assert_eq!(
                sql,
                format!(" WHERE (b IS NULL) OR ({equality}) AND (a IS NOT NULL OR b IS NOT NULL)")
            );
        }
    }
}
