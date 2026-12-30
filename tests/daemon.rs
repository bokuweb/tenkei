#![cfg(unix)]

use std::{
    env, fs,
    io::{Read, Write},
    net::Shutdown,
    os::unix::{
        fs::{PermissionsExt, symlink},
        net::UnixStream,
    },
    path::Path,
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

fn daemon(command: &str, socket: &Path) -> Command {
    let mut launch = Command::new(env!("CARGO_BIN_EXE_tenkei"));
    launch.args(["daemon", command, "--socket"]).arg(socket);
    launch
}

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn until<T>(state: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let cutoff = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(
            Instant::now() < cutoff,
            "daemon test did not reach state {state}"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn status(socket: &Path) -> Option<Value> {
    let output = daemon("status", socket).output().ok()?;
    if output.status.success() {
        Some(serde_json::from_slice(&output.stdout).unwrap())
    } else {
        None
    }
}

fn executable(path: &Path, source: &str) {
    fs::write(path, source).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn check(socket: &Path, output_dir: &str) -> Command {
    let mut launch = daemon("check", socket);
    launch.args(["--", "--output", output_dir, "--file", "src/model.rs"]);
    launch
}

fn assert_code(output: &Output, code: i32) {
    assert_eq!(output.status.code(), Some(code), "{}", text(&output.stderr));
}

#[test]
fn runs_gap_in_the_server_workspace_and_remains_responsive() {
    let home = tempfile::tempdir().unwrap();
    fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let work = home.path().join("workspace");
    let bin = home.path().join("bin");
    fs::create_dir(&work).unwrap();
    fs::create_dir(&bin).unwrap();
    fs::write(work.join("workspace-marker"), b"").unwrap();
    executable(
        &bin.join("cargo"),
        r#"#!/bin/sh
set -eu
test "$1" = mutants
test "$2" = --no-config
test "$3" = --cargo-arg=--target-dir=target
shift
test "$3" = --output
test "$5" = --file=src/model.rs
test -f workspace-marker
test "$DAEMON_FIXTURE" = server
touch started
i=0
while [ ! -e release ]; do
    i=$((i + 1))
    test "$i" -le 400
    sleep 0.025
done
mkdir "$4/mutants.out"
mutation='{"file":"src/model.rs","package":"demo","name":"replace","span":{"start":{"line":3,"column":1},"end":{"line":3,"column":2}},"replacement":"true","genre":"FnValue"}'
printf '[%s]\n' "$mutation" > "$4/mutants.out/mutants.json"
printf '{"cargo_mutants_version":"test","outcomes":[{"scenario":"Baseline","summary":"Success","log_path":"baseline.log"},{"scenario":{"Mutant":%s},"summary":"MissedMutant","log_path":"mutation.log"}]}\n' "$mutation" > "$4/mutants.out/outcomes.json"
printf '%s\n' 'fixture ran cargo'
exit 2
"#,
    );
    let path = env::join_paths(
        std::iter::once(bin).chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())),
    )
    .unwrap();
    let socket = home.path().join("gap.sock");
    let mut server = Process(
        daemon("serve", &socket)
            .current_dir(&work)
            .env("PATH", path)
            .env("DAEMON_FIXTURE", "server")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let ready = until("ready", || {
        if let Some(exit) = server.0.try_wait().unwrap() {
            let mut stderr = String::new();
            server
                .0
                .stderr
                .as_mut()
                .unwrap()
                .read_to_string(&mut stderr)
                .unwrap();
            panic!("daemon exited with {exit}: {stderr}");
        }
        status(&socket)
    });
    assert_eq!(ready["busy"], false);
    assert_eq!(ready["workspace"], json!(work.canonicalize().unwrap()));

    let mut invalid_request = UnixStream::connect(&socket).unwrap();
    invalid_request.write_all(b"{invalid").unwrap();
    invalid_request.shutdown(Shutdown::Write).unwrap();
    let mut response = Vec::new();
    invalid_request.read_to_end(&mut response).unwrap();
    assert_eq!(response[0], 2);
    assert_eq!(status(&socket).unwrap()["busy"], false);

    let mut job = daemon("check", &socket)
        .args([
            "--watch",
            "--",
            "--output",
            "report",
            "--file",
            "src/model.rs",
        ])
        .current_dir(home.path())
        .env("DAEMON_FIXTURE", "client")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    until("busy", || {
        if let Some(exit) = job.try_wait().unwrap() {
            let mut stderr = String::new();
            job.stderr
                .as_mut()
                .unwrap()
                .read_to_string(&mut stderr)
                .unwrap();
            panic!("gap check exited with {exit}: {stderr}");
        }
        work.join("started").exists().then_some(())
    });
    assert_eq!(status(&socket).unwrap()["busy"], true);
    assert_code(&check(&socket, "other").output().unwrap(), 2);
    assert_code(&daemon("stop", &socket).output().unwrap(), 2);
    assert!(!work.join("other").exists());

    fs::write(work.join("release"), b"").unwrap();
    let output = job.wait_with_output().unwrap();
    assert_code(&output, 1);
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["status"], "gaps");
    assert!(
        report["report_dir"]
            .as_str()
            .unwrap()
            .ends_with("/workspace/report/mutants.out")
    );
    assert!(text(&output.stderr).contains("fixture ran cargo"));
    until("idle", || {
        status(&socket).filter(|value| value["busy"] == false)
    });

    let legacy = check(&socket, "legacy-report").output().unwrap();
    assert_code(&legacy, 1);
    assert!(serde_json::from_slice::<Value>(&legacy.stdout).is_ok());
    until("legacy idle", || {
        status(&socket).filter(|value| value["busy"] == false)
    });

    assert_code(&daemon("stop", &socket).output().unwrap(), 0);
    assert!(server.0.wait().unwrap().success());
    assert!(!socket.exists());
}

#[test]
fn preserves_existing_entries_and_rejects_a_shared_directory() {
    let home = tempfile::tempdir().unwrap();
    fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let existing = home.path().join("existing");
    fs::write(&existing, b"keep").unwrap();
    let output = daemon("serve", &existing).output().unwrap();
    assert_code(&output, 2);
    assert_eq!(fs::read(&existing).unwrap(), b"keep");

    let linked = home.path().join("linked");
    symlink(&existing, &linked).unwrap();
    assert_code(&daemon("serve", &linked).output().unwrap(), 2);
    assert!(fs::symlink_metadata(&linked).unwrap().is_symlink());
    assert_eq!(fs::read(&existing).unwrap(), b"keep");

    let shared = home.path().join("shared");
    fs::create_dir(&shared).unwrap();
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o755)).unwrap();
    let rejected = shared.join("gap.sock");
    let output = daemon("serve", &rejected).output().unwrap();
    assert_code(&output, 2);
    assert!(text(&output.stderr).contains("private directory"));
    assert!(!rejected.exists());
}

#[test]
fn watched_checks_send_heartbeats_and_stop_when_the_client_disconnects() {
    let home = tempfile::tempdir().unwrap();
    fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let socket = home.path().join("gap.sock");
    executable(
        &home.path().join("cargo"),
        r#"#!/bin/sh
printf '%s\n' "$$" > worker
trap '' INT TERM
while :; do sleep 0.025; done
"#,
    );
    let path = env::join_paths(
        std::iter::once(home.path().to_owned())
            .chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())),
    )
    .unwrap();
    let mut server = Process(
        daemon("serve", &socket)
            .current_dir(home.path())
            .env("PATH", path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    until("listening", || status(&socket));

    let mut watch = UnixStream::connect(&socket).unwrap();
    watch
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let args = ["--output", "abandoned", "--file", "src/model.rs"];
    let request = json!({"command": "watch", "args": args});
    serde_json::to_writer(&mut watch, &request).unwrap();
    watch.shutdown(Shutdown::Write).unwrap();
    let mut beats = [255; 2];
    watch.read_exact(&mut beats).unwrap();
    assert_eq!(beats, [0, 0]);
    let pid = until("worker launched", || {
        fs::read_to_string(home.path().join("worker"))
            .ok()?
            .trim()
            .parse::<i32>()
            .ok()
            .filter(|pid| *pid > 0)
    });
    assert_eq!(status(&socket).unwrap()["busy"], true);
    let busy = daemon("check", &socket)
        .args([
            "--watch",
            "--",
            "--output",
            "busy",
            "--file",
            "src/model.rs",
        ])
        .output()
        .unwrap();
    assert_code(&busy, 2);
    assert!(text(&busy.stderr).contains("running a gap check"));
    drop(watch);

    until("idle after disconnect", || {
        status(&socket).filter(|value| value["busy"] == false)
    });
    until("worker stopped", || {
        let gone = unsafe { libc::kill(pid, 0) } == -1
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        gone.then_some(())
    });
    assert!(!home.path().join("busy").exists());
    assert_code(&daemon("stop", &socket).output().unwrap(), 0);
    assert!(server.0.wait().unwrap().success());
}
