//! Tests for `phase queue` and the `Queue:` section of `phase status` (DEC-074).

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use chrono::{DateTime, TimeDelta, Utc};
use phase::cmd::queue::{self as queue_cmd, QueueData};
use phase::cmd::status::{self as status_cmd, StatusData};
use phase::gates::TodoInspector;
use phase::git::Repo;
use phase::queue::{
    Entry, Lane, LaneSnapshot, QUEUE_DIR_ENV, Queue, Request, Snapshot, Target, WaitReason,
};
use phase::state::{JournalEntry, PhaseKind, StateStore};
use phase::todo_cli::TaskInfo;
use serde_json::{Value, json};
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

const DEADLINE: Duration = Duration::from_secs(30);

fn phase_bin(args: &[&str], dir: &Path, queue_dir: &Path) -> Result<Output, Box<dyn Error>> {
    Ok(Process::new(env!("CARGO_BIN_EXE_phase"))
        .args(args)
        .current_dir(dir)
        .env(QUEUE_DIR_ENV, queue_dir)
        .stdin(Stdio::null())
        .output()?)
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn wait_until(queue: &Queue, what: &str, done: impl Fn(&Snapshot) -> bool) {
    let start = Instant::now();
    while !done(&queue.snapshot()) {
        assert!(start.elapsed() < DEADLINE, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn entry(
    project: &str,
    repo_root: &str,
    target: Target,
    since: DateTime<Utc>,
    expected_ms: Option<u64>,
) -> Entry {
    Entry {
        pid: 4242,
        repo_root: PathBuf::from(repo_root),
        project: project.to_owned(),
        target,
        since: since.to_rfc3339(),
        expected_ms,
        alone: false,
        expected_peak_bytes: None,
    }
}

/// A lane in which one command runs, known or not.
fn busy_lane(holder: Option<Entry>, waiting: Vec<Entry>) -> LaneSnapshot {
    LaneSnapshot {
        busy: true,
        holders: holder.iter().cloned().collect(),
        holder,
        claim: None,
        waiting,
        reason: None,
    }
}

struct EmptyTodo;

impl TodoInspector for EmptyTodo {
    fn open_tasks(&self) -> Result<Vec<TaskInfo>, phase::error::PhaseError> {
        Ok(Vec::new())
    }

    fn task(&self, id: &str) -> Result<TaskInfo, phase::error::PhaseError> {
        Err(phase::error::PhaseError::gate_refused(format!(
            "no task {id}"
        )))
    }

    fn max_task_id(&self) -> Result<u32, phase::error::PhaseError> {
        Ok(0)
    }
}

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let output = Process::new("git").arg("-C").arg(dir).args(args).output()?;
    assert!(output.status.success(), "git {args:?}: {output:?}");
    Ok(())
}

fn temp_repo() -> Result<(TempDir, Repo), Box<dyn Error>> {
    let dir = TempDir::new()?;
    let root = dir.path().join("my-app");
    fs::create_dir(&root)?;
    git(&root, &["init", "-b", "main"])?;
    git(&root, &["config", "user.email", "test@example.com"])?;
    git(&root, &["config", "user.name", "Test User"])?;
    fs::write(root.join("README.md"), "hello\n")?;
    git(&root, &["add", "."])?;
    git(&root, &["commit", "-m", "init"])?;
    let repo = Repo::discover(&root)?;
    Ok((dir, repo))
}

// ---------------------------------------------------------------- phase queue

#[test]
fn queue_works_outside_git_without_todo_or_dossier_and_creates_nothing() -> TestResult {
    let plain_dir = TempDir::new()?;
    let queue_parent = TempDir::new()?;
    let missing_queue_dir = queue_parent.path().join("queue-does-not-exist");

    let output = Process::new(env!("CARGO_BIN_EXE_phase"))
        .args(["queue"])
        .current_dir(plain_dir.path())
        .env(QUEUE_DIR_ENV, &missing_queue_dir)
        .env("PATH", "")
        .stdin(Stdio::null())
        .output()?;

    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(stderr(&output).is_empty(), "stderr: {}", stderr(&output));
    let out = stdout(&output);
    assert!(out.contains("Compute: free"), "{out}");
    assert!(out.contains("Live: free"), "{out}");
    assert!(
        !missing_queue_dir.exists(),
        "phase queue must not create the queue directory"
    );
    Ok(())
}

#[test]
fn queue_json_reports_both_lanes_when_free() -> TestResult {
    let plain_dir = TempDir::new()?;
    let queue_parent = TempDir::new()?;
    let missing_queue_dir = queue_parent.path().join("no-queue");

    let output = phase_bin(&["queue", "--json"], plain_dir.path(), &missing_queue_dir)?;
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(stderr(&output).is_empty());

    let text = stdout(&output);
    assert_eq!(text.lines().count(), 1, "{text}");
    let value: Value = serde_json::from_str(&text)?;
    assert_eq!(value["ok"], true);
    assert_eq!(value["command"], "queue");
    assert_eq!(value["data"]["compute"]["busy"], false);
    assert_eq!(value["data"]["compute"]["holder"], Value::Null);
    assert_eq!(value["data"]["compute"]["waiting"], Value::Array(vec![]));
    assert_eq!(value["data"]["live"]["busy"], false);
    assert_eq!(value["data"]["live"]["holder"], Value::Null);
    assert_eq!(value["data"]["live"]["waiting"], Value::Array(vec![]));
    assert!(!missing_queue_dir.exists());
    Ok(())
}

#[test]
fn queue_shows_running_holders_and_waiters_in_order() -> TestResult {
    let work_dir = TempDir::new()?;
    let queue_dir = TempDir::new()?;
    let queue = Queue::at(queue_dir.path());

    let compute_holder = queue.acquire(
        &Request {
            target: Target::Test,
            repo_root: PathBuf::from("C:/repos/Zephium"),
            expected_ms: Some(12 * 60 * 1000),
            alone: false,
            expected_peak_bytes: None,
        },
        false,
        |_| {},
    )?;
    let live_holder = queue.acquire(
        &Request {
            target: Target::LiveCheck,
            repo_root: PathBuf::from("C:/repos/Dashboard"),
            expected_ms: Some(45 * 1000),
            alone: false,
            expected_peak_bytes: None,
        },
        false,
        |_| {},
    )?;

    let mut threads = Vec::new();
    for (idx, (name, target)) in [("Alpha", Target::Build), ("Beta", Target::Baseline)]
        .into_iter()
        .enumerate()
    {
        let q = queue.clone();
        threads.push(thread::spawn(move || {
            let guard = q
                .acquire(
                    &Request {
                        target,
                        repo_root: PathBuf::from(format!("C:/repos/{name}")),
                        expected_ms: None,
                        alone: false,
                        expected_peak_bytes: None,
                    },
                    true,
                    |_| {},
                )
                .unwrap();
            drop(guard);
        }));
        wait_until(&queue, "waiter to join", |snap| {
            snap.compute.waiting.len() == idx + 1
        });
    }

    // Human output
    let output = phase_bin(&["queue"], work_dir.path(), queue_dir.path())?;
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let out = stdout(&output);
    let lines: Vec<&str> = out.lines().collect();
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("Compute: Zephium (test, running ")
                && l.contains("usually 12 min)")),
        "{out}"
    );
    let alpha_pos = lines
        .iter()
        .position(|l| l.contains("1. Alpha (build, waiting "))
        .ok_or_else(|| format!("missing Alpha waiter in:\n{out}"))?;
    let beta_pos = lines
        .iter()
        .position(|l| l.contains("2. Beta (baseline, waiting "))
        .ok_or_else(|| format!("missing Beta waiter in:\n{out}"))?;
    assert!(alpha_pos < beta_pos, "waiters out of order:\n{out}");
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("Live: Dashboard (live-check, running ")
                && l.contains("usually 45 s)")),
        "{out}"
    );

    // JSON output
    let json_out = phase_bin(&["queue", "--json"], work_dir.path(), queue_dir.path())?;
    assert_eq!(json_out.status.code(), Some(0));
    let value: Value = serde_json::from_str(&stdout(&json_out))?;
    assert_eq!(value["ok"], true);
    assert_eq!(value["data"]["compute"]["busy"], true);
    assert_eq!(value["data"]["compute"]["holder"]["project"], "Zephium");
    assert_eq!(value["data"]["compute"]["holder"]["target"], "test");
    assert_eq!(
        value["data"]["compute"]["holder"]["expected_ms"],
        12 * 60 * 1000
    );
    assert!(value["data"]["compute"]["holder"]["elapsed_ms"].is_u64());
    let waiting = value["data"]["compute"]["waiting"]
        .as_array()
        .ok_or("waiting is not an array")?;
    assert_eq!(waiting.len(), 2);
    assert_eq!(waiting[0]["project"], "Alpha");
    assert_eq!(waiting[0]["target"], "build");
    assert_eq!(waiting[1]["project"], "Beta");
    assert_eq!(waiting[1]["target"], "baseline");
    assert_eq!(value["data"]["live"]["busy"], true);
    assert_eq!(value["data"]["live"]["holder"]["project"], "Dashboard");
    assert_eq!(value["data"]["live"]["holder"]["target"], "live-check");

    drop(compute_holder);
    drop(live_holder);
    for handle in threads {
        handle.join().unwrap();
    }
    Ok(())
}

#[test]
fn queue_reading_never_removes_stale_files_or_creates_locks() -> TestResult {
    let work_dir = TempDir::new()?;
    let queue_dir = TempDir::new()?;
    let compute_dir = queue_dir.path().join("compute");
    fs::create_dir_all(&compute_dir)?;
    let stale_ticket = compute_dir.join("00000000000000000001-0000000001.ticket");
    let stale_json = compute_dir.join("00000000000000000001-0000000001.ticket.json");
    fs::write(&stale_ticket, b"1")?;
    fs::write(&stale_json, b"{}")?;

    let output = phase_bin(&["queue"], work_dir.path(), queue_dir.path())?;
    assert_eq!(output.status.code(), Some(0));
    let out = stdout(&output);
    assert!(out.contains("Compute: free"), "{out}");
    assert!(out.contains("Live: free"), "{out}");
    // Stale files are untouched and no lock/gate files were created.
    assert!(stale_ticket.exists());
    assert!(stale_json.exists());
    assert!(!queue_dir.path().join("compute.lock").exists());
    assert!(!queue_dir.path().join("compute.2.lock").exists());
    assert!(!queue_dir.path().join("compute.gate").exists());
    assert!(!queue_dir.path().join("live.lock").exists());
    assert!(!queue_dir.path().join("live.gate").exists());
    Ok(())
}

#[test]
fn render_human_formats_durations_and_unknown_holder() -> TestResult {
    let now = Utc::now();
    let snapshot = Snapshot {
        compute: busy_lane(
            Some(entry(
                "Zephium",
                "C:/repos/Zephium",
                Target::Test,
                now - TimeDelta::seconds(6 * 60 + 10),
                Some(12 * 60 * 1000),
            )),
            vec![
                entry(
                    "phase",
                    "C:/repos/phase",
                    Target::Build,
                    now - TimeDelta::seconds(2 * 60 + 5),
                    None,
                ),
                entry(
                    "todo",
                    "C:/repos/todo",
                    Target::TestChanged,
                    now - TimeDelta::seconds(15),
                    None,
                ),
            ],
        ),
        live: busy_lane(None, Vec::new()),
    };
    let report = queue_cmd::run_with_snapshot(&snapshot, now)?;
    assert_eq!(
        report.human,
        "Compute: Zephium (test, running 6 min 10 s, usually 12 min)\n  1. phase (build, waiting 2 min 5 s)\n  2. todo (test-changed, waiting 15 s)\nLive: busy (another phase run)"
    );
    Ok(())
}

// ------------------------------------------------------------- two holders

/// The projects that take the seats of the Compute lane, in seat order.
const SEAT_NAMES: [&str; 4] = ["Zephium", "todo", "Lantern", "Quill"];

/// A Compute lane with `seats` (up to four) running projects, with or without waiters.
fn compute_snapshot(now: DateTime<Utc>, seats: usize, waiting: bool) -> Snapshot {
    let made = |project: &str, target, seconds| {
        entry(
            project,
            &format!("C:/repos/{project}"),
            target,
            now - TimeDelta::seconds(seconds),
            None,
        )
    };
    let holders: Vec<Entry> = SEAT_NAMES
        .into_iter()
        .take(seats)
        .map(|project| made(project, Target::Test, 30))
        .collect();
    let waiters: Vec<Entry> = ["phase", "dossier"]
        .into_iter()
        .filter(|_| waiting)
        .map(|project| made(project, Target::Build, 15))
        .collect();
    Snapshot {
        compute: LaneSnapshot {
            busy: seats > 0,
            holder: holders.first().cloned(),
            holders,
            claim: None,
            waiting: waiters,
            reason: waiting.then_some(WaitReason::BusyCpu),
        },
        live: LaneSnapshot::default(),
    }
}

#[test]
fn queue_prints_every_holder_and_why_the_first_waiter_waits() -> TestResult {
    let now = Utc::now();
    let waiters = "\n  1. phase (build, waiting 15 s; waits because the CPU is busy)\n  2. dossier (build, waiting 15 s)";
    for seats in 0..=SEAT_NAMES.len() {
        let head = if seats == 0 {
            "Compute: free".to_owned()
        } else {
            SEAT_NAMES[..seats]
                .iter()
                .map(|project| format!("Compute: {project} (test, running 30 s)"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        for waiting in [false, true] {
            let report = queue_cmd::run_with_snapshot(&compute_snapshot(now, seats, waiting), now)?;
            let tail = if waiting { waiters } else { "" };
            assert_eq!(report.human, format!("{head}{tail}\nLive: free"));

            let compute = &report.data["compute"];
            assert_eq!(compute["holders"].as_array().map(Vec::len), Some(seats));
            for (seat, project) in SEAT_NAMES[..seats].iter().enumerate() {
                assert_eq!(compute["holders"][seat]["project"], json!(project));
            }
            assert_eq!(compute["holder"], compute["holders"][0]);
            let reason = if waiting {
                json!("busy-cpu")
            } else {
                Value::Null
            };
            assert_eq!(compute["reason"], reason);
        }
    }
    Ok(())
}

#[test]
fn status_finds_this_repo_in_either_seat_and_names_the_neighbour() {
    let now = Utc::now();
    let snapshot = compute_snapshot(now, 2, true);
    let summary = |root: &str, phase| {
        status_cmd::queue_status_from_snapshot(&snapshot, Path::new(root), phase, false, now)
            .summary
    };
    assert_eq!(
        summary("C:/repos/Zephium", PhaseKind::Code).as_deref(),
        Some("running test on compute lane (30 s), beside todo (test, running 30 s)")
    );
    assert_eq!(
        summary("C:/repos/todo", PhaseKind::Code).as_deref(),
        Some("running test on compute lane (30 s), beside Zephium (test, running 30 s)")
    );
    let both = "Zephium (test, running 30 s) and todo (test, running 30 s)";
    assert_eq!(
        summary("C:/repos/phase", PhaseKind::Code),
        Some(format!(
            "waiting for build on compute lane (15 s; 2 ahead, held by {both})"
        ))
    );
    assert_eq!(
        summary("C:/repos/other", PhaseKind::Test),
        Some(format!("compute lane held by {both} (2 waiting)"))
    );
}

#[test]
fn status_names_every_neighbour_with_three_and_four_seats() {
    let now = Utc::now();
    let line = |project: &str| format!("{project} (test, running 30 s)");
    for seats in [3, 4] {
        let snapshot = compute_snapshot(now, seats, true);
        let running = &SEAT_NAMES[..seats];
        for (seat, own) in running.iter().enumerate() {
            let neighbours: Vec<String> = running
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != seat)
                .map(|(_, project)| line(project))
                .collect();
            let root = format!("C:/repos/{own}");
            let status = status_cmd::queue_status_from_snapshot(
                &snapshot,
                Path::new(&root),
                PhaseKind::Code,
                false,
                now,
            );
            assert_eq!(
                status.summary,
                Some(format!(
                    "running test on compute lane (30 s), beside {}",
                    neighbours.join(", ")
                )),
                "{own} in {seats} seats"
            );
        }

        // A project that waits names every holder, not only the first one.
        let status = status_cmd::queue_status_from_snapshot(
            &snapshot,
            Path::new("C:/repos/phase"),
            PhaseKind::Code,
            false,
            now,
        );
        let text = status.summary.unwrap_or_default();
        assert!(text.contains(&format!("{seats} ahead")), "{text}");
        for project in running {
            assert!(text.contains(&line(project)), "{text}");
        }
    }
}

// --------------------------------------------------------------- phase status

#[test]
fn status_queue_visibility_follows_phase_and_repo_rules() {
    let now = Utc::now();
    let this_repo = Path::new("C:/repos/phase");

    let other_compute = Snapshot {
        compute: busy_lane(
            Some(entry(
                "Zephium",
                "C:/repos/Zephium",
                Target::Test,
                now - TimeDelta::seconds(90),
                Some(300_000),
            )),
            Vec::new(),
        ),
        live: LaneSnapshot::default(),
    };

    // LIVE_TEST needs the screen, not Compute, and says that it lacks it.
    let q = status_cmd::queue_status_from_snapshot(
        &other_compute,
        this_repo,
        PhaseKind::LiveTest,
        false,
        now,
    );
    assert_eq!(q.summary, Some(format!("{NO_SCREEN}{NO_SCREEN_ADVICE}")));

    // Another project holds Compute: shown in TEST and BUILD only.
    for (phase, expected_relevant) in [
        (PhaseKind::Off, false),
        (PhaseKind::Code, false),
        (PhaseKind::Test, true),
        (PhaseKind::Build, true),
        (PhaseKind::Done, false),
    ] {
        let q =
            status_cmd::queue_status_from_snapshot(&other_compute, this_repo, phase, false, now);
        assert_eq!(q.relevant, expected_relevant, "compute busy in {phase}");
        assert_eq!(q.summary.is_some(), expected_relevant);
        if expected_relevant {
            assert_eq!(q.needed_lane, Some(Lane::Compute));
            let text = q.summary.unwrap();
            assert!(
                text.contains(
                    "compute lane held by Zephium (test, running 1 min 30 s, usually 5 min)"
                ),
                "{text}"
            );
        }
    }

    let other_live = Snapshot {
        compute: LaneSnapshot::default(),
        live: busy_lane(
            Some(entry(
                "Zephium",
                "C:/repos/Zephium",
                Target::LiveCheck,
                now - TimeDelta::seconds(20),
                None,
            )),
            Vec::new(),
        ),
    };

    // Another project holds Live: shown in LIVE_TEST only.
    for (phase, expected_relevant) in [
        (PhaseKind::Off, false),
        (PhaseKind::Code, false),
        (PhaseKind::Test, false),
        (PhaseKind::Build, false),
        (PhaseKind::LiveTest, true),
        (PhaseKind::Done, false),
    ] {
        let q = status_cmd::queue_status_from_snapshot(&other_live, this_repo, phase, false, now);
        assert_eq!(q.relevant, expected_relevant, "live busy in {phase}");
        assert!(!q.has_screen);
        assert_eq!(q.summary.is_some(), expected_relevant);
        if expected_relevant {
            assert_eq!(q.needed_lane, Some(Lane::Live));
            let text = q.summary.unwrap();
            assert!(
                text.contains(", Zephium (live-check, running 20 s) has it; do not test by hand"),
                "{text}"
            );
        }
    }

    // Both lanes free: never shown in any phase.
    let free = Snapshot::default();
    for phase in [
        PhaseKind::Off,
        PhaseKind::Code,
        PhaseKind::Test,
        PhaseKind::Build,
        PhaseKind::LiveTest,
        PhaseKind::Done,
    ] {
        let q = status_cmd::queue_status_from_snapshot(&free, this_repo, phase, false, now);
        // LIVE_TEST without the screen says so even when nobody has it.
        let expected = phase == PhaseKind::LiveTest;
        assert_eq!(q.relevant, expected, "free queue in {phase}");
        assert_eq!(q.summary.is_some(), expected);
    }
}

#[test]
fn status_queue_shows_when_this_repo_runs_or_waits_in_any_phase() {
    let now = Utc::now();
    let this_repo = Path::new("C:/repos/phase");

    // This repo is running on Compute (even while phase is CODE).
    let running_self = Snapshot {
        compute: busy_lane(
            Some(entry(
                "phase",
                "C:/repos/phase",
                Target::Baseline,
                now - TimeDelta::seconds(40),
                Some(120_000),
            )),
            Vec::new(),
        ),
        live: LaneSnapshot::default(),
    };
    let q = status_cmd::queue_status_from_snapshot(
        &running_self,
        this_repo,
        PhaseKind::Code,
        false,
        now,
    );
    assert!(q.relevant);
    assert_eq!(
        q.summary.as_deref(),
        Some("running baseline on compute lane (40 s, usually 2 min)")
    );

    // This repo is waiting on Compute behind another project and one earlier waiter.
    let waiting_self = Snapshot {
        compute: busy_lane(
            Some(entry(
                "Zephium",
                "C:/repos/Zephium",
                Target::Test,
                now - TimeDelta::seconds(180),
                Some(360_000),
            )),
            vec![
                entry(
                    "todo",
                    "C:/repos/todo",
                    Target::Build,
                    now - TimeDelta::seconds(50),
                    None,
                ),
                entry(
                    "phase",
                    "C:/repos/phase",
                    Target::Test,
                    now - TimeDelta::seconds(12),
                    None,
                ),
            ],
        ),
        live: LaneSnapshot::default(),
    };
    let q = status_cmd::queue_status_from_snapshot(
        &waiting_self,
        this_repo,
        PhaseKind::Code,
        false,
        now,
    );
    assert!(q.relevant);
    assert_eq!(
        q.summary.as_deref(),
        Some(
            "waiting for test on compute lane (12 s; 2 ahead, held by Zephium (test, running 3 min, usually 6 min))"
        )
    );
}

#[test]
fn status_render_human_and_json_include_queue_correctly() -> TestResult {
    let (_dir, repo) = temp_repo()?;
    let store = StateStore::from_repo(&repo);
    let journal = JournalEntry::new("test", "setup", json!({ "phase": PhaseKind::Test }));
    store.mutate_locked_with_journal(journal, |state| {
        state.phase = PhaseKind::Test;
        Ok(())
    })?;

    let report = status_cmd::run_in(&repo, &EmptyTodo)?;
    // JSON always includes data.queue with compute and live lanes.
    assert!(report.data.get("queue").is_some(), "{}", report.data);
    assert!(report.data["queue"]["compute"].is_object());
    assert!(report.data["queue"]["live"].is_object());
    assert_eq!(report.data["queue"]["needed_lane"], "compute");

    // Verify render_human omits Queue: when irrelevant and prints Queue: when relevant.
    let mut data: StatusData = status_cmd::collect(&repo, &EmptyTodo)?;
    let now = Utc::now();
    data.queue = status_cmd::queue_status_from_snapshot(
        &Snapshot::default(),
        repo.root(),
        PhaseKind::Test,
        false,
        now,
    );
    let human_free = status_cmd::render_human(&data);
    assert!(
        !human_free.lines().any(|l| l.starts_with("Queue:")),
        "{human_free}"
    );

    let busy_snap = Snapshot {
        compute: busy_lane(
            Some(entry(
                "Zephium",
                "C:/repos/Zephium",
                Target::Test,
                now - TimeDelta::seconds(30),
                None,
            )),
            Vec::new(),
        ),
        live: LaneSnapshot::default(),
    };
    data.queue = status_cmd::queue_status_from_snapshot(
        &busy_snap,
        repo.root(),
        PhaseKind::Test,
        false,
        now,
    );
    let human_busy = status_cmd::render_human(&data);
    assert!(
        human_busy
            .lines()
            .any(|l| l == "Queue: compute lane held by Zephium (test, running 30 s)"),
        "{human_busy}"
    );

    let _unused: QueueData = data.queue.lanes;
    Ok(())
}

// ----------------------------------------------------------------- the screen

fn claimed_snapshot(now: DateTime<Utc>, check: bool, waiters: bool) -> Snapshot {
    let claim = entry(
        "Zephium",
        "C:/repos/Zephium",
        Target::LiveTest,
        now - TimeDelta::seconds(12 * 60),
        None,
    );
    let holder = check.then(|| {
        entry(
            "Zephium",
            "C:/repos/Zephium",
            Target::LiveCheck,
            now - TimeDelta::seconds(40),
            None,
        )
    });
    let waiting = if waiters {
        vec![entry(
            "phase",
            "C:/repos/phase",
            Target::LiveTest,
            now - TimeDelta::seconds(15),
            None,
        )]
    } else {
        Vec::new()
    };
    Snapshot {
        compute: LaneSnapshot::default(),
        live: LaneSnapshot {
            claim: Some(claim),
            ..busy_lane(holder, waiting)
        },
    }
}

#[test]
fn queue_names_the_project_that_has_the_screen() -> TestResult {
    let now = Utc::now();
    let cases = [
        (false, false, "Live: Zephium (live-test, running 12 min)"),
        (
            true,
            false,
            "Live: Zephium (live-test, running 12 min; live-check running 40 s)",
        ),
        (
            true,
            true,
            "Live: Zephium (live-test, running 12 min; live-check running 40 s)\n  1. phase (live-test, waiting 15 s)\n  The owner can free the screen with: phase queue free-screen",
        ),
    ];
    for (check, waiters, live) in cases {
        let report = queue_cmd::run_with_snapshot(&claimed_snapshot(now, check, waiters), now)?;
        assert_eq!(report.human, format!("Compute: free\n{live}"));
        assert_eq!(report.data["live"]["claim"]["project"], "Zephium");
        assert_eq!(report.data["live"]["claim"]["target"], "live-test");
    }
    Ok(())
}

#[test]
fn status_says_who_has_the_screen() {
    let now = Utc::now();
    let other = Path::new("C:/repos/phase");
    let owner = Path::new("C:/repos/Zephium");
    let summary = |snapshot: &Snapshot, root: &Path, phase, build_passed| {
        status_cmd::queue_status_from_snapshot(snapshot, root, phase, build_passed, now).summary
    };

    let claim = claimed_snapshot(now, false, false);
    assert_eq!(
        summary(&claim, owner, PhaseKind::LiveTest, false).as_deref(),
        Some("this repository has the screen for 12 min")
    );
    assert_eq!(
        summary(
            &claimed_snapshot(now, true, false),
            owner,
            PhaseKind::LiveTest,
            false
        )
        .as_deref(),
        Some("this repository has the screen for 12 min, running live-check (40 s)")
    );
    assert_eq!(
        summary(&claim, other, PhaseKind::Build, true).as_deref(),
        Some("screen held by Zephium (for 12 min); the next phase advance would wait")
    );
    assert_eq!(summary(&claim, other, PhaseKind::Build, false), None);
    assert_eq!(summary(&claim, other, PhaseKind::Code, true), None);
    assert_eq!(
        summary(
            &claimed_snapshot(now, false, true),
            other,
            PhaseKind::Build,
            true
        )
        .as_deref(),
        Some(
            "waiting for live-test on live lane (15 s; 1 ahead, screen held by Zephium (for 12 min))"
        )
    );
}

const NO_SCREEN: &str = "this repository does not have the screen";
const NO_SCREEN_ADVICE: &str =
    "; do not test by hand; phase run live-check takes the screen when it is free";

#[test]
fn status_says_when_live_test_has_no_screen() {
    let now = Utc::now();
    let this_repo = Path::new("C:/repos/phase");
    let status = |snapshot: &Snapshot, root: &Path| {
        status_cmd::queue_status_from_snapshot(snapshot, root, PhaseKind::LiveTest, false, now)
    };

    // The claim is gone and nobody else has the screen.
    let q = status(&Snapshot::default(), this_repo);
    assert!(!q.has_screen);
    assert_eq!(q.summary, Some(format!("{NO_SCREEN}{NO_SCREEN_ADVICE}")));

    // Another project has it, as after `phase set live-test --force`.
    let claim = claimed_snapshot(now, false, false);
    let q = status(&claim, this_repo);
    assert!(!q.has_screen);
    assert_eq!(
        q.summary,
        Some(format!(
            "{NO_SCREEN}, Zephium (for 12 min) has it{NO_SCREEN_ADVICE}"
        ))
    );

    let q = status(&claim, Path::new("C:/repos/Zephium"));
    assert!(q.has_screen);
    assert_eq!(
        q.summary.as_deref(),
        Some("this repository has the screen for 12 min")
    );

    // Waiting in the Live lane has its own text.
    let q = status(&claimed_snapshot(now, false, true), this_repo);
    assert!(!q.has_screen);
    let text = q.summary.unwrap();
    assert!(text.starts_with("waiting for live-test"), "{text}");
    assert!(!text.contains(NO_SCREEN), "{text}");
}

#[test]
fn free_screen_without_a_claim_changes_nothing() -> TestResult {
    let queue_dir = TempDir::new()?;
    let report = queue_cmd::free_screen(&Queue::at(queue_dir.path()))?;
    assert_eq!(report.human, "The screen is free; nothing changed.");
    assert_eq!(report.data["freed"], Value::Null);
    Ok(())
}

#[test]
fn free_screen_removes_the_claim_and_says_whose_it_was() -> TestResult {
    let (_dir, repo) = temp_repo()?;
    let store = StateStore::from_repo(&repo);
    let journal = JournalEntry::new("test", "setup", json!({ "phase": PhaseKind::LiveTest }));
    store.mutate_locked_with_journal(journal, |state| {
        state.phase = PhaseKind::LiveTest;
        state.cycle_id = Some("cycle-1".to_owned());
        Ok(())
    })?;
    let queue_dir = TempDir::new()?;
    let queue = Queue::at(queue_dir.path());
    let guard = queue.acquire(
        &Request {
            target: Target::LiveTest,
            repo_root: repo.root().to_path_buf(),
            expected_ms: None,
            alone: false,
            expected_peak_bytes: None,
        },
        false,
        |_| {},
    )?;
    assert!(guard.claim_screen(repo.common_dir(), "cycle-1")?);
    drop(guard);

    let report = queue_cmd::free_screen(&queue)?;
    assert!(
        report
            .human
            .starts_with("Freed the screen that my-app had for "),
        "{}",
        report.human
    );
    assert!(report.human.contains("my-app stays in LIVE_TEST"));
    assert_eq!(report.data["freed"]["project"], "my-app");
    assert!(queue.snapshot().live.claim.is_none());
    Ok(())
}
