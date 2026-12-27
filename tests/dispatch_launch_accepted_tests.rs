//! Integration tests for `phase dispatch` and `phase model` (T-042; DEC-016,

#[path = "support/dispatch_1.rs"]
mod support1;
#[path = "support/dispatch_2.rs"]
mod support2;

use phase::cli::{DispatchArgs, Runner as CliRunner};
use phase::cmd::dispatch::{Dispatch, run_in};
use phase::git::{Repo, normalize_path};
use std::path::{Path, PathBuf};
use support1::*;

/// The repository path a launch passes after `--repo path:`, unquoted and in
/// canonical form, or `None` when the launch passes no `--repo path:`.
fn launch_repo_path(call: &str) -> Option<PathBuf> {
    let rest = call.split_once("--repo path:")?.1;
    let value = rest.split(" --").next()?.trim().trim_matches('"');
    Some(normalize_path(Path::new(value)))
}

// ---------------------------------------------------------------------------
// Launch arguments per level
// ---------------------------------------------------------------------------

#[test]
fn launch_arguments_follow_the_lists_for_every_level_and_runner() {
    let cases: [(u8, CliRunner, &str, &str, Option<&str>); 7] = [
        (
            1,
            CliRunner::Claude,
            "claude",
            "claude-haiku-5-5",
            Some("high"),
        ),
        (
            2,
            CliRunner::Claude,
            "claude",
            "claude-sonnet-5-6",
            Some("high"),
        ),
        (
            2,
            CliRunner::Antigravity,
            "antigravity",
            "gemini-4-neon",
            Some("low"),
        ),
        (
            3,
            CliRunner::Claude,
            "claude",
            "claude-opus-5-6",
            Some("high"),
        ),
        (
            3,
            CliRunner::Antigravity,
            "antigravity",
            "gemini-4-neon",
            Some("medium"),
        ),
        (
            4,
            CliRunner::Claude,
            "claude",
            "claude-fable-5-2",
            Some("max"),
        ),
        (
            4,
            CliRunner::Antigravity,
            "antigravity",
            "gemini-4-neon-xhigh",
            None,
        ),
    ];
    for (level, runner, agent, model_id, effort) in cases {
        let fx = Fixture::new();
        let orca = FakeOrca::new();
        let todo = FakeTodo::with(&[task("T-007", "open", Some(level))]);
        fx.start(&todo, &[]);

        let report = dispatch(&fx, &todo, &orca, "T-007", Some(runner)).unwrap();

        let launches = orca.launches();
        assert_eq!(launches.len(), 1, "level {level} {agent}: {launches:?}");
        let call = &launches[0];
        assert!(
            call.starts_with("orchestration worker-start"),
            "level {level} {agent}: {call}"
        );
        match effort {
            Some(effort) => {
                assert!(
                    call.contains(&format!(
                        "--agent {agent} --model {model_id} --effort {effort}"
                    )),
                    "level {level} {agent}: {call}"
                );
                assert_eq!(report.data["record"]["effort"], effort);
            }
            None => {
                assert!(
                    call.contains(&format!("--agent {agent} --model {model_id} --spec-file")),
                    "level {level} {agent}: {call}"
                );
                assert!(!call.contains("--effort"), "level {level} {agent}: {call}");
                assert_eq!(report.data["record"]["effort"], "default");
                assert!(
                    report
                        .human
                        .contains(&format!("{model_id} (model default effort)")),
                    "{}",
                    report.human
                );
            }
        }
        assert!(call.contains("--spec-file "), "{call}");
        assert!(call.contains("T-007.md"), "{call}");
        assert!(call.contains("T-007: Task T-007"), "{call}");
        assert!(call.contains("--worktree new-child"), "{call}");
        assert_eq!(
            launch_repo_path(call),
            Some(normalize_path(&fx.root)),
            "{call}"
        );
        assert!(call.contains("--name t-007"), "{call}");
        assert!(call.trim_end().ends_with("--json"), "{call}");

        assert_eq!(report.data["record"]["runner"], agent);
        assert_eq!(report.data["record"]["model"], model_id);
        assert_eq!(report.data["record"]["level"], level);
    }
}

#[test]
fn orca_installed_is_checked_before_the_launch() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);

    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    let calls = orca.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls[0].starts_with("agent installed"), "{calls:?}");
    assert!(
        calls[1].starts_with("orchestration worker-start"),
        "{calls:?}"
    );
}

#[test]
fn a_custom_launch_template_from_the_accepted_config_is_used() {
    let config = format!(
        "{}\n[runners.claude]\nlaunch = \"orca orchestration worker-start --agent {{runner}} --model {{model}} --effort {{effort}} --spec-file {{brief}} --name custom-{{id_lower}}\"\n",
        default_phase_toml()
    );
    let fx = Fixture::with_config(&config);
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);

    let report = dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    let launches = orca.launches();
    assert_eq!(launches.len(), 1, "{launches:?}");
    assert!(launches[0].contains("--name custom-t-001"), "{launches:?}");
    assert!(!launches[0].contains("new-child"), "{launches:?}");
    assert!(
        report.data["launch"]
            .as_str()
            .unwrap()
            .contains("--name custom-t-001")
    );
}

#[test]
fn dispatch_from_a_linked_worktree_starts_the_worker_in_the_main_checkout() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    let worktree = add_worktree(&fx, "t-001-wt", "t-001");

    let args = DispatchArgs {
        id: "T-001".to_string(),
        runner: None,
        again: false,
    };
    run_in(
        &Dispatch::Dispatch(&args),
        &Repo::discover(&worktree).unwrap(),
        &todo,
        &orca.options(),
    )
    .unwrap();

    let launches = orca.launches();
    assert_eq!(launches.len(), 1, "{launches:?}");
    assert_eq!(
        launch_repo_path(&launches[0]),
        Some(normalize_path(&fx.root)),
        "{launches:?}"
    );
}
