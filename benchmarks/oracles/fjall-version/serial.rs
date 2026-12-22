use fjall::{KeyspaceCreateOptions, OptimisticTxDatabase, OptimisticWriteTx, Readable};
use serde_json::{json, Value};

const KEYS: [&str; 6] = ["x", "y", "mirrorX", "mirrorY", "z", "mirrorZ"];

#[derive(PartialEq)]
enum Case {
    Cycle,
    Skew,
    Reverse,
    Repair,
    Missing,
    Get,
    Independent,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let case = match args.next().as_deref() {
        Some("cycle") => Case::Cycle,
        Some("skew") => Case::Skew,
        Some("reverse") => Case::Reverse,
        Some("repair") => Case::Repair,
        Some("missing") => Case::Missing,
        Some("get") => Case::Get,
        Some("independent") => Case::Independent,
        _ => panic!("expected cycle, skew, reverse, repair, missing, get or independent"),
    };
    assert!(args.next().is_none(), "too many arguments");

    let keys = if case == Case::Cycle {
        &KEYS[..]
    } else {
        &KEYS[..4]
    };
    let dir = tempfile::tempdir()?;
    let db = OptimisticTxDatabase::builder(dir.path()).open()?;
    let tree = db.keyspace("items", KeyspaceCreateOptions::default)?;
    let restore = || -> fjall::Result<OptimisticWriteTx> {
        let mut tx = db.write_tx()?;
        for &key in keys {
            tx.insert(&tree, key, "1");
        }
        Ok(tx)
    };
    let snapshot = || -> fjall::Result<Value> {
        let view = db.read_tx();
        let mut state = json!({});
        for &key in keys {
            state[key] = match view.get(&tree, key)?.as_deref() {
                None => Value::Null,
                Some(b"1") => json!(1),
                Some(b"22") => json!(2),
                Some(bytes) => panic!("unexpected value for {key}: {bytes:?}"),
            };
        }
        Ok(state)
    };
    if case != Case::Missing {
        restore()?.commit()??;
    }
    let initial = snapshot()?;

    let stage = |id: &str, key: &str, mirror: &str, other: &str| -> fjall::Result<_> {
        let mut tx = db.write_tx()?;
        let source = if case == Case::Independent {
            key
        } else {
            other
        };
        let read = match case {
            Case::Get => tx.get(&tree, source)?.map(|bytes| bytes.len() as u32),
            _ => tx.size_of(&tree, source)?,
        };
        let mut writes = json!({});
        if read.unwrap_or(0) < 2 {
            for target in [key, mirror] {
                tx.insert(&tree, target, "22");
                writes[target] = json!(2);
            }
        }
        let record = json!({"id": id, "reads": {(source): read}, "writes": writes});
        Ok((tx, record))
    };

    let mut attempts = Vec::new();
    let mut transactions = Vec::new();
    let mut snapshots = Vec::new();
    let mut commit = |(tx, record): (OptimisticWriteTx, Value)| -> fjall::Result<()> {
        let committed = tx.commit()?.is_ok();
        attempts.push(committed);
        if committed {
            transactions.push(record);
        }
        snapshots.push(snapshot()?);
        Ok(())
    };

    let a = stage("a", "x", "mirrorX", "y")?;
    if case == Case::Cycle {
        let b = stage("b", "y", "mirrorY", "z")?;
        let c = stage("c", "z", "mirrorZ", "x")?;
        commit(a)?;
        commit(b)?;
        commit(c)?;
    } else {
        let b = stage("b", "y", "mirrorY", "x")?;
        let order = if case == Case::Reverse {
            [b, a]
        } else {
            [a, b]
        };
        for pending in order {
            commit(pending)?;
        }
    }
    if case == Case::Repair {
        commit((
            restore()?,
            json!({"id":"repair", "reads":{}, "writes":initial}),
        ))?;
    }

    println!(
        "{}",
        json!({
            "history": {"initial":initial, "transactions":transactions, "final":snapshots.last()},
            "attempts":attempts, "snapshots":snapshots
        })
    );
    Ok(())
}
