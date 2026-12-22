use fjall::{KeyspaceCreateOptions, OptimisticTxDatabase, OptimisticWriteTx, Readable};
use serde_json::{json, Value};
use std::io::{self, Write};

enum Read {
    Size,
    Get,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let (initial, replacement, read) = match args.next().as_deref() {
        Some("size") => (Some("abc"), "defgh", Read::Size),
        Some("equal") => (Some("abc"), "def", Read::Size),
        Some("get") => (Some("abc"), "defgh", Read::Get),
        Some("missing") => (None, "defgh", Read::Size),
        _ => panic!("expected size, equal, get or missing"),
    };
    let split = match args.next().as_deref() {
        None => false,
        Some("--split") => true,
        Some(flag) => panic!("unknown option {flag}"),
    };
    assert!(args.next().is_none(), "too many arguments");

    let dir = tempfile::tempdir()?;
    let db = OptimisticTxDatabase::builder(dir.path()).open()?;
    let tree = db.keyspace("items", KeyspaceCreateOptions::default)?;
    let stage = || -> fjall::Result<OptimisticWriteTx> {
        let mut tx = db.write_tx()?;
        let size = match read {
            Read::Size => tx.size_of(&tree, "item")?,
            Read::Get => tx.get(&tree, "item")?.map(|value| value.len() as u32),
        };
        tx.insert(&tree, "result", json!(size).to_string());
        Ok(tx)
    };
    let checkpoint = || -> Result<(), Box<dyn std::error::Error>> {
        let size = tree.size_of("item")?;
        let result = tree.get("result")?;
        println!("{}", json!({"size": size, "result": result.as_deref()}));
        if split {
            io::stdout().flush()?;
            let mut line = String::new();
            io::stdin().read_line(&mut line)?;
            assert_eq!(line, "next\n");
        }
        Ok(())
    };

    if let Some(value) = initial {
        tree.insert("item", value)?;
    }
    let saved = stage()?;
    checkpoint()?;

    if initial.is_some() {
        tree.remove("item")?;
    }
    checkpoint()?;

    tree.insert("item", replacement)?;
    checkpoint()?;

    let attempts = match saved.commit()? {
        Ok(()) => vec![1],
        Err(fjall::Conflict) => {
            stage()?.commit()??;
            vec![0, 1]
        }
    };
    let bytes = tree.get("result")?.expect("committed result");
    let result: Value = serde_json::from_slice(&bytes)?;
    println!(
        "{}",
        json!({"size":tree.size_of("item")?, "result":result, "attempts":attempts})
    );
    Ok(())
}
