use super::{
    Dialect::{self, *},
    complete,
};
use crate::Schema;

fn catalog() -> Schema {
    let mut s = Schema {
        tables: vec!["items".into(), "people".into()],
        columns: std::collections::HashMap::from([
            (
                "items".into(),
                vec!["id".into(), "price".into(), "owner_id".into()],
            ),
            ("people".into(), vec!["id".into(), "name".into()]),
        ]),
        ..Default::default()
    };
    let foreign = Schema {
        tables: vec!["items".into()],
        views: vec!["labels".into()],
        columns: std::collections::HashMap::from([
            ("items".into(), vec!["sku".into(), "amount".into()]),
            ("labels".into(), vec!["title".into()]),
        ]),
        ..Default::default()
    };
    s.namespaces.insert(
        "archive".into(),
        std::sync::Arc::new(crate::server::Namespace::ready(foreign)),
    );
    s
}

fn suggestions(text: &str, d: Dialect) -> Vec<String> {
    let at = text.find('|').unwrap();
    complete(&text.replace('|', ""), at, d, &catalog(), "public", true)
        .into_iter()
        .flat_map(|c| c.items)
        .map(|i| i.insert)
        .collect()
}

#[test]
fn derived_and_cte_projections() {
    for d in [Pg, My, Lite] {
        for (s, want) in [
            (
                "SELECT x.| FROM (SELECT price AS cost, i.id FROM items i) x",
                vec!["cost", "id"],
            ),
            (
                "SELECT r.| FROM (SELECT b.* FROM (SELECT id,price AS cost FROM items) b JOIN people p ON p.id=b.id) r",
                vec!["id", "cost"],
            ),
            (
                "WITH x(a,b) AS (SELECT id,price FROM items), y AS (SELECT x.*, b*2 AS doubled FROM x) SELECT z.| FROM y AS z",
                vec!["a", "b", "doubled"],
            ),
            (
                "WITH x AS (SELECT name AS title FROM people UNION ALL SELECT price FROM items) SELECT x.| FROM x",
                vec!["title"],
            ),
            (
                "WITH people AS (SELECT id AS customer FROM items) SELECT p.| FROM people p",
                vec!["customer"],
            ),
            (
                "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT s.| FROM seq s WHERE n<4) SELECT * FROM seq",
                vec!["n"],
            ),
            (
                "WITH x AS (SELECT id, price FROM items), y AS (SELECT a.| FROM x a) SELECT * FROM y",
                vec!["id", "price"],
            ),
            (
                "WITH x AS (SELECT * FROM items) SELECT * FROM x|",
                vec!["x"],
            ),
            (
                "SELECT a.| FROM (SELECT id AS item_id, COUNT(*) AS cnt FROM items GROUP BY id) a",
                vec!["item_id", "cnt"],
            ),
        ] {
            assert_eq!(suggestions(s, d), want, "{d:?} {s}");
        }
    }
}

#[test]
fn join_and_correlated_scope() {
    for (s, want) in [
        (
            "SELECT * FROM people p WHERE EXISTS (SELECT 1 FROM items i WHERE i.owner_id=p.|)",
            vec!["id", "name"],
        ),
        (
            "SELECT * FROM people p WHERE EXISTS (SELECT 1 FROM items p WHERE p.|)",
            vec!["id", "price", "owner_id"],
        ),
        (
            "SELECT * FROM people p WHERE EXISTS (SELECT 1 FROM items i WHERE i.|",
            vec!["id", "price", "owner_id"],
        ),
        (
            "SELECT i.| FROM people p WHERE EXISTS (SELECT 1 FROM items i)",
            vec![],
        ),
        (
            "SELECT * FROM people p LEFT JOIN items i ON p.id=i.|",
            vec!["id", "price", "owner_id"],
        ),
        ("SELECT * FROM people p JOIN items i USING (|)", vec!["id"]),
        (
            "SELECT * FROM people p JOIN items i ON later.| JOIN items later ON true",
            vec![],
        ),
        (
            "SELECT * FROM people p JOIN LATERAL (SELECT p.|) x ON true",
            vec!["id", "name"],
        ),
        ("SELECT * FROM people p JOIN (SELECT p.|) x ON true", vec![]),
        (
            "SELECT * FROM items i, people p WHERE p.|",
            vec!["id", "name"],
        ),
        (
            "SELECT * FROM people a JOIN (SELECT * FROM items) b ON b.owner_id=a.id WHERE b.|",
            vec!["id", "price", "owner_id"],
        ),
        (
            "SELECT id AS sort_key FROM items ORDER BY sort_|",
            vec!["sort_key"],
        ),
    ] {
        assert_eq!(suggestions(s, Pg), want, "{s}");
    }
    let ambiguous = suggestions(
        "SELECT id| FROM items i JOIN people p ON i.owner_id=p.id",
        Pg,
    );
    assert!(ambiguous.contains(&"p.id".to_string()) && ambiguous.contains(&"i.id".to_string()));
}

#[test]
fn namespace_does_not_leak_across_sources() {
    for d in [Pg, My, Lite] {
        for (s, want) in [
            ("SELECT * FROM archive.|", vec!["items", "labels"]),
            (
                "SELECT archive.items.| FROM archive.items",
                vec!["sku", "amount"],
            ),
            (
                "SELECT r.| FROM archive.items r JOIN items i ON true",
                vec!["sku", "amount"],
            ),
            (
                "SELECT i.| FROM archive.items r JOIN items i ON true",
                vec!["id", "price", "owner_id"],
            ),
            (
                "WITH u AS (SELECT l.* FROM archive.labels l) SELECT x.| FROM u x",
                vec!["title"],
            ),
            ("SELECT i.| FROM missing.items i", vec![]),
        ] {
            assert_eq!(suggestions(s, d), want, "{d:?} {s}");
        }
    }
    assert_eq!(
        suggestions(r#"SELECT "外".| FROM "archive"."items" AS "外""#, Pg),
        ["sku", "amount"]
    );
    assert_eq!(
        suggestions("SELECT a.| FROM archive.items a", My),
        ["sku", "amount"]
    );
}

#[test]
fn unfinished_queries_and_cte_visibility() {
    for (s, want) in [
        (
            "WITH draft AS (SELECT p.| FROM people p",
            vec!["id", "name"],
        ),
        (
            "SELECT t.| FROM (SELECT id AS code FROM items) t WHERE",
            vec!["code"],
        ),
        (
            "SELECT t.| FROM (SELECT id AS code FROM items) t JOIN people p ON p.id =",
            vec!["code"],
        ),
        (
            "WITH src AS (SELECT id AS key_col FROM items) SELECT * FROM (WITH src AS (SELECT price FROM items) SELECT s.| FROM src s) q",
            vec!["price"],
        ),
        (
            "WITH first_cte AS (SELECT a.| FROM later_cte a), later_cte AS (SELECT id FROM items) SELECT 1",
            vec![],
        ),
        (
            "SELECT x.| FROM (SELECT id,price FROM items) x(code,amount)",
            vec!["code", "amount"],
        ),
        (
            "SELECT id FROM items UNION ALL SELECT p.| FROM people p",
            vec!["id", "name"],
        ),
    ] {
        assert_eq!(suggestions(s, Pg), want, "{s}");
    }
}

#[test]
fn large_catalog_and_nested_query_completion() {
    let mut schema = catalog();
    for i in 0..10_000 {
        let name = format!("large_table_{i:05}");
        schema.tables.push(name.clone());
        schema
            .columns
            .insert(name, vec!["id".into(), "customer_name".into()]);
    }
    let mut times = vec![];
    for _ in 0..40 {
        let start = std::time::Instant::now();
        let q = "WITH names AS (SELECT a.customer_name AS label, a.id FROM large_table_09999 a) SELECT t.la FROM (SELECT n.* FROM names n JOIN items i ON i.id=n.id) t";
        let c = complete(q, q.find("t.la").unwrap() + 4, Pg, &schema, "public", false).unwrap();
        times.push(start.elapsed());
        assert_eq!(c.items[0].insert, "label");
    }
    times.sort();
    eprintln!(
        "10k tables, 40 nested completions, median {:?}, p95 {:?}",
        times[20], times[37]
    );
    let q = "SELECT * FROM large_t";
    assert_eq!(
        complete(q, q.len(), Pg, &schema, "public", false)
            .unwrap()
            .items
            .len(),
        100
    );
}
