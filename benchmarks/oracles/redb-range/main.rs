use redb::{backends::InMemoryBackend, Database, ReadableDatabase, TableDefinition};
use serde_json::{json, Value};

const TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("items");
const KEYS: [&str; 7] = ["a", "b", "c", "d", "e", "f", "g"];

fn snapshot(db: &Database) -> Result<Value, redb::Error> {
    let view = db.begin_read()?;
    let table = view.open_table(TABLE)?;
    let mut state = json!({});
    for key in KEYS {
        state[key] = json!(table.get(key)?.map(|value| value.value()[0]));
    }
    Ok(state)
}

fn history(db: &Database, case: &str, start: &str, end: &str) -> Result<Value, redb::Error> {
    let initial = snapshot(db)?;
    let mut transactions = Vec::new();
    let mut clock = 0;
    let mut tick = || {
        clock += 1;
        clock
    };

    let old_view = if case == "overlap" {
        Some((tick(), db.begin_read()?))
    } else {
        None
    };
    if matches!(case, "overlap" | "after") {
        let begin = tick();
        let write = db.begin_write()?;
        write.open_table(TABLE)?.insert("b", &[2u8][..])?;
        write.commit()?;
        transactions.push(json!({
            "id": "write", "interval": {"start": begin, "end": tick()},
            "reads": {}, "writes": {"b": 2}
        }));
    }
    let (begin, view) = match old_view {
        Some(view) => view,
        None => (tick(), db.begin_read()?),
    };
    let mut rows = Vec::new();
    for row in view.open_table(TABLE)?.range(start..end)? {
        let (key, value) = row?;
        rows.push((key.value().to_owned(), value.value()[0]));
    }
    drop(view);
    transactions.push(json!({
        "id": "scan", "interval": {"start": begin, "end": tick()},
        "reads": {}, "writes": {},
        "ranges": [{"start": start, "end": end, "rows": rows}]
    }));
    Ok(json!({"initial": initial, "transactions": transactions, "final": snapshot(db)?}))
}

fn main() -> Result<(), redb::Error> {
    let mut args = std::env::args().skip(1);
    let case = args.next().expect("missing scenario");
    assert!(args.next().is_none(), "too many arguments");
    let db = Database::builder().create_with_backend(InMemoryBackend::new())?;
    let seed = db.begin_write()?;
    {
        let mut table = seed.open_table(TABLE)?;
        // The first byte encodes the value. Padding forces a split across 4 KiB pages.
        let size = if case == "single" { 1 } else { 2048 };
        for (i, key) in KEYS.into_iter().enumerate() {
            if key != "b" {
                table.insert(key, vec![i as u8 + 1; size].as_slice())?;
            }
        }
    }
    seed.commit()?;
    let result = match case.as_str() {
        "sweep" => {
            let mut histories = Vec::new();
            for start in KEYS {
                for end in KEYS {
                    histories.push(history(&db, &case, start, end)?);
                }
            }
            Value::Array(histories)
        }
        "reversed" | "single" => history(&db, &case, "g", "a")?,
        "forward" => history(&db, &case, "a", "g")?,
        "empty" => history(&db, &case, "c", "c")?,
        "overlap" | "after" => history(&db, &case, "a", "c")?,
        _ => panic!("unknown scenario {case}"),
    };
    println!("{result}");
    Ok(())
}
