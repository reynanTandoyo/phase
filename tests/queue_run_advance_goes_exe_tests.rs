//! Tests of the heavy commands in the machine-wide queue (DEC-074), with the

#[path = "support/queue_run_1.rs"]
mod support1;
#[path = "support/queue_run_2.rs"]
mod support2;

use phase::error::{EXIT_LOCK_BUSY, EXIT_REFUSED};
use phase::integrity;
use phase::queue::Queue;
use phase::state::PhaseKind;
use serde_json::Value;

use std::thread;
use std::time::Duration;
use support1::*;
use support2::*;
use tempfile::TempDir;

#[test]
fn tests_of_two_repositories_do_not_overlap() {
    let queue = TempDir::new().unwrap();
    let first = Project::new(PhaseKind::Test);
    let second = Project::new(PhaseKind::Test);
    // The CPU use is not known yet, so the second run has to wait.
    std::fs::remove_file(second.free_pc()).unwrap();

    let first_run = first.spawn(queue.path(), &["run", "test"]);
    first.wait_for_start();
    let second_run = second.spawn(queue.path(), &["run", "test"]);
    wait_for_queue(queue.path(), "the second run", |s| {
        s.compute.waiting.len() == 1
    });
    // Longer than one poll of the queue, so the waiter has reported its wait.
    thread::sleep(Duration::from_millis(500));
    assert!(!second.has("start"));

    second.release();
    first.release();
    let first_text = first_run.succeed();
    let second_text = second_run.succeed();
    assert!(!first_text.contains("Waiting for"), "{first_text}");
    assert!(
        second_text.contains("Waiting for project (test, running "),
        "{second_text}"
    );
    assert!(second_text.contains("; 1 ahead of you."), "{second_text}");
    assert!(second_text.contains("Your turn after "), "{second_text}");

    assert_eq!(first.last_details("run_test")["waited_ms"], 0);
    let waited = second.last_details("run_test")["waited_ms"].as_u64();
    assert!(waited >= Some(400), "{waited:?}");
}

#[test]
fn a_live_check_runs_beside_a_test_at_normal_priority() {
    let queue = TempDir::new().unwrap();
    let tested = Project::new(PhaseKind::Test);
    let checked = Project::new(PhaseKind::LiveTest);

    let test_run = tested.spawn(queue.path(), &["run", "test"]);
    tested.wait_for_start();
    checked.release();
    checked
        .spawn(queue.path(), &["run", "live-check"])
        .succeed();
    checked.assert_live_check_passed();
    assert!(checked.has("end"));
    assert!(!tested.has("end"));
    assert_eq!(checked.last_details("run_live_check")["waited_ms"], 0);

    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{
            BELOW_NORMAL_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS,
        };
        assert_eq!(tested.priority(), BELOW_NORMAL_PRIORITY_CLASS);
        assert_eq!(checked.priority(), NORMAL_PRIORITY_CLASS);
    }
    tested.release();
    test_run.succeed();
}

#[test]
fn two_live_checks_do_not_overlap() {
    let queue = TempDir::new().unwrap();
    let first = Project::new(PhaseKind::LiveTest);
    let second = Project::new(PhaseKind::LiveTest);

    let first_run = first.spawn(queue.path(), &["run", "live-check"]);
    first.wait_for_start();
    let second_run = second.spawn_live(queue.path(), &["run", "live-check"]);
    second_run.wait_for_stdout("the free-screen hint", |line| line == FREE_SCREEN_HINT);
    assert!(!second.has("start"));

    // First's live check finishes, yet its screen claim stays until LIVE_TEST ends.
    second.release();
    first.release();
    first_run.succeed();
    first.assert_live_check_passed();
    assert!(Queue::at(queue.path()).snapshot().live.claim.is_some());
    assert!(!second.has("start"));

    first.set_phase(PhaseKind::Done);
    let (second_text, _) = second_run.succeed();
    second.assert_live_check_passed();
    assert!(
        second_text.contains("Waiting for project (live-test, running "),
        "{second_text}"
    );
    assert_eq!(
        second_text.matches(FREE_SCREEN_HINT).count(),
        1,
        "{second_text}"
    );
    assert!(second_text.contains("Your turn after "), "{second_text}");
}

#[test]
fn a_test_cmd_that_calls_phase_does_not_wait_for_itself() {
    let queue = TempDir::new().unwrap();
    let cmd = format!("\"{}\" test-changed", env!("CARGO_BIN_EXE_phase"));
    let project = Project::with_cmd(PhaseKind::Test, &cmd);
    let text = project.spawn(queue.path(), &["run", "test"]).succeed();
    assert!(text.contains("No test units found."), "{text}");
    assert!(!text.contains("Waiting for"), "{text}");
}

#[test]
fn no_wait_exits_with_3_when_the_lane_is_taken() {
    let queue = TempDir::new().unwrap();
    let tested = Project::new(PhaseKind::Test);
    let checked = Project::new(PhaseKind::LiveTest);
    let test_run = tested.spawn(queue.path(), &["run", "test"]);
    let live_run = checked.spawn(queue.path(), &["run", "live-check"]);
    tested.wait_for_start();
    checked.wait_for_start();

    for (phase, args) in [
        (PhaseKind::Test, &["run", "test", "--no-wait"][..]),
        (PhaseKind::Build, &["run", "build", "--no-wait"]),
        (PhaseKind::Code, &["baseline", "--no-wait"]),
        (PhaseKind::Test, &["test-changed", "--all", "--no-wait"]),
        (PhaseKind::LiveTest, &["run", "live-check", "--no-wait"]),
        (PhaseKind::Build, &["advance", "--no-wait"]),
        (PhaseKind::Done, &["run", "test", "--no-wait"]),
        (PhaseKind::Off, &["run", "build", "--no-wait"]),
        (PhaseKind::Done, &["run", "live-check", "--no-wait"]),
    ] {
        let late = Project::new(phase);
        std::fs::remove_file(late.free_pc()).unwrap();
        let text = late.spawn(queue.path(), args).fail_with(EXIT_LOCK_BUSY);
        assert!(text.contains("is taken by project"), "{args:?}: {text}");
        assert!(!late.has("start"), "{args:?}");
        assert_eq!(late.phase(), phase, "{args:?}");
    }

    // A dry run starts no test, so it does not queue.
    Project::new(PhaseKind::Test)
        .spawn(queue.path(), &["test-changed", "--dry-run"])
        .succeed();

    tested.release();
    checked.release();
    test_run.succeed();
    live_run.succeed();
    checked.assert_live_check_passed();
}

#[test]
fn a_refused_run_never_waits_and_a_phase_changed_during_the_wait_is_refused() {
    let queue = TempDir::new().unwrap();
    let first = Project::new(PhaseKind::Test);
    let second = Project::new(PhaseKind::Test);
    let first_run = first.spawn(queue.path(), &["run", "test"]);
    first.wait_for_start();

    let text = second
        .spawn(queue.path(), &["run", "build"])
        .fail_with(EXIT_REFUSED);
    assert!(text.contains("in phase TEST"), "{text}");
    assert!(!text.contains("Waiting for"), "{text}");

    let second_run = second.spawn(queue.path(), &["run", "test"]);
    wait_for_queue(queue.path(), "the second run", |s| {
        s.compute.waiting.len() == 1
    });
    // This also shows that the waiter does not hold the state lock.
    second.set_phase(PhaseKind::Code);
    first.release();
    first_run.succeed();
    let text = second_run.fail_with(EXIT_REFUSED);
    assert!(text.contains("in phase CODE"), "{text}");
    assert!(!second.has("start"));
}

#[test]
fn advance_waits_for_screen_while_own_live_check_and_third_project_run_and_goes_on_after_done() {
    let queue = TempDir::new().unwrap();
    let alpha = Project::named("alpha", PhaseKind::Build);
    let beta = Project::named("beta", PhaseKind::Build);
    let gamma = Project::named("gamma", PhaseKind::Test);
    let delta = Project::named("delta", PhaseKind::Build);
    beta.set_max_task_id(3);

    // Alpha takes the screen when advancing BUILD -> LIVE_TEST.
    let alpha_adv = alpha.spawn(queue.path(), &["advance"]).succeed();
    assert!(!alpha_adv.contains("Waiting for"), "{alpha_adv}");
    assert_eq!(alpha.phase(), PhaseKind::LiveTest);
    assert_eq!(alpha.last_details("advance")["waited_ms"], 0);
    assert_eq!(
        Queue::at(queue.path())
            .snapshot()
            .live
            .claim
            .unwrap()
            .project,
        "alpha"
    );

    // Beta waits in BUILD and prints the Waiting line plus the owner hint once.
    let beta_adv = beta.spawn_live(queue.path(), &["advance"]);
    beta_adv.wait_for_stdout("beta free-screen hint", |line| line == FREE_SCREEN_HINT);
    assert_eq!(beta.phase(), PhaseKind::Build);
    assert_eq!(Queue::at(queue.path()).snapshot().live.waiting.len(), 1);

    // A task added while beta waits must be captured after the wait.
    beta.set_max_task_id(9);

    // Alpha's own live check runs immediately while beta waits in line.
    let alpha_live = alpha.spawn(queue.path(), &["run", "live-check"]);
    alpha.wait_for_start();
    alpha.release();
    let alpha_live_out = alpha_live.succeed();
    assert!(!alpha_live_out.contains("Waiting for"), "{alpha_live_out}");
    alpha.assert_live_check_passed();
    assert_eq!(alpha.last_details("run_live_check")["waited_ms"], 0);

    // Between alpha's live check and its end, beta still waits in BUILD.
    let snapshot = Queue::at(queue.path()).snapshot();
    assert_eq!(snapshot.live.holder, None);
    assert_eq!(snapshot.live.claim.unwrap().project, "alpha");
    assert_eq!(snapshot.live.waiting.len(), 1);
    assert_eq!(beta.phase(), PhaseKind::Build);

    // Meanwhile, a test and a build of other projects run freely on the Compute lane.
    gamma.release();
    let gamma_out = gamma.spawn(queue.path(), &["run", "test"]).succeed();
    assert!(!gamma_out.contains("Waiting for"), "{gamma_out}");
    assert_eq!(gamma.last_details("run_test")["waited_ms"], 0);

    delta.release();
    let delta_out = delta.spawn(queue.path(), &["run", "build"]).succeed();
    assert!(!delta_out.contains("Waiting for"), "{delta_out}");
    assert_eq!(delta.last_details("run_build")["waited_ms"], 0);

    // Still between alpha's live check and DONE: beta has not advanced yet.
    assert_eq!(beta.phase(), PhaseKind::Build);
    assert_eq!(Queue::at(queue.path()).snapshot().live.waiting.len(), 1);

    // Alpha reaches DONE: its claim ends and beta advances by itself.
    let alpha_done = alpha.spawn(queue.path(), &["advance"]).succeed();
    assert!(!alpha_done.contains("Waiting for"), "{alpha_done}");
    assert_eq!(alpha.phase(), PhaseKind::Done);
    assert_eq!(alpha.last_details("advance")["waited_ms"], 0);

    let (beta_out, _) = beta_adv.succeed();
    assert!(
        beta_out.contains("Waiting for alpha (live-test, running "),
        "{beta_out}"
    );
    assert!(beta_out.contains("; 1 ahead of you."), "{beta_out}");
    assert_eq!(beta_out.matches(FREE_SCREEN_HINT).count(), 1, "{beta_out}");
    assert!(beta_out.contains("Your turn after "), "{beta_out}");
    assert_eq!(beta.phase(), PhaseKind::LiveTest);
    assert_eq!(beta.state().live_start_max_task_id, Some(9));
    let waited = beta.last_details("advance")["waited_ms"].as_u64();
    assert!(waited > Some(0), "{waited:?}");
    assert_eq!(
        Queue::at(queue.path())
            .snapshot()
            .live
            .claim
            .unwrap()
            .project,
        "beta"
    );
}

#[test]
fn second_advance_goes_on_after_phase_back_and_json_waits_on_stderr() {
    let queue = TempDir::new().unwrap();
    let alpha = Project::named("alpha", PhaseKind::Build);
    let beta = Project::named("beta", PhaseKind::Build);

    alpha.spawn(queue.path(), &["advance"]).succeed();
    assert_eq!(alpha.phase(), PhaseKind::LiveTest);

    let beta_adv = beta.spawn_live(queue.path(), &["advance", "--json"]);
    beta_adv.wait_for_stderr("beta free-screen hint", |line| line == FREE_SCREEN_HINT);
    assert_eq!(beta.phase(), PhaseKind::Build);

    alpha
        .spawn(queue.path(), &["back", "--reason", "bug in live test"])
        .succeed();
    assert_eq!(alpha.phase(), PhaseKind::Code);

    let (stdout, stderr) = beta_adv.succeed();
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    let body: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(body["ok"], true);
    assert_eq!(body["data"]["from"], "BUILD");
    assert_eq!(body["data"]["to"], "LIVE_TEST");
    assert!(body["data"]["waited_ms"].as_u64() > Some(0), "{body}");
    assert!(
        stderr.contains("Waiting for alpha (live-test, running "),
        "{stderr}"
    );
    assert_eq!(stderr.matches(FREE_SCREEN_HINT).count(), 1, "{stderr}");
    assert!(stderr.contains("Your turn after "), "{stderr}");
    assert_eq!(beta.phase(), PhaseKind::LiveTest);
    assert_eq!(
        Queue::at(queue.path())
            .snapshot()
            .live
            .claim
            .unwrap()
            .project,
        "beta"
    );
}

#[test]
fn advance_no_wait_other_transitions_refusals_and_killed_waiter() {
    let queue = TempDir::new().unwrap();
    let alpha = Project::named("alpha", PhaseKind::Build);
    let beta = Project::named("beta", PhaseKind::Build);
    let other = Project::named("other", PhaseKind::Code);
    let refused = Project::named("refused", PhaseKind::Build);
    refused.clear_build_stamp();

    alpha.spawn(queue.path(), &["advance"]).succeed();
    assert_eq!(alpha.phase(), PhaseKind::LiveTest);

    // --no-wait exits 3 at once when alpha holds the screen (even with no live-check running).
    let text = beta
        .spawn(queue.path(), &["advance", "--no-wait"])
        .fail_with(EXIT_LOCK_BUSY);
    assert!(text.contains("is taken by alpha (live-test"), "{text}");
    assert_eq!(beta.phase(), PhaseKind::Build);
    assert!(
        beta.store()
            .read_journal()
            .unwrap()
            .iter()
            .all(|entry| entry.action != "advance")
    );

    // Refused BUILD -> LIVE_TEST never waits.
    let refused_text = refused
        .spawn(queue.path(), &["advance"])
        .fail_with(EXIT_REFUSED);
    assert!(!refused_text.contains("Waiting for"), "{refused_text}");
    assert_eq!(refused.phase(), PhaseKind::Build);

    // CODE -> TEST and TEST -> BUILD never wait even while alpha has the screen.
    let code_to_test = other.spawn(queue.path(), &["advance"]).succeed();
    assert!(!code_to_test.contains("Waiting for"), "{code_to_test}");
    assert_eq!(other.phase(), PhaseKind::Test);
    let test_to_build = other.spawn(queue.path(), &["advance"]).succeed();
    assert!(!test_to_build.contains("Waiting for"), "{test_to_build}");
    assert_eq!(other.phase(), PhaseKind::Build);

    // Killing a waiting advance leaves BUILD unchanged and removes it from the line.
    let killed_waiter = beta.spawn_live(queue.path(), &["advance"]);
    killed_waiter.wait_for_stdout("beta waiting", |line| line.contains("Waiting for alpha"));
    killed_waiter.kill();
    wait_for_queue(queue.path(), "killed waiter to vanish", |s| {
        s.live.waiting.is_empty()
    });
    assert_eq!(beta.phase(), PhaseKind::Build);
    integrity::verify(&beta.store()).unwrap();
    assert_eq!(
        Queue::at(queue.path())
            .snapshot()
            .live
            .claim
            .unwrap()
            .project,
        "alpha"
    );

    // Changing state while waiting (proves state lock is not held) makes the
    // waiter refuse after its turn arrives without claiming the screen.
    let changed_waiter = beta.spawn_live(queue.path(), &["advance"]);
    changed_waiter.wait_for_stdout("beta waiting again", |line| {
        line.contains("Waiting for alpha")
    });
    beta.spawn(queue.path(), &["back", "--reason", "not ready"])
        .succeed();
    assert_eq!(beta.phase(), PhaseKind::Code);

    // A stale build stamp introduced during the wait also refuses after the wait.
    let stale_waiter = other.spawn_live(queue.path(), &["advance"]);
    stale_waiter.wait_for_stdout("other waiting", |line| line.contains("Waiting for alpha"));
    other.commit_change("changed.txt", "dirty\n", "invalidate build stamp");

    alpha
        .spawn(queue.path(), &["back", "--reason", "release screen"])
        .succeed();

    let (_, changed_err) = changed_waiter.fail_with(EXIT_REFUSED);
    assert!(
        changed_err.contains("changed while waiting"),
        "{changed_err}"
    );
    assert_eq!(beta.phase(), PhaseKind::Code);

    let (_, stale_err) = stale_waiter.fail_with(EXIT_REFUSED);
    assert!(stale_err.contains("stale"), "{stale_err}");
    assert_eq!(other.phase(), PhaseKind::Build);

    assert_eq!(Queue::at(queue.path()).snapshot().live.claim, None);
}
