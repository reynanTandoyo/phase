//! Integration tests for build-cache size reporting and warnings in

#[path = "support/cache_size.rs"]
mod support;

use phase::cmd::status::run_in;
use phase::config::CompiledConfig;
use std::fs;
use std::path::Path;
use std::process::Command;
// --- T-063: a recent measurement is reused instead of walking every time ---

// --- T-323: Cargo folders below the root, and the measurement of phase finish ---

use phase::build_cache::measure_build_cache;
use support::*;

/// Makes `<checkout>/<folder>` a Cargo folder whose `target` holds `len` bytes.
fn write_cargo_folder(checkout: &Path, folder: &str, len: usize) {
    let dir = checkout.join(folder);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("Cargo.toml"), "[workspace]\n").unwrap();
    write_cache_file(&dir, "a.bin", len);
}

fn status_bytes(fixture: &TestRepo) -> serde_json::Value {
    run_in(&fixture.repo, &EmptyTodo).unwrap().data["build_cache"]["bytes"].clone()
}

fn rust_config() -> CompiledConfig {
    CompiledConfig::from_toml(RUST_CONFIG, "phase.toml").unwrap()
}

/// Makes `link` a link to the folder `target`: a junction on Windows.
fn link_folder(target: &Path, link: &Path) {
    #[cfg(windows)]
    {
        let native = |path: &Path| path.to_string_lossy().replace('/', "\\");
        let out = Command::new("cmd")
            .args(["/C", "mklink", "/J", &native(link), &native(target)])
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink failed: {out:?}");
    }
    #[cfg(not(windows))]
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[test]
fn counts_cargo_folders_in_main_and_linked_worktree() {
    let fixture = TestRepo::new();
    fixture.write_config(RUST_CONFIG);
    let wt = fixture.add_worktree("worker-1");
    write_cargo_folder(fixture.repo.root(), "crates", 1_000);
    write_cargo_folder(fixture.repo.root(), "src-tauri", 200);
    write_cargo_folder(&wt, "crates", 30);
    write_cargo_folder(&wt, "src-tauri", 4);
    assert_eq!(status_bytes(&fixture), 1_234);
}

#[test]
fn root_target_is_counted_once_next_to_a_cargo_folder() {
    let fixture = TestRepo::new();
    fixture.write_config(RUST_CONFIG);
    write_cargo_folder(fixture.repo.root(), "", 1_000);
    write_cargo_folder(fixture.repo.root(), "crates", 200);
    assert_eq!(status_bytes(&fixture), 1_200);
}

#[test]
fn worktree_inside_the_main_checkout_is_counted_once() {
    let fixture = TestRepo::new();
    fixture.write_config(RUST_CONFIG);
    let wt = fixture.add_worktree("main-repo/inner");
    write_cargo_folder(&wt, "", 700);
    assert_eq!(status_bytes(&fixture), 700);
}

#[test]
fn a_new_cargo_folder_forces_a_walk() {
    let fixture = TestRepo::new();
    fixture.write_config(RUST_CONFIG);
    write_cargo_folder(fixture.repo.root(), "crates", 100);
    assert_eq!(status_bytes(&fixture), 100);
    write_cargo_folder(fixture.repo.root(), "src-tauri", 20);
    assert_eq!(status_bytes(&fixture), 120);
}

#[test]
fn links_are_not_followed() {
    let fixture = TestRepo::new();
    fixture.write_config(RUST_CONFIG);
    let root = fixture.repo.root().to_path_buf();
    write_cargo_folder(&root, "crates", 100);
    let outside = fixture._tmp.path().join("outside");
    write_cargo_folder(&outside, "", 5_000);

    link_folder(&outside, &root.join("linked"));
    link_folder(&outside, &root.join("target"));
    link_folder(&outside, &root.join("crates").join("target").join("inner"));
    assert_eq!(status_bytes(&fixture), 100);
}

#[test]
fn finish_measurement_always_walks_and_is_stored() {
    let fixture = TestRepo::new();
    fixture.write_config(RUST_CONFIG);
    let root = fixture.repo.root().to_path_buf();
    write_cache_file(&root, "a.bin", 1_000);
    assert_eq!(status_bytes(&fixture), 1_000);

    write_cache_file(&root, "a.bin", 3_000);
    let measured = measure_build_cache(&fixture.repo, &rust_config(), &[]);
    assert_eq!(measured.bytes, 3_000);
    assert!(measured.measured_at.is_some());

    // phase status reuses the stored result.
    write_cache_file(&root, "a.bin", 9_000);
    assert_eq!(status_bytes(&fixture), 3_000);
}

#[test]
fn left_out_paths_are_not_counted_and_not_stored() {
    let fixture = TestRepo::new();
    fixture.write_config(RUST_CONFIG);
    let root = fixture.repo.root().to_path_buf();
    let wt = fixture.add_worktree("worker-1");
    write_cache_file(&root, "a.bin", 1_000);
    write_cache_file(&wt, "b.bin", 200);
    let land = root.join("target").join("phase-land-check");
    fs::create_dir_all(&land).unwrap();
    fs::write(land.join("c.bin"), vec![0u8; 30]).unwrap();

    let left_out = [wt, land];
    let measured = measure_build_cache(&fixture.repo, &rust_config(), &left_out);
    assert_eq!(measured.bytes, 1_000);
    assert!(!cache_file(&fixture).exists());

    // A stored full result stays as it is.
    assert_eq!(status_bytes(&fixture), 1_230);
    let before = fs::read_to_string(cache_file(&fixture)).unwrap();
    measure_build_cache(&fixture.repo, &rust_config(), &left_out);
    assert_eq!(fs::read_to_string(cache_file(&fixture)).unwrap(), before);
}
