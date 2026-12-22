//! Grid filters are data, never fragments of SQL. Local results (including
//! RETURNING) use the same predicates without replaying their source.
use crate::{Page, literal, server::Dialect};
use anyhow::{Result, ensure};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Predicate {
    pub field: Option<usize>,
    pub op: Op,
    pub value: String,
}

impl Predicate {
    pub fn new(field: Option<usize>, op: Op, value: impl Into<String>) -> Self {
        Self {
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
    pub fn where_sql(&self, expressions: &[String], dialect: Option<Dialect>) -> Result<String> {
        let mut terms = vec![];
        for filter in &self.filters {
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
        Ok(if terms.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", terms.join(" AND "))
        })
    }

    pub fn order_terms(&self) -> Vec<String> {
        self.sort
            .iter()
            .map(|(i, desc)| format!("{} {}", i + 1, if *desc { "DESC" } else { "ASC" }))
            .collect()
    }
}
