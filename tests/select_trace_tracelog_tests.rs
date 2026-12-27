//! Tests for the trace model of traced test selection (T-198): merging trace

#[path = "support/select_trace.rs"]
mod support;

use phase::error::PhaseError;
use phase::runner::{RunOptions, RunOutcome};
use phase::select::trace::{
    CANNOT_SPLIT_REASON, NoTracer, Observed, SplitTrace, TraceLog, Tracer, normalize,
};
use std::path::Path;
use support::*;

// ---- SplitTrace --------------------------------------------------------

/// A tracer that only knows [`Tracer::run`].
struct WholeRunTracer(TraceLog);

impl Tracer for WholeRunTracer {
    fn check(&self) -> Result<(), String> {
        Ok(())
    }

    fn run(
        &self,
        command: &str,
        _options: &RunOptions,
        _log_dir: &Path,
    ) -> Result<(RunOutcome, TraceLog), PhaseError> {
        let outcome = RunOutcome {
            exit_code: 7,
            stdout: command.to_string(),
            stderr: String::new(),
            duration_ms: 1,
            cpu_ms: None,
            peak_memory_bytes: None,
            timed_out: false,
        };
        Ok((outcome, self.0.clone()))
    }
}

// ---- TraceLog ----------------------------------------------------------

#[test]
fn merge_unions_every_set_and_keeps_each_reason_once() {
    let first = TraceLog {
        opened: set(&["a"]),
        written: set(&["w1"]),
        listed: set(&["d1"]),
        searched: searches(&[("d1", "a*")]),
        absent: set(&["m1"]),
        untraceable: Some("child not traced".to_string()),
    };
    let second = TraceLog {
        opened: set(&["a", "b"]),
        written: set(&["w2"]),
        listed: set(&["d2"]),
        searched: searches(&[("d1", "a*"), ("d1", "b*")]),
        absent: set(&["m2"]),
        untraceable: Some("32-bit child".to_string()),
    };
    let third = TraceLog {
        untraceable: Some("child not traced".to_string()),
        ..TraceLog::default()
    };
    let all = TraceLog::merged([first, second, third]);
    assert_eq!(all.opened, set(&["a", "b"]));
    assert_eq!(all.written, set(&["w1", "w2"]));
    assert_eq!(all.listed, set(&["d1", "d2"]));
    assert_eq!(all.searched, searches(&[("d1", "a*"), ("d1", "b*")]));
    assert_eq!(all.absent, set(&["m1", "m2"]));
    assert_eq!(
        all.untraceable.as_deref(),
        Some("child not traced; 32-bit child")
    );
    assert!(TraceLog::merged(Vec::new()).is_empty());

    let mut log = TraceLog::default();
    log.mark_untraceable("x");
    assert_eq!(log.untraceable.as_deref(), Some("x"));
    assert!(!log.is_empty());
    assert!(!searching(&[("d", "a*")]).is_empty());
}

#[test]
fn add_keeps_each_reason_once_when_both_logs_have_several() {
    let mut log = TraceLog {
        opened: set(&["a"]),
        untraceable: Some("one; two".to_string()),
        ..TraceLog::default()
    };
    log.add(&TraceLog {
        opened: set(&["b"]),
        written: set(&["w"]),
        listed: set(&["d"]),
        searched: searches(&[("d", "a*")]),
        absent: set(&["m"]),
        untraceable: Some("two; three; one".to_string()),
    });
    assert_eq!(
        log,
        TraceLog {
            opened: set(&["a", "b"]),
            written: set(&["w"]),
            listed: set(&["d"]),
            searched: searches(&[("d", "a*")]),
            absent: set(&["m"]),
            untraceable: Some("one; two; three".to_string()),
        }
    );
}

#[test]
fn a_tracer_without_its_own_split_shares_everything_and_says_why() {
    let log = TraceLog {
        opened: set(&["a_test.dart", "b_test.dart"]),
        untraceable: Some("child not traced".to_string()),
        ..TraceLog::default()
    };
    let tracer: Box<dyn Tracer> = Box::new(WholeRunTracer(log.clone()));
    let (outcome, split) = tracer
        .run_split("flutter test", &RunOptions::new(), Path::new("."))
        .unwrap();
    assert_eq!(outcome.exit_code, 7);
    assert_eq!(outcome.stdout, "flutter test");
    assert!(split.files.is_empty());
    assert_eq!(split.shared, log);
    assert_eq!(split.unusable.as_deref(), Some(CANNOT_SPLIT_REASON));
    assert_eq!(split.whole(), log);

    let error = NoTracer
        .run_split("flutter test", &RunOptions::new(), Path::new("."))
        .unwrap_err();
    assert_eq!(error.code(), "command_failed");
}

#[test]
fn the_whole_of_a_split_run_is_the_shared_log_and_every_file() {
    let split = SplitTrace {
        files: [
            ("a_test.dart".to_string(), opened(&["a", "both"])),
            (
                "b_test.dart".to_string(),
                TraceLog {
                    written: set(&["out"]),
                    untraceable: Some("child 7 was not traced".to_string()),
                    ..opened(&["b", "both"])
                },
            ),
        ]
        .into(),
        shared: opened(&["tool"]),
        unusable: None,
    };
    assert_eq!(
        split.whole(),
        TraceLog {
            written: set(&["out"]),
            untraceable: Some("child 7 was not traced".to_string()),
            ..opened(&["a", "b", "both", "tool"])
        }
    );
}

#[test]
fn trace_log_and_observed_round_trip_through_json() {
    let log = TraceLog {
        opened: set(&[r"C:\Repo\src\a.py"]),
        searched: searches(&[(r"C:\Repo\src", "<.py")]),
        ..TraceLog::default()
    };
    let text = serde_json::to_string(&log).unwrap();
    assert_eq!(serde_json::from_str::<TraceLog>(&text).unwrap(), log);
    // Missing sets load as empty.
    assert_eq!(
        serde_json::from_str::<TraceLog>("{}").unwrap(),
        TraceLog::default()
    );

    let observed = normalize(&log, &win_roots(), &win_universe());
    let text = serde_json::to_string(&observed).unwrap();
    assert!(text.contains(r#"{"read":"src/a.py"}"#), "{text}");
    assert_eq!(serde_json::from_str::<Observed>(&text).unwrap(), observed);
}
