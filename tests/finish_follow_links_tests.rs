//! Integration tests for `phase finish` (T-057, T-324, DEC-077).

#[path = "support/finish.rs"]
mod support;

use phase::state::PhaseKind;
use std::fs;
use std::path::Path;
use std::process::Command;
use support::*;

fn create_dir_link(link: &Path, target: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        let output = Command::new("cmd")
            .args(["/D", "/S", "/C"])
            .raw_arg(format!(
                "\"mklink /J \"{}\" \"{}\"\"",
                link.display(),
                target.display()
            ))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "mklink /J failed: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(target, link).unwrap();
    }
}

#[test]
fn finish_does_not_follow_links_for_shared_land_check_folder() {
    // Case A: target/phase-land-check itself is a link/junction to an outside folder.
    let env_a = TestRepo::new();
    env_a.set_state(PhaseKind::Done, Vec::new());
    let outside_a = env_a.tmp.path().join("outside-a");
    fs::create_dir_all(&outside_a).unwrap();
    fs::write(outside_a.join("keep.txt"), "safe\n").unwrap();
    fs::create_dir_all(env_a.root().join("target")).unwrap();
    create_dir_link(
        &env_a.root().join("target").join("phase-land-check"),
        &outside_a,
    );

    let data_a = env_a.finish(false).unwrap();
    assert!(
        outside_a.join("keep.txt").is_file(),
        "outside target must never be deleted through a link"
    );
    assert_eq!(data_a["land_check_cache"]["removed"], false, "{data_a}");
    assert!(
        data_a["land_check_cache"]["skipped"]
            .as_str()
            .is_some_and(|reason| reason.contains("link")),
        "{data_a}"
    );

    // Case B: target itself is a link/junction to an outside folder containing phase-land-check.
    let env_b = TestRepo::new();
    env_b.set_state(PhaseKind::Done, Vec::new());
    let outside_b = env_b.tmp.path().join("outside-b");
    fs::create_dir_all(outside_b.join("phase-land-check")).unwrap();
    fs::write(
        outside_b.join("phase-land-check").join("keep.txt"),
        "safe\n",
    )
    .unwrap();
    create_dir_link(&env_b.root().join("target"), &outside_b);

    let data_b = env_b.finish(false).unwrap();
    assert!(
        outside_b
            .join("phase-land-check")
            .join("keep.txt")
            .is_file(),
        "linked target folder must never be followed"
    );
    assert_eq!(data_b["land_check_cache"]["removed"], false, "{data_b}");
    assert!(
        data_b["land_check_cache"]["skipped"]
            .as_str()
            .is_some_and(|reason| reason.contains("link")),
        "{data_b}"
    );

    // Case C: a link/junction sits inside a real target/phase-land-check directory.
    let env_c = TestRepo::new();
    env_c.set_state(PhaseKind::Done, Vec::new());
    let outside_c = env_c.tmp.path().join("outside-c");
    fs::create_dir_all(&outside_c).unwrap();
    fs::write(outside_c.join("keep.txt"), "safe\n").unwrap();
    let cache_c = env_c.root().join("target").join("phase-land-check");
    fs::create_dir_all(&cache_c).unwrap();
    fs::write(cache_c.join("artifact.o"), "obj\n").unwrap();
    create_dir_link(&cache_c.join("nested-link"), &outside_c);

    let data_c = env_c.finish(false).unwrap();
    assert!(!cache_c.exists(), "real cache folder must be removed");
    assert!(
        outside_c.join("keep.txt").is_file(),
        "nested link target must stay untouched"
    );
    assert_eq!(data_c["land_check_cache"]["removed"], true, "{data_c}");
}
