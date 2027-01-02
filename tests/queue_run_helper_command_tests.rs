//! Tests of the heavy commands in the machine-wide queue (DEC-074), with the

#[path = "support/queue_run_1.rs"]
mod support1;
#[path = "support/queue_run_2.rs"]
mod support2;

use phase::queue::{Entry, Target, WaitStatus, spoken_duration};
use std::path::PathBuf;

#[test]
fn the_wait_line_names_the_running_command() {
    let now = chrono::Utc::now();
    let mut status = WaitStatus {
        lane: Target::Test.lane(),
        ahead: 1,
        holder: Some(Entry {
            pid: 1,
            repo_root: PathBuf::from("C:/repos/Zephium"),
            project: "Zephium".to_owned(),
            target: Target::Test,
            since: (now - chrono::Duration::seconds(6 * 60 + 20)).to_rfc3339(),
            expected_ms: Some(12 * 60_000),
            alone: false,
            expected_peak_bytes: None,
            priority: Some(5),
        }),
        reason: None,
        waited_ms: 0,
        starts_in_ms: None,
    };
    assert_eq!(
        status.line(now),
        "Waiting for Zephium (test, running 6 min, usually 12 min); 1 ahead of you."
    );
    status.starts_in_ms = Some(4 * 60_000 + 20_000);
    assert_eq!(
        status.line(now),
        "Waiting for Zephium (test, running 6 min, usually 12 min); 1 ahead of you; you start in about 4 min."
    );
    status.holder = None;
    status.ahead = 2;
    status.starts_in_ms = None;
    assert_eq!(
        status.line(now),
        "Waiting for another phase run; 2 ahead of you."
    );
    assert_eq!(spoken_duration(45_900), "45 s");
    assert_eq!(spoken_duration(370_000), "6 min 10 s");
    assert_eq!(spoken_duration(3_900_000), "1 h 5 min");
}
