use rusqlite::{params, Connection, Result};
use serde_json::{json, Value};
use std::io::{self, Write};

enum Scenario {
    Guarded,
    Retry,
    RevisionOnly,
    LaterOwner,
}

type Version = [i64; 2];

struct Snapshot {
    version: Version,
    value: Option<i64>,
}

impl Snapshot {
    fn read(db: &Connection) -> Result<Self> {
        db.query_row(
            "SELECT epoch, revision, value FROM items WHERE key = 'item'",
            [],
            |row| {
                Ok(Self {
                    version: [row.get(0)?, row.get(1)?],
                    value: row.get(2)?,
                })
            },
        )
    }

    fn commit(&self, owner: usize, base: Option<Version>) -> Value {
        json!({
            "owner": owner, "key": "item", "base": base,
            "version": self.version, "deleted": self.value.is_none()
        })
    }

    fn increment(&self, db: &Connection, scenario: &Scenario) -> Result<usize> {
        let [epoch, revision] = self.version;
        let next = self.value.expect("live item") + 1;
        match scenario {
            Scenario::Guarded | Scenario::Retry => db.execute(
                "UPDATE items SET value = ?1, revision = revision + 1
                 WHERE key = 'item' AND revision = ?2 AND epoch = ?3",
                params![next, revision, epoch],
            ),
            Scenario::RevisionOnly | Scenario::LaterOwner => db.execute(
                "UPDATE items SET value = ?1, revision = revision + 1
                 WHERE key = 'item' AND revision = ?2",
                params![next, revision],
            ),
        }
    }
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let scenario = match args.next().as_deref() {
        Some("guarded") => Scenario::Guarded,
        Some("retry") => Scenario::Retry,
        Some("revision-only") => Scenario::RevisionOnly,
        Some("later-owner") => Scenario::LaterOwner,
        _ => panic!("expected guarded, retry, revision-only or later-owner"),
    };
    let split = match args.next().as_deref() {
        None => false,
        Some("--split") => true,
        Some(flag) => panic!("unknown option {flag}"),
    };
    assert!(args.next().is_none(), "too many arguments");
    let checkpoint = |snapshot: &Snapshot, owner, base| {
        println!(
            "{}",
            json!({
                "commits": [snapshot.commit(owner, base)], "value": snapshot.value
            })
        );
        if split {
            io::stdout().flush().unwrap();
            let mut line = String::new();
            io::stdin().read_line(&mut line).unwrap();
            assert_eq!(line, "next\n");
        }
    };

    let db = Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TABLE items (
            key TEXT PRIMARY KEY, epoch INTEGER NOT NULL, revision INTEGER NOT NULL, value INTEGER
         );
         INSERT INTO items VALUES ('item', 1, 1, 10);",
    )?;
    let saved = Snapshot::read(&db)?;
    checkpoint(&saved, 0, None);

    let deleted = db.execute(
        "UPDATE items SET revision = revision + 1, value = NULL WHERE key = 'item'",
        [],
    )?;
    assert_eq!(deleted, 1);
    let tombstone = Snapshot::read(&db)?;
    checkpoint(&tombstone, 1, Some(saved.version));

    let recreated = db.execute(
        "UPDATE items SET epoch = epoch + 1, revision = 1, value = 20
         WHERE key = 'item' AND value IS NULL",
        [],
    )?;
    assert_eq!(recreated, 1);
    let current = Snapshot::read(&db)?;
    checkpoint(&current, 2, Some(tombstone.version));

    let mut base = saved;
    let mut attempts = vec![base.increment(&db, &scenario)?];
    if matches!(scenario, Scenario::Retry) && attempts[0] == 0 {
        base = Snapshot::read(&db)?;
        attempts.push(base.increment(&db, &scenario)?);
    }
    let owner = if matches!(scenario, Scenario::LaterOwner) {
        3
    } else {
        0
    };
    let result = Snapshot::read(&db)?;
    let mut commits = Vec::new();
    if attempts.last() == Some(&1) {
        commits.push(result.commit(owner, Some(base.version)));
    }
    println!(
        "{}",
        json!({"commits":commits, "value":result.value, "attempts":attempts})
    );
    Ok(())
}
