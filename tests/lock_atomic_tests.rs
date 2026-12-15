use std::fs;
use std::thread;
use std::time::Duration;

use phase::atomic::{write_atomic, write_atomic_str};
use phase::error::{EXIT_LOCK_BUSY, PhaseError};
use phase::lock::FileLock;
use tempfile::tempdir;

#[test]
fn exclusive_lock_contention_returns_lock_busy() {
    let dir = tempdir().expect("tempdir");
    let lock_path = dir.path().join("phase.lock");

    let _guard = FileLock::acquire(&lock_path).expect("first lock should succeed");

    let err = FileLock::acquire_with_timeout(&lock_path, Duration::from_millis(80))
        .expect_err("second lock must fail while first is held");

    assert!(
        matches!(err, PhaseError::LockBusy { .. }),
        "expected LockBusy, got {err:?}"
    );
    assert_eq!(err.code(), "lock_busy");
    assert_eq!(err.exit_code(), EXIT_LOCK_BUSY);
}

#[test]
fn try_acquire_fails_immediately_when_locked_and_succeeds_after_drop() {
    let dir = tempdir().expect("tempdir");
    let lock_path = dir.path().join("phase.lock");

    let guard = FileLock::try_acquire(&lock_path).expect("first try_acquire should succeed");
    assert_eq!(guard.path(), lock_path.as_path());

    let err = FileLock::try_acquire(&lock_path).expect_err("contended try_acquire must fail");
    assert!(matches!(err, PhaseError::LockBusy { .. }));

    drop(guard);

    let _reacquired =
        FileLock::try_acquire(&lock_path).expect("lock should be acquirable after drop");
}

#[test]
fn lock_succeeds_when_holder_releases_within_timeout() {
    let dir = tempdir().expect("tempdir");
    let lock_path = dir.path().join("phase.lock");

    let guard = FileLock::acquire(&lock_path).expect("initial lock");
    let handle = thread::spawn(move || {
        thread::sleep(Duration::from_millis(60));
        drop(guard);
    });

    let _second = FileLock::acquire_with_timeout(&lock_path, Duration::from_secs(2))
        .expect("lock should succeed after holder releases");
    handle.join().expect("holder thread");
}

#[test]
fn lock_creates_missing_parent_directories() {
    let dir = tempdir().expect("tempdir");
    let lock_path = dir.path().join("nested").join("dir").join("phase.lock");

    let _guard = FileLock::acquire(&lock_path).expect("should create parent dirs and lock");
    assert!(lock_path.exists());
}

#[test]
fn atomic_write_creates_and_overwrites_cleanly_without_leftover_temps() {
    let dir = tempdir().expect("tempdir");
    let target = dir.path().join("state.json");

    write_atomic(
        &target,
        b"{\"phase\":\"CODE\",\"long\":\"0123456789abcdef\"}",
    )
    .expect("initial atomic write");
    assert_eq!(
        fs::read(&target).expect("read initial"),
        b"{\"phase\":\"CODE\",\"long\":\"0123456789abcdef\"}"
    );

    // Overwrite with shorter content to verify full replacement (no trailing bytes).
    write_atomic(&target, b"{\"phase\":\"TEST\"}").expect("shorter overwrite");
    assert_eq!(
        fs::read(&target).expect("read shorter"),
        b"{\"phase\":\"TEST\"}"
    );

    // Overwrite with longer content.
    let large = vec![b'x'; 64 * 1024];
    write_atomic(&target, &large).expect("larger overwrite");
    assert_eq!(fs::read(&target).expect("read larger"), large);

    // Ensure no leftover sibling temp files remain.
    let entries: Vec<_> = fs::read_dir(dir.path())
        .expect("read_dir")
        .map(|e| e.expect("entry").file_name())
        .collect();
    assert_eq!(entries.len(), 1, "unexpected leftover files: {entries:?}");
}

#[test]
fn atomic_write_creates_missing_parent_directories_and_writes_str() {
    let dir = tempdir().expect("tempdir");
    let target = dir.path().join("a").join("b").join("journal.jsonl");

    write_atomic_str(&target, "{\"seq\":1}\n").expect("write_atomic_str");
    assert_eq!(
        fs::read_to_string(&target).expect("read_to_string"),
        "{\"seq\":1}\n"
    );
}
