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
    read_report(&mut check_command(path), code)
}

fn check_command(path: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tenkei"));
    command.arg("node-inputs").arg(path);
    command
}

fn read_report(command: &mut Command, code: i32) -> Value {
    let output = command.output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(code),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn named_environment_inputs_distinguish_missing_empty_and_changed_values() {
    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("input.ndjson");
    journal(
        &log,
        &[
            json!({"kind":"begin","pid":1,"thread":0}),
            json!({"kind":"env","pid":1,"thread":0,"name":"MODE","digest":digest("=β=1")}),
            json!({"kind":"env","pid":1,"thread":0,"name":"EMPTY","digest":digest("=")}),
            json!({"kind":"env","pid":1,"thread":0,"name":"MISSING","digest":"missing"}),
            json!({"kind":"end","pid":1,"thread":0}),
        ],
    );
    let check = |values: &[(&str, &str)], code| {
        read_report(
            check_command(&log).env_clear().envs(values.iter().copied()),
            code,
        )
    };
    assert_eq!(
        check(&[("MODE", "β=1"), ("EMPTY", "")], 0),
        json!({"status":"stable","tracked":3}),
    );
    assert_eq!(
        check(&[("MODE", "production"), ("MISSING", "")], 1),
        json!({"status":"changed","tracked":3,"changes":["env:EMPTY","env:MISSING","env:MODE"]}),
    );
}

#[test]
fn environment_keys_track_names_and_normalize_ignored_sets() {
    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("input.ndjson");
    let names = digest("ALPHA\0élément");
    journal(
        &log,
        &[
            json!({"kind":"begin","pid":1,"thread":0}),
            json!({"kind":"begin","pid":2,"thread":0}),
            json!({"kind":"env_keys","pid":1,"thread":0,"digest":names,"ignored":["SystemRoot","TEMPORARY"]}),
            json!({"kind":"env_keys","pid":2,"thread":0,"digest":names,"ignored":["TEMPORARY","SystemRoot"]}),
            json!({"kind":"end","pid":1,"thread":0}),
            json!({"kind":"end","pid":2,"thread":0}),
        ],
    );
    let mut command = check_command(&log);
    command
        .env_clear()
        .envs([("ALPHA", "one"), ("élément", "two")]);
    assert_eq!(
        read_report(&mut command, 0),
        json!({"status":"stable","tracked":1})
    );
    command
        .env("ALPHA", "another value")
        .env("TEMPORARY", "generated");
    assert_eq!(
        read_report(&mut command, 0),
        json!({"status":"stable","tracked":1})
    );
    command.env("NEW_KEY", "");
    assert_eq!(
        read_report(&mut command, 1),
        json!({"status":"changed","tracked":1,"changes":["env:*"]}),
    );
}

#[test]
fn divergent_environment_observations_remain_changed_at_the_original_value() {
    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("input.ndjson");
    journal(
        &log,
        &[
            json!({"kind":"begin","pid":1,"thread":0}),
            json!({"kind":"begin","pid":1,"thread":1}),
            json!({"kind":"env","pid":1,"thread":0,"name":"MODE","digest":digest("=initial")}),
            json!({"kind":"env","pid":1,"thread":1,"name":"MODE","digest":digest("=other")}),
            json!({"kind":"end","pid":1,"thread":0}),
            json!({"kind":"end","pid":1,"thread":1}),
        ],
    );
    assert_eq!(
        read_report(check_command(&log).env_clear().env("MODE", "initial"), 1),
        json!({"status":"changed","tracked":1,"changes":["env:MODE"]}),
    );
}

#[test]
fn exact_environment_lookup_uses_the_spelled_name() {
    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("input.ndjson");
    journal(
        &log,
        &[
            json!({"kind":"begin","pid":1,"thread":1}),
            json!({"kind":"env","pid":1,"thread":1,"name":"mode","exact":true,"digest":"missing"}),
            json!({"kind":"env","pid":1,"thread":1,"name":"MODE","exact":true,"digest":digest("=upper")}),
            json!({"kind":"end","pid":1,"thread":1}),
        ],
    );
    assert_eq!(
        read_report(check_command(&log).env_clear().env("MODE", "upper"), 0),
        json!({"status":"stable","tracked":2}),
    );
}

#[test]
fn invalid_environment_records_are_incomplete() {
    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("input.ndjson");
    for record in [
        json!({"kind":"env","pid":1,"thread":0,"name":"","digest":"missing"}),
        json!({"kind":"env","pid":1,"thread":0,"name":"A=B","digest":"missing"}),
        json!({"kind":"env","pid":1,"thread":0,"name":"A\0B","digest":"missing"}),
        json!({"kind":"env_keys","pid":1,"thread":0,"digest":digest(""),"ignored":["A","A"]}),
        json!({"kind":"env_keys","pid":1,"thread":0,"digest":"missing","ignored":[]}),
    ] {
        journal(
            &log,
            &[
                json!({"kind":"begin","pid":1,"thread":0}),
                record,
                json!({"kind":"end","pid":1,"thread":0}),
            ],
        );
        assert_eq!(check(&log, 2)["status"], "incomplete");
    }
}

#[cfg(unix)]
#[test]
fn non_utf8_environment_data_cannot_certify_inputs() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt as _};

    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("input.ndjson");
    for (key, value, record) in [
        (
            OsString::from("MODE"),
            OsString::from_vec(vec![0xff]),
            json!({"kind":"env","pid":1,"thread":0,"name":"MODE","digest":"missing"}),
        ),
        (
            OsString::from_vec(vec![0xff]),
            OsString::from("value"),
            json!({"kind":"env_keys","pid":1,"thread":0,"digest":digest(""),"ignored":[]}),
        ),
    ] {
        journal(
            &log,
            &[
                json!({"kind":"begin","pid":1,"thread":0}),
                record,
                json!({"kind":"end","pid":1,"thread":0}),
            ],
        );
        assert_eq!(
            read_report(check_command(&log).env_clear().env(key, value), 2)["status"],
            "incomplete",
        );
    }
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

#[test]
fn content_and_metadata_of_the_same_file_are_independent() {
    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("input.ndjson");
    let input = directory.path().join("input.txt");
    fs::write(&input, "sample").unwrap();
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        fs::set_permissions(&input, fs::Permissions::from_mode(0o640)).unwrap();
        fs::metadata(&input).unwrap().mode()
    };
    #[cfg(not(unix))]
    let mode = 0;
    let content = digest("sample");
    let metadata = digest(&format!("file\0{mode}\0{}\0{content}", "sample".len()));
    journal(
        &log,
        &[
            json!({"kind":"begin","pid":1,"thread":0}),
            json!({"kind":"read","pid":1,"thread":0,"path":input,"digest":content}),
            json!({"kind":"read","pid":1,"thread":0,"path":input,"source":"stat","digest":metadata}),
            json!({"kind":"end","pid":1,"thread":0}),
        ],
    );
    assert_eq!(check(&log, 0), json!({"status":"stable","tracked":2}));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&input, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(check(&log, 1)["changes"], json!([&input]));
    }
    fs::write(&input, "change").unwrap();
    assert_eq!(check(&log, 1)["changes"], json!([input]));
}

#[test]
fn listings_detect_additions_at_the_observed_depth_and_skip_the_runner_subtree() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("fixtures");
    let nested = root.join("nested");
    let output = root.join("runner-output");
    fs::create_dir_all(&nested).unwrap();
    fs::create_dir(&output).unwrap();
    fs::write(nested.join("before"), "data").unwrap();
    let exclude = output.canonicalize().unwrap();
    let shallow = output.join("shallow.ndjson");
    let recursive = output.join("recursive.ndjson");
    for (log, source, listing) in [
        (&shallow, "dir", "nested\0d\0"),
        (&recursive, "dirs", "nested\0d\0nested/before\0f\0"),
    ] {
        journal(
            log,
            &[
                json!({"kind":"begin","pid":1,"thread":0}),
                json!({"kind":"read","pid":1,"thread":0,"path":root,"source":source,"exclude":exclude,"digest":digest(listing)}),
                json!({"kind":"write","pid":1,"thread":0,"path":nested.join("after")}),
                json!({"kind":"end","pid":1,"thread":0}),
            ],
        );
    }
    fs::write(output.join("output.txt"), "ignored").unwrap();
    assert_eq!(check(&shallow, 0)["status"], "stable");
    assert_eq!(check(&recursive, 0)["status"], "stable");
    fs::write(nested.join("after"), "data").unwrap();
    assert_eq!(check(&shallow, 0)["status"], "stable");
    assert_eq!(check(&recursive, 1)["changes"], json!([&root]));
    fs::remove_dir_all(nested).unwrap();
    assert_eq!(check(&shallow, 1)["changes"], json!([root]));
}

#[cfg(unix)]
#[test]
fn symbolic_links_are_recorded_without_traversing_their_target_in_listings() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("input.ndjson");
    let root = directory.path().join("browse");
    fs::create_dir(&root).unwrap();
    let original = directory.path().join("original");
    fs::create_dir(&original).unwrap();
    fs::create_dir(directory.path().join("replacement")).unwrap();
    let link = root.join("link");
    symlink("../original", &link).unwrap();
    journal(
        &log,
        &[
            json!({"kind":"begin","pid":1,"thread":0}),
            json!({"kind":"read","pid":1,"thread":0,"path":root,"source":"dirs","digest":digest("link\0l\0")}),
            json!({"kind":"read","pid":1,"thread":0,"path":link,"source":"stat","digest":digest("directory")}),
            json!({"kind":"read","pid":1,"thread":0,"path":link,"source":"lstat","digest":digest("link\0../original")}),
            json!({"kind":"end","pid":1,"thread":0}),
        ],
    );
    fs::write(original.join("behind-link"), "data").unwrap();
    assert_eq!(check(&log, 0), json!({"status":"stable","tracked":3}));
    fs::remove_file(&link).unwrap();
    symlink("../replacement", &link).unwrap();
    assert_eq!(check(&log, 1)["changes"], json!([link]));
}

#[test]
fn a_listing_distinguishes_missing_paths_from_non_directories() {
    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("input.ndjson");
    let non_directory = directory.path().join("input.txt");
    fs::write(&non_directory, "a file").unwrap();
    journal(
        &log,
        &[
            json!({"kind":"begin","pid":1,"thread":0}),
            json!({"kind":"read","pid":1,"thread":0,"path":non_directory,"source":"dir","digest":"not_directory"}),
            json!({"kind":"end","pid":1,"thread":0}),
        ],
    );
    assert_eq!(check(&log, 0)["status"], "stable");
    fs::remove_file(&non_directory).unwrap();
    assert_eq!(check(&log, 1)["changes"], json!([non_directory]));
}

#[cfg(unix)]
#[test]
fn special_files_have_distinct_kinds_without_opening_them() {
    use std::{ffi::CString, os::unix::ffi::OsStrExt as _};

    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("input.ndjson");
    let root = directory.path().join("inputs");
    fs::create_dir(&root).unwrap();
    let input = root.join("entry");
    let fifo = CString::new(input.as_os_str().as_bytes()).unwrap();
    // The path is valid for this call and the temporary directory has no competing users.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    journal(
        &log,
        &[
            json!({"kind":"begin","pid":1,"thread":0}),
            json!({"kind":"read","pid":1,"thread":0,"path":root,"source":"dir","digest":digest("entry\0p\0")}),
            json!({"kind":"read","pid":1,"thread":0,"path":input,"source":"stat","digest":digest("fifo")}),
            json!({"kind":"end","pid":1,"thread":0}),
        ],
    );
    assert_eq!(check(&log, 0), json!({"status":"stable","tracked":2}));
    fs::remove_file(&input).unwrap();
    fs::write(&input, "a regular file").unwrap();
    assert_eq!(check(&log, 1)["changes"], json!([root, input]));
}

#[cfg(target_os = "linux")]
#[test]
fn a_non_utf8_directory_name_cannot_certify_a_listing() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt as _};

    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("input.ndjson");
    let root = directory.path().join("inputs");
    fs::create_dir(&root).unwrap();
    journal(
        &log,
        &[
            json!({"kind":"begin","pid":1,"thread":0}),
            json!({"kind":"read","pid":1,"thread":0,"path":root,"source":"dir","digest":digest("")}),
            json!({"kind":"end","pid":1,"thread":0}),
        ],
    );
    assert_eq!(check(&log, 0)["status"], "stable");
    fs::write(root.join(OsString::from_vec(vec![0xff])), "data").unwrap();
    assert_eq!(check(&log, 2)["status"], "incomplete");
}
