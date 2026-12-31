//! SQLite fixtures for deterministic UI tests only.
use anyhow::Result;
use rusqlite::Connection;

pub const RECENT: &str = include_str!("recent.sql");
pub const TABLES: [&str; 2] = ["orders", "customers"];

pub fn populate(db: &Connection, count: usize, analytics: bool) -> Result<()> {
    if analytics {
        db.execute_batch(include_str!("analytics.sql"))?;
    } else {
        let tx = db.unchecked_transaction()?;
        tx.execute_batch(include_str!("shop.sql"))?;
        tx.execute_batch("UPDATE customers SET email=lower(replace(name,' ','.'))||'@example.com', city=CASE (id-1)%5 WHEN 0 THEN 'London' WHEN 1 THEN 'Tokyo' WHEN 2 THEN 'Berlin' WHEN 3 THEN 'San Francisco' ELSE 'Paris' END;
        INSERT INTO users SELECT id,lower(replace(name,' ','.')),email,CASE WHEN id=1 THEN 'admin' WHEN id<=6 THEN 'editor' ELSE 'member' END FROM customers;
        INSERT INTO reviews SELECT id,1+(id-1)%6,id,5-(id-1)%3,CASE (id-1)%3 WHEN 0 THEN 'Great value' WHEN 1 THEN 'Very useful' ELSE 'As expected' END FROM customers;")?;
        {
            let mut insert=tx.prepare("INSERT INTO orders VALUES (?1,?2,?3,?4,?5,datetime('2025-06-18 14:32:08',?6||' seconds'))")?;
            let mut seconds = 0i64;
            for i in 0..count {
                let amount = [
                    299., 159.9, 1280.5, 459., 899., 239.99, 568., 349.5, 126., 1099.,
                ]
                .get(i)
                .copied()
                .unwrap_or((50 + (i * 719) % 1791) as f64 + [0., 0.5, 0.99][i % 3]);
                let status = [
                    "paid", "pending", "paid", "refunded", "paid", "pending", "paid", "paid",
                    "refunded", "paid", "pending",
                ][i % 11];
                let channel = [
                    "Credit Card",
                    "PayPal",
                    "Alipay",
                    "Credit Card",
                    "WeChat Pay",
                    "Credit Card",
                    "PayPal",
                    "Alipay",
                    "WeChat Pay",
                ][i % 9];
                insert.execute((10086 - i, 1 + i % 30, amount, status, channel, seconds))?;
                seconds -= 655 + ((i * 1107) % 2533) as i64;
            }
        }
        tx.execute("INSERT INTO order_items SELECT ?1-10086+id,id,1+(10086-id)%6,1+(10086-id)%3 FROM orders",[count])?;
        tx.execute("INSERT INTO payments SELECT ?1-10086+id,id,total_amount,payment_method,created_at FROM orders WHERE status!='pending'",[count])?;
        tx.commit()?;
    }

    Ok(())
}

pub fn settings() -> crate::Settings {
    use crate::Profile;
    let mut profiles = vec![
        Profile::new(0, "Local MySQL", &["shop_db", "analytics", "staging"]),
        Profile::new(1, "Production", &["commerce", "reporting"]),
        Profile::new(2, "Local SQLite", &["demo"]),
    ];
    for p in &mut profiles {
        p.fixture = true;
    }
    profiles[0].online = true;
    crate::Settings {
        profiles,
        ..Default::default()
    }
}
pub fn tabs(t: &crate::Target, cx: &mut crate::Cx) -> (Vec<crate::Tab>, crate::explorer::Node) {
    let mut tabs = vec![crate::Tab::new(
        1,
        t.clone(),
        "Query 1",
        RECENT.trim(),
        None,
        cx,
    )];
    for name in TABLES {
        tabs.push(crate::Tab::new(
            tabs.len() + 1,
            t.clone(),
            name,
            "",
            Some(name.into()),
            cx,
        ));
    }
    (
        tabs,
        crate::explorer::Node::Object(t.clone(), "Tables", TABLES[0].into()),
    )
}
