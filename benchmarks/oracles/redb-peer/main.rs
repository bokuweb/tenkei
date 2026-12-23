use redb::{ConcurrencyMode, Database, ReadableDatabase, ReadableTable, TableDefinition};
use serde_json::{json, Value};

const TABLE: TableDefinition<&str, u8> = TableDefinition::new("items");
const KEYS: [&str; 7] = ["a", "b", "c", "d", "e", "f", "g"];

fn snapshot(db: &Database) -> Result<Value, redb::Error> {
    let view = db.begin_read()?;
    let table = view.open_table(TABLE)?;
    let mut state = json!({});
    for key in KEYS {
        state[key] = json!(table.get(key)?.map(|value| value.value()));
    }
    Ok(state)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let case = args.next().expect("missing scenario");
    assert!(args.next().is_none(), "too many arguments");

    let dir = tempfile::tempdir()?;
    let path = dir.path().join("items.redb");
    let mut builder = Database::builder();
    builder.set_concurrency_mode(ConcurrencyMode::MultiWriterProcess);
    let seed_db = builder.create(&path)?;
    let seed = seed_db.begin_write()?;
    {
        let mut table = seed.open_table(TABLE)?;
        for (i, key) in KEYS.into_iter().enumerate() {
            if key != "b" {
                table.insert(key, i as u8 + 1)?;
            }
        }
    }
    seed.commit()?;
    let initial = snapshot(&seed_db)?;
    drop(seed_db);

    let db = builder.open(&path)?;
    let peer = builder.open(&path)?;
    let writer = match case.as_str() {
        "peer" | "concurrent" => &peer,
        "local" => &db,
        _ => panic!("unknown scenario {case}"),
    };
    let mut clock = 1..;
    let mut tick = || clock.next().unwrap();
    let old_view = if case == "concurrent" {
        Some((tick(), db.begin_read()?))
    } else {
        None
    };
    let write_start = tick();
    let write = writer.begin_write()?;
    write.open_table(TABLE)?.insert("b", 2)?;
    write.commit()?;
    let write_end = tick();

    let (scan_start, view) = match old_view {
        Some(view) => view,
        None => (tick(), db.begin_read()?),
    };
    let mut rows = Vec::new();
    for row in view.open_table(TABLE)?.range("a".."c")? {
        let (key, value) = row?;
        rows.push((key.value().to_owned(), value.value()));
    }
    drop(view);
    let scan_end = tick();
    drop(peer);
    drop(db);

    let result = json!({
        "initial": initial,
        "transactions": [
            {"id": "write", "interval": {"start": write_start, "end": write_end},
             "reads": {}, "writes": {"b": 2}},
            {"id": "scan", "interval": {"start": scan_start, "end": scan_end},
             "reads": {}, "writes": {},
             "ranges": [{"start": "a", "end": "c", "rows": rows}]}
        ],
        "final": snapshot(&builder.open(&path)?)?
    });
    println!("{result}");
    Ok(())
}
