//! Resolve names only on the query path containing the caret. A synthetic
//! identifier makes an unfinished column reference a valid expression.
use super::Dialect;
use crate::Schema;
use sqlparser::{
    ast::{
        Expr, Ident, JoinConstraint, JoinOperator, ObjectName, Query, Select, SelectItem,
        SelectItemQualifiedWildcardKind, SetExpr, Spanned, Statement, TableAlias, TableFactor,
        TableWithJoins, Visit, Visitor,
    },
    dialect::{MySqlDialect, PostgreSqlDialect, SQLiteDialect},
    parser::Parser,
    tokenizer::Location,
};
use std::{cell::LazyCell, ops::ControlFlow, rc::Rc};

const MARK: &str = "__lumadb_caret__";
const MAX_COLUMNS: usize = 4096;

// Keep the query's symbol table independent of network I/O. Resolving an
// alias should only expand its own wildcards, including through nested CTEs.
type Fields = Rc<LazyCell<Vec<String>, Box<dyn FnOnce() -> Vec<String>>>>;
#[derive(Clone)]
pub(super) struct Relation {
    pub alias: String,
    fields: Fields,
}
#[derive(Default)]
pub(super) struct Scope {
    pub tables: Vec<Relation>,
    pub ctes: Vec<Relation>,
    pub using: Option<Vec<String>>,
    pub outputs: Option<Relation>,
}
impl Relation {
    fn deferred(alias: String, load: impl FnOnce() -> Vec<String> + 'static) -> Self {
        Self {
            alias,
            fields: Rc::new(LazyCell::new(Box::new(load))),
        }
    }
    pub(super) fn columns(&self) -> &[String] {
        &self.fields
    }
    pub(super) fn new(alias: String, cols: Vec<String>) -> Self {
        Self::deferred(alias, move || cols)
    }
    pub(super) fn table(
        schema: &Schema,
        active: &str,
        ns: &str,
        table: String,
        d: Dialect,
    ) -> Self {
        if same(active, ns, d) {
            let cols = columns(schema, &table, d).cloned().unwrap_or_default();
            return Self::new(table, cols);
        }
        let Some((key, entry)) = external(schema, ns, d) else {
            return Self::new(table, vec![]);
        };
        let key = key.clone();
        let entry = entry.clone();
        Self::deferred(table.clone(), move || {
            entry
                .get(&key)
                .and_then(|s| columns(s, &table, d))
                .cloned()
                .unwrap_or_default()
        })
    }
    fn combine(mut parts: Vec<Self>) -> Self {
        if parts.len() == 1 {
            return parts.pop().unwrap();
        }
        Self::deferred(String::new(), move || {
            parts
                .iter()
                .flat_map(|p| p.columns().iter())
                .take(MAX_COLUMNS)
                .cloned()
                .collect()
        })
    }
    fn rename(mut self, alias: &TableAlias, d: Dialect) -> Self {
        self.alias = norm(&alias.name, d);
        if alias.columns.is_empty() {
            return self;
        }
        let mut names = alias
            .columns
            .iter()
            .map(|c| norm(&c.name, d))
            .collect::<Vec<_>>();
        Self::deferred(self.alias.clone(), move || {
            names.extend(self.columns().iter().skip(names.len()).cloned());
            names
        })
    }
}

fn norm(id: &Ident, d: Dialect) -> String {
    if d == Dialect::Pg && id.quote_style.is_none() {
        id.value.to_ascii_lowercase()
    } else {
        id.value.clone()
    }
}
pub(super) fn same(a: &str, b: &str, d: Dialect) -> bool {
    a == b || (d != Dialect::Pg && a.eq_ignore_ascii_case(b))
}

pub(super) fn namespace<'a>(
    schema: &'a Schema,
    active: &str,
    ns: &str,
    d: Dialect,
) -> Option<&'a Schema> {
    if same(active, ns, d) {
        return Some(schema);
    }
    let (key, entry) = external(schema, ns, d)?;
    entry.get(key)
}
fn external<'a>(
    schema: &'a Schema,
    ns: &str,
    d: Dialect,
) -> Option<(&'a String, &'a std::sync::Arc<crate::server::Namespace>)> {
    schema
        .namespaces
        .get_key_value(ns)
        .or_else(|| schema.namespaces.iter().find(|(k, _)| same(k, ns, d)))
}
pub(super) fn columns<'a>(schema: &'a Schema, table: &str, d: Dialect) -> Option<&'a Vec<String>> {
    schema.columns.get(table).or_else(|| {
        schema
            .columns
            .iter()
            .find(|(k, _)| same(k, table, d))
            .map(|(_, v)| v)
    })
}

// Both traversals visit Query and Select nodes in the same order. Retaining
// just their ordinals avoids cloning ASTs or loading catalogs for sibling
// subqueries. The second pass can stop at the innermost active node.
#[derive(Default)]
struct Path {
    next: usize,
    nodes: Vec<usize>,
}
impl Path {
    fn enter(&mut self) {
        self.next += 1;
        self.nodes.push(self.next)
    }
}
impl Visitor for Path {
    type Break = Location;
    fn pre_visit_query(&mut self, _: &Query) -> ControlFlow<Location> {
        self.enter();
        ControlFlow::Continue(())
    }
    fn post_visit_query(&mut self, _: &Query) -> ControlFlow<Location> {
        self.nodes.pop();
        ControlFlow::Continue(())
    }
    fn pre_visit_select(&mut self, _: &Select) -> ControlFlow<Location> {
        self.enter();
        ControlFlow::Continue(())
    }
    fn post_visit_select(&mut self, _: &Select) -> ControlFlow<Location> {
        self.nodes.pop();
        ControlFlow::Continue(())
    }
    fn pre_visit_ident(&mut self, id: &Ident) -> ControlFlow<Location> {
        if id.value == MARK {
            ControlFlow::Break(id.span.start)
        } else {
            ControlFlow::Continue(())
        }
    }
}

struct Resolver<'a> {
    d: Dialect,
    schema: &'a Schema,
    active: &'a str,
    cursor: Location,
    path: std::vec::IntoIter<usize>,
    next: usize,
    scope: Scope,
}

impl Resolver<'_> {
    fn on_path(&mut self) -> bool {
        self.next += 1;
        if self.path.as_slice().first() == Some(&self.next) {
            self.path.next();
            true
        } else {
            false
        }
    }
    fn with(&self, q: &Query, ctes: &mut Vec<Relation>, at_cursor: bool) {
        let Some(with) = &q.with else { return };
        for c in &with.cte_tables {
            let inside = at_cursor && c.closing_paren_token.0.span.start >= self.cursor;
            if inside && (!with.recursive || c.alias.name.span.start > self.cursor) {
                break;
            }
            // The left (anchor) branch defines recursive UNION output names.
            let relation = self.project(&c.query, ctes).rename(&c.alias, self.d);
            ctes.retain(|prev| !same(&prev.alias, &relation.alias, self.d));
            ctes.push(relation);
            if inside {
                break;
            }
        }
    }
    fn project(&self, q: &Query, outer: &[Relation]) -> Relation {
        let mut ctes = outer.to_vec();
        self.with(q, &mut ctes, false);
        let mut body = q.body.as_ref();
        while let SetExpr::SetOperation { left, .. } = body {
            body = left
        }
        match body {
            SetExpr::Query(inner) => self.project(inner, &ctes),
            SetExpr::Select(select) => {
                let mut tables = Vec::new();
                for group in &select.from {
                    self.join(group, &ctes, &mut tables, false);
                }
                self.output(select, &tables)
            }
            _ => Relation::new(String::new(), vec![]),
        }
    }
    fn output(&self, select: &Select, tables: &[Relation]) -> Relation {
        let mut parts = vec![];
        let mut names = vec![];
        for item in &select.projection {
            match item {
                SelectItem::ExprWithAlias { alias, .. } => names.push(norm(alias, self.d)),
                SelectItem::UnnamedExpr(Expr::Identifier(id)) => names.push(norm(id, self.d)),
                SelectItem::UnnamedExpr(Expr::CompoundIdentifier(ids)) => {
                    if let Some(id) = ids.last() {
                        names.push(norm(id, self.d))
                    }
                }
                SelectItem::QualifiedWildcard(..) | SelectItem::Wildcard(_) => {
                    if !names.is_empty() {
                        parts.push(Relation::new(String::new(), std::mem::take(&mut names)))
                    }
                    if let SelectItem::QualifiedWildcard(
                        SelectItemQualifiedWildcardKind::ObjectName(obj),
                        _,
                    ) = item
                    {
                        if let Some(id) = last(obj)
                            && let Some(rel) = tables
                                .iter()
                                .find(|r| same(&r.alias, &norm(id, self.d), self.d))
                        {
                            parts.push(rel.clone());
                        }
                    } else if matches!(item, SelectItem::Wildcard(_)) {
                        parts.extend_from_slice(tables)
                    }
                }
                _ => {}
            }
        }
        if !names.is_empty() {
            parts.push(Relation::new(String::new(), names))
        }
        Relation::combine(parts)
    }
    fn factor(&self, f: &TableFactor, ctes: &[Relation], out: &mut Vec<Relation>) {
        let (relation, alias) = match f {
            TableFactor::Table { name, alias, .. } => {
                let Some(id) = last(name) else { return };
                if id.value == MARK {
                    return;
                }
                let key = norm(id, self.d);
                let ns = qualifier(name).map(|n| norm(n, self.d));
                let cte = ctes
                    .iter()
                    .rev()
                    .find(|c| ns.is_none() && same(&c.alias, &key, self.d));
                let rel = cte.cloned().unwrap_or_else(|| {
                    Relation::table(
                        self.schema,
                        self.active,
                        ns.as_deref().unwrap_or(self.active),
                        key,
                        self.d,
                    )
                });
                (rel, alias)
            }
            TableFactor::Derived {
                subquery, alias, ..
            } => (self.project(subquery, ctes), alias),
            TableFactor::NestedJoin {
                table_with_joins,
                alias,
                ..
            } => {
                let mut nested = vec![];
                self.join(table_with_joins, ctes, &mut nested, false);
                if alias.is_none() {
                    out.extend(nested);
                    return;
                }
                (Relation::combine(nested), alias)
            }
            TableFactor::Function { alias, .. } | TableFactor::TableFunction { alias, .. } => {
                (Relation::new(String::new(), vec![]), alias)
            }
            _ => return,
        };
        out.push(if let Some(a) = alias {
            relation.rename(a, self.d)
        } else {
            relation
        });
    }
    fn join(
        &self,
        group: &TableWithJoins,
        ctes: &[Relation],
        out: &mut Vec<Relation>,
        inside: bool,
    ) -> Option<Vec<String>> {
        let start = out.len();
        for (i, f) in std::iter::once(&group.relation)
            .chain(group.joins.iter().map(|j| &j.relation))
            .enumerate()
        {
            if inside {
                let span = f.span();
                if span.start > self.cursor {
                    break;
                }
                if span.end >= self.cursor
                    && let TableFactor::Derived { lateral, .. } = f
                {
                    if !lateral {
                        out.clear()
                    }
                    break;
                }
            }
            let before = out.len();
            self.factor(f, ctes, out);
            if i == 0 || !inside {
                continue;
            }
            use JoinOperator::*;
            let constraint = match &group.joins[i - 1].join_operator {
                Join(c) | Inner(c) | Left(c) | LeftOuter(c) | Right(c) | RightOuter(c)
                | FullOuter(c) | CrossJoin(c) => c,
                _ => continue,
            };
            if let JoinConstraint::Using(names) | JoinConstraint::UsingAlias(names, _) = constraint
                && names
                    .iter()
                    .any(|n| last(n).is_some_and(|id| id.value == MARK))
            {
                let right = &out[before..];
                return Some(
                    out[start..before]
                        .iter()
                        .flat_map(|r| r.columns().iter())
                        .filter(|c| {
                            right
                                .iter()
                                .any(|r| r.columns().iter().any(|v| same(v, c, self.d)))
                        })
                        .filter(|c| {
                            !names.iter().any(|n| {
                                last(n).is_some_and(|id| same(&norm(id, self.d), c, self.d))
                            })
                        })
                        .cloned()
                        .collect(),
                );
            }
        }
        None
    }
    fn select(&mut self, s: &Select, order: bool) {
        let mut local = vec![];
        let in_from = s
            .from
            .first()
            .is_some_and(|f| f.span().start <= self.cursor);
        for group in &s.from {
            if in_from && group.span().start > self.cursor {
                break;
            }
            if let Some(common) = self.join(group, &self.scope.ctes, &mut local, in_from) {
                self.scope.using = Some(common);
                return;
            }
        }
        if order {
            self.scope.outputs = Some(self.output(s, &local))
        }
        // Correlated scalar/EXISTS subqueries see outer aliases unless shadowed.
        local.append(&mut self.scope.tables);
        let mut names = std::collections::HashSet::new();
        local.retain(|r| {
            r.alias.is_empty()
                || names.insert(if self.d == Dialect::Pg {
                    r.alias.clone()
                } else {
                    r.alias.to_ascii_lowercase()
                })
        });
        self.scope.tables = local;
    }
}
fn last(obj: &ObjectName) -> Option<&Ident> {
    obj.0.last()?.as_ident()
}
fn qualifier(obj: &ObjectName) -> Option<&Ident> {
    obj.0.iter().rev().nth(1)?.as_ident()
}

impl Visitor for Resolver<'_> {
    type Break = ();
    fn pre_visit_query(&mut self, q: &Query) -> ControlFlow<()> {
        if self.on_path() {
            let mut ctes = std::mem::take(&mut self.scope.ctes);
            self.with(q, &mut ctes, true);
            self.scope.ctes = ctes;
            if self.path.len() == 0 {
                if let SetExpr::Select(s) = q.body.as_ref() {
                    self.select(s, true)
                } else {
                    self.scope.outputs = Some(self.project(q, &self.scope.ctes))
                }
                return ControlFlow::Break(());
            }
        }
        ControlFlow::Continue(())
    }
    fn pre_visit_select(&mut self, s: &Select) -> ControlFlow<()> {
        if self.on_path() {
            self.select(s, false);
            if self.path.len() == 0 {
                return ControlFlow::Break(());
            }
        }
        ControlFlow::Continue(())
    }
}

pub(super) fn resolve(
    source: &str,
    range: std::ops::Range<usize>,
    d: Dialect,
    schema: &Schema,
    active: &str,
) -> Option<Scope> {
    if source.contains(MARK) {
        return None;
    }
    let mut text = source.trim_end_matches(';').to_owned();
    if range.end > text.len() {
        return None;
    }
    text.replace_range(range, MARK);
    let dialect: &dyn sqlparser::dialect::Dialect = match d {
        Dialect::Pg => &PostgreSqlDialect {},
        Dialect::My => &MySqlDialect {},
        Dialect::Lite => &SQLiteDialect {},
    };
    let parse = |s: &str| {
        let mut parser = Parser::new(dialect)
            .with_recursion_limit(64)
            .try_with_sql(s)
            .ok()?;
        let Statement::Query(q) = parser.parse_statement().ok()? else {
            return None;
        };
        Some(q)
    };
    let q = parse(&text).or_else(|| {
        // During editing the user often hasn't closed nested parentheses yet.
        let mut depth = 0usize;
        let mut last = "";
        for t in super::tokens(&text, d) {
            if t.kind == super::Kind::Comment {
                continue;
            }
            last = &text[t.range];
            match last {
                "(" => depth += 1,
                ")" => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        if depth > 32 {
            return None;
        }
        // Supply placeholders only in the parse buffer, never in the editor.
        let filler = match last.to_ascii_uppercase().as_str() {
            "WHERE" | "ON" | "HAVING" | "AND" | "OR" | "=" | "<" | ">" | "," | "BY" => " 1",
            "JOIN" | "FROM" => " (SELECT 1) _incomplete",
            _ => "",
        };
        text.push('\n');
        text.push_str(filler);
        text.push_str(&")".repeat(depth));
        parse(&text).or_else(|| {
            if !crate::db::statement_start(&text)
                .split_whitespace()
                .next()
                .is_some_and(|s| s.eq_ignore_ascii_case("WITH"))
            {
                return None;
            }
            text.push_str(" SELECT 1");
            parse(&text)
        })
    })?;
    let mut path = Path::default();
    let cursor = q.visit(&mut path).break_value()?;
    let mut resolver = Resolver {
        d,
        schema,
        active,
        cursor,
        path: path.nodes.into_iter(),
        next: 0,
        scope: Scope::default(),
    };
    let _ = q.visit(&mut resolver);
    Some(resolver.scope)
}
