//! Small programs that stand in for real tools, compiled once per source text.

#![allow(dead_code)]

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The program built from `source`. It stays in the temporary folder for the
/// other test programs and the next runs: compiling costs a second, and Windows
/// can hold a program it has never seen for many seconds when it first starts.
/// Files there are no inputs of a test, so two tests may build it at once.
fn built(source: &str) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    source.hash(&mut hasher);
    let dir = std::env::temp_dir().join("phase-test-programs");
    let suffix = std::env::consts::EXE_SUFFIX;
    let program = dir.join(format!("{:016x}{suffix}", hasher.finish()));
    if program.is_file() {
        return program;
    }
    fs::create_dir_all(&dir).expect("create the folder of the fake programs");
    let work = tempfile::tempdir_in(&dir).expect("create a build folder");
    let main = work.path().join("main.rs");
    fs::write(&main, source).expect("write the source of the fake program");
    let new = work.path().join(format!("main{suffix}"));
    let output = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .arg("--edition=2021")
        .arg("-o")
        .arg(&new)
        .arg(&main)
        .stdin(Stdio::null())
        .output()
        .expect("run rustc");
    assert!(
        output.status.success(),
        "rustc could not build the fake program: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    // A rename shows other tests the whole program or none. It fails when another
    // test was faster and its program already runs.
    if let Err(err) = fs::rename(&new, &program) {
        assert!(program.is_file(), "keep the fake program: {err}");
    }
    program
}

/// Puts the program built from `source` into `dir` under each of `names`.
pub fn install(dir: &Path, names: &[&str], source: &str) {
    let program = built(source);
    for name in names {
        let target = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        fs::copy(&program, target).expect("copy the fake program");
    }
}

/// The bytes of the program built from `source`.
pub fn bytes(source: &str) -> Vec<u8> {
    fs::read(built(source)).expect("read the fake program")
}
