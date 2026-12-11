use std::{
    fs::{self, File},
    io::Write as _,
    path::Path,
    process::Command,
};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn digest(content: &str) -> String {
    format!("{:x}", Sha256::digest(content))
}

fn journal(path: &Path, events: &[Value]) {
    let mut file = File::create(path).unwrap();
    for event in events {
        serde_json::to_writer(&mut file, event).unwrap();
        writeln!(file).unwrap();
    }
}

fn check(path: &Path, code: i32) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .arg("node-inputs")
        .arg(path)
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(code),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn input_recheck_folds_writes_across_producers_and_keeps_earlier_reads() {
    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("input.ndjson");
    let external = directory.path().join("external.txt");
    let generated = directory.path().join("generated.txt");
    let optional = directory.path().join("optional.txt");
    fs::write(&external, "original").unwrap();
    fs::write(&generated, "already newer").unwrap();
    journal(
        &log,
        &[
            json!({"kind":"begin","pid":1,"thread":0}),
            json!({"kind":"begin","pid":1,"thread":1}),
            json!({"kind":"read","pid":1,"thread":0,"path":external,"digest":digest("original")}),
            json!({"kind":"read","pid":1,"thread":1,"path":optional,"digest":"missing"}),
            json!({"kind":"write","pid":1,"thread":1,"path":generated}),
            json!({"kind":"end","pid":1,"thread":1}),
            json!({"kind":"read","pid":1,"thread":0,"path":generated,"digest":digest("generated")}),
            json!({"kind":"write","pid":1,"thread":0,"path":external}),
            json!({"kind":"end","pid":1,"thread":0}),
        ],
    );
    assert_eq!(check(&log, 0), json!({"status":"stable","tracked":2}));
    fs::write(&optional, "now present").unwrap();
    fs::write(&external, "new bytes").unwrap();
    assert_eq!(
        check(&log, 1),
        json!({"status":"changed","tracked":2,"changes":[external,optional]}),
    );
}

#[test]
fn unfinished_lost_and_truncated_journals_cannot_certify_inputs() {
    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("input.ndjson");
    journal(&log, &[]);
    assert_eq!(check(&log, 2)["status"], "incomplete");
    journal(&log, &[json!({"kind":"begin","pid":1,"thread":0})]);
    assert_eq!(check(&log, 2)["status"], "incomplete");
    journal(
        &log,
        &[
            json!({"kind":"begin","pid":1,"thread":0}),
            json!({"kind":"end","pid":1,"thread":0}),
        ],
    );
    assert_eq!(check(&log, 0)["status"], "stable");
    let lost = directory.path().join("input.ndjson.lost");
    fs::write(&lost, "").unwrap();
    assert_eq!(check(&log, 2)["status"], "incomplete");
    fs::remove_file(lost).unwrap();
    File::options()
        .append(true)
        .open(&log)
        .unwrap()
        .write_all(br#"{"kind":"begin","pid":2,"thread":0}"#)
        .unwrap();
    assert_eq!(check(&log, 2)["status"], "incomplete");
}

#[cfg(unix)]
#[test]
fn resolving_a_spelled_path_after_a_symlink_matches_the_original_read() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("input.ndjson");
    let target = directory.path().join("parent");
    fs::create_dir_all(target.join("nested")).unwrap();
    fs::write(target.join("input"), "original").unwrap();
    fs::write(directory.path().join("input"), "misleading").unwrap();
    symlink(target.join("nested"), directory.path().join("link")).unwrap();
    let spelled = directory.path().join("link/../input");
    journal(
        &log,
        &[
            json!({"kind":"begin","pid":1,"thread":0}),
            json!({"kind":"read","pid":1,"thread":0,"path":spelled,"digest":digest("original")}),
            json!({"kind":"end","pid":1,"thread":0}),
        ],
    );
    assert_eq!(check(&log, 0), json!({"status":"stable","tracked":1}));
    fs::write(target.join("input"), "modified").unwrap();
    assert_eq!(
        check(&log, 1),
        json!({"status":"changed","tracked":1,"changes":[spelled]}),
    );
}

#[test]
fn distinct_reads_are_stale_even_when_the_first_digest_matches_now() {
    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("input.ndjson");
    let input = directory.path().join("input.txt");
    fs::write(&input, "current").unwrap();
    journal(
        &log,
        &[
            json!({"kind":"begin","pid":1,"thread":0}),
            json!({"kind":"read","pid":1,"thread":0,"path":input,"digest":digest("current")}),
            json!({"kind":"read","pid":1,"thread":0,"path":input,"digest":digest("transient")}),
            json!({"kind":"end","pid":1,"thread":0}),
        ],
    );
    assert_eq!(
        check(&log, 1),
        json!({"status":"changed","tracked":1,"changes":[input]}),
    );
}
