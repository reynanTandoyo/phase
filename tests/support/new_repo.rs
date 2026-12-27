//! A new git repository without starting git: `init` and three times `config`
//! cost four starts, and the tests need hundreds of repositories.

use std::fs;
use std::path::Path;

/// Makes `root` an empty repository on the branch `main`, like
/// `git init -b main` and one `git config <key> <value>` per entry of `config`.
/// Its commits skip the disk flush and the automatic maintenance.
pub fn new_repo(root: &Path, config: &[(&str, &str)]) {
    let git = root.join(".git");
    for dir in [
        "hooks",
        "info",
        "objects/info",
        "objects/pack",
        "refs/heads",
        "refs/tags",
    ] {
        fs::create_dir_all(git.join(dir)).unwrap();
    }
    fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    let mut text = format!(
        "[core]\n\trepositoryformatversion = 0\n\tfilemode = {}\n\tbare = false\n\tlogallrefupdates = true\n\tfsync = none\n",
        cfg!(unix)
    );
    if cfg!(windows) {
        text.push_str("\tsymlinks = false\n\tignorecase = true\n");
    }
    text.push_str("[gc]\n\tauto = 0\n[maintenance]\n\tauto = false\n");
    for (key, value) in config {
        let (section, name) = key.split_once('.').unwrap();
        text.push_str(&format!("[{section}]\n\t{name} = {value}\n"));
    }
    fs::write(git.join("config"), text).unwrap();
}
