use std::{fs, process::Command};

#[test]
fn creates_a_standalone_crate_and_never_overwrites_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my stock");
    let init = || {
        Command::new(env!("CARGO_BIN_EXE_tenkei"))
            .arg("init")
            .arg(&path)
            .args(["--path", env!("CARGO_MANIFEST_DIR")])
            .output()
            .unwrap()
    };
    let result = init();
    assert!(result.status.success(), "{result:?}");
    assert!(path.join("src/main.rs").is_file());
    assert!(path.join("stock.qnt").is_file());
    assert!(path.join("Cargo.toml").is_file());
    tenkei::read_trace(&fs::read_to_string(path.join("stock.itf.json")).unwrap()).unwrap();
    fs::write(path.join("stock.qnt"), "user edits").unwrap();
    assert_eq!(init().status.code(), Some(2));
    assert_eq!(
        fs::read_to_string(path.join("stock.qnt")).unwrap(),
        "user edits"
    );
}
