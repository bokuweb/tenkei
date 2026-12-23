#![cfg(unix)]

use serde_json::Value;
use std::{
    fs,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::Path,
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

const TRACE: &str = "npm/template/stock.itf.json";
const PASS: &str = r#"cat >/dev/null; echo '[{"remaining":1,"accepted":true},{"remaining":0,"accepted":true},{"remaining":0,"accepted":false}]'"#;
const FAIL: &str = "cat >/dev/null; echo '[]'";

fn conform(bin: &Path, driver: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tenkei"));
    command
        .args(["conform", "stock", "--trace", TRACE, "--trace", TRACE])
        .args([
            "--reference",
            TRACE,
            "--view",
            "--",
            "/bin/sh",
            "-c",
            driver,
        ])
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("SEEN", bin);
    command
}

fn viewer(bin: &Path, body: &str) {
    let file = bin.join("fukan");
    fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
}

fn report(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"))
}

#[test]
fn the_viewer_receives_the_traces_and_the_printed_report() {
    let bin = tempfile::tempdir().unwrap();
    viewer(
        bin.path(),
        r#"echo "$1 $2 $3 $4 $5 $6 $7 $8" > "$SEEN/args"; cp "$9" "$SEEN/report"; echo address; exit 9"#,
    );
    for (driver, code) in [(PASS, 0), (FAIL, 1)] {
        let output = conform(bin.path(), driver).output().unwrap();
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("address"));
        let seen = fs::read(bin.path().join("report")).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&seen).unwrap(),
            report(&output)
        );
        assert_eq!(
            fs::read_to_string(bin.path().join("args")).unwrap().trim(),
            format!("open --trace {TRACE} --trace {TRACE} --reference {TRACE} --report")
        );
    }
}

#[test]
fn a_missing_viewer_keeps_the_report_and_the_verdict() {
    let bin = tempfile::tempdir().unwrap();
    let output = conform(bin.path(), PASS).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(report(&output)["status"], "passed");
    assert!(String::from_utf8_lossy(&output.stderr).contains("fukan command on PATH"));
}

#[test]
fn interrupting_the_viewer_keeps_the_verdict() {
    let bin = tempfile::tempdir().unwrap();
    viewer(bin.path(), r#": > "$SEEN/ready"; exec sleep 60"#);
    let started = Instant::now();
    let child = conform(bin.path(), FAIL)
        .process_group(0)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    while !bin.path().join("ready").exists() {
        assert!(started.elapsed() < Duration::from_secs(30));
        thread::sleep(Duration::from_millis(10));
    }
    // Ctrl+C reaches the whole foreground process group.
    unsafe { libc::kill(-i32::try_from(child.id()).unwrap(), libc::SIGINT) };
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(report(&output)["status"], "failed");
    assert!(started.elapsed() < Duration::from_secs(50));
}
