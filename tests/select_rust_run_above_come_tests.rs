#[path = "support/select_rust_run.rs"]
mod support;

use phase::select::rust_run::cargo_config;
use std::path::PathBuf;
use support::*;
use tempfile::TempDir;

#[test]
fn cargo_settings_come_from_every_folder_above_and_from_the_options() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cwd = root.join("a/b");
    write_file(root, "a/b/.cargo/config", "[env]\nX = \"1\"\n");
    write_file(
        root,
        ".cargo/config.toml",
        "include = [\"more.toml\", { path = \"../maybe.toml\", optional = true }]\n",
    );
    write_file(root, ".cargo/more.toml", "include = [\"config.toml\"]\n");
    write_file(root, "a/b/extra.toml", "[build]\njobs = 2\n");
    let args = ["--config", "extra.toml", "--config=net.offline=false"].map(str::to_string);

    let config = cargo_config(&cwd, &args);
    assert_eq!(config.untraceable, None);
    assert!(config.folders.is_empty());
    let files = [
        ".cargo/config.toml",
        ".cargo/more.toml",
        "a/b/.cargo/config",
        "a/b/extra.toml",
    ];
    assert_eq!(below(root, &config.files), names(&files));
    let absent = [
        ".cargo/../maybe.toml",
        ".cargo/config",
        "a/.cargo/config",
        "a/.cargo/config.toml",
        "a/b/.cargo/config.toml",
    ];
    assert_eq!(below(root, &config.absent), names(&absent));
    // The one in cargo's home folder.
    let home = std::env::var_os("CARGO_HOME").map_or_else(
        || std::env::home_dir().unwrap().join(".cargo"),
        PathBuf::from,
    );
    for name in ["config", "config.toml"] {
        let path = home.join(name);
        assert!(
            config.files.contains(&path) || config.absent.contains(&path),
            "{path:?}"
        );
    }

    write_file(root, "a/.cargo/config.toml", "not TOML");
    let broken = cargo_config(&cwd, &[]);
    assert!(has_file(&broken.files, "a/.cargo/config.toml"));
    let why = broken.untraceable.expect("untraceable");
    assert!(why.starts_with("the cargo settings in "), "{why}");
}
