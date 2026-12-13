use std::{error::Error, fs, path::Path};

pub const USAGE: &str = "tenkei init <new-directory> [--path <tenkei-crate>]";

pub fn run(args: &[String]) -> Result<(), Box<dyn Error>> {
    let (directory, dependency) = match args {
        [dir] => (dir, format!(r#""={}""#, env!("CARGO_PKG_VERSION"))),
        [dir, flag, path] if flag == "--path" => {
            let root = fs::canonicalize(path)?;
            if !root.join("Cargo.toml").is_file() {
                return Err("expected a crate directory containing Cargo.toml".into());
            }
            (
                dir,
                format!("{{ path = {} }}", serde_json::to_string(&root)?),
            )
        }
        _ => return Err(USAGE.into()),
    };
    if directory.is_empty() || directory.starts_with('-') {
        return Err(USAGE.into());
    }
    let destination = Path::new(directory);
    let manifest = format!(
        r#"[package]
name = "stock-check"
version = "0.1.0"
edition = "2024"
publish = false

[workspace]

[dependencies]
serde_json = "1"
tenkei = {dependency}
"#
    );
    fs::create_dir(destination)?;
    fs::create_dir(destination.join("src"))?;
    for (name, text) in [
        ("Cargo.toml", manifest.as_str()),
        ("src/main.rs", include_str!("templates/stock.rs")),
        ("stock.qnt", include_str!("../npm/template/stock.qnt")),
        (
            "stock.itf.json",
            include_str!("../npm/template/stock.itf.json"),
        ),
        (".gitignore", "/target/\n"),
    ] {
        fs::write(destination.join(name), text)?;
    }
    println!(
        "Created {directory}. Run cargo run or cargo test saved_history there to replay the fixture. Run cargo test with Quint on PATH to check stock.qnt too."
    );
    Ok(())
}
