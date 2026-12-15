//! `phase help [topic]`: prints the embedded orchestrator and worker playbooks
//! or lists available topics and commands (DEC-015).

use serde_json::json;

use crate::cli::HelpArgs;
use crate::cmd::{Ctx, Report};
use crate::error::PhaseError;

/// Embedded orchestrator playbook (`src/assets/orchestrator.md`).
pub const ORCHESTRATOR_PLAYBOOK: &str = include_str!("../assets/orchestrator.md");

/// Embedded worker playbook (`src/assets/worker.md`).
pub const WORKER_PLAYBOOK: &str = include_str!("../assets/worker.md");

const TOPICS: &[(&str, &str)] = &[
    (
        "orchestrator",
        "Delivery cycle, command loop, dispatch/levels, defer, and owner-only commands",
    ),
    (
        "worker",
        "Rules per phase, claiming/finishing dispatched tasks, and protected files",
    ),
];

const COMMANDS: &[(&str, &str)] = &[
    ("init", "Create a phase.toml for this repository"),
    (
        "status",
        "Show the phase, stamps, gate blockers, and in-scope tasks",
    ),
    ("start", "Start a delivery cycle and freeze its scope"),
    (
        "run",
        "Run the configured test, build, or live-check command",
    ),
    ("advance", "Move to the next phase when its gates pass"),
    ("back", "Return to CODE and clear the stamps"),
    (
        "defer",
        "Move a blocked in-scope task out of the active cycle",
    ),
    (
        "dispatch",
        "Start a task worker with the model and effort its level requires",
    ),
    ("model", "Print the model and effort for a task"),
    ("set", "Force the phase (owner only)"),
    ("off", "Pause enforcement (owner only)"),
    ("repair", "Repair the state and journal (owner only)"),
    ("config", "Accept or compare phase.toml changes"),
    ("guard", "Hook entry point: allow or deny a tool call"),
    ("hooks", "Install, remove, or check the agent hooks"),
    ("skill", "Install or remove the phase skill"),
    ("agents", "Install or check the phase block in AGENTS.md"),
    ("log", "Show the audit journal"),
    ("help", "Print a playbook (`orchestrator` or `worker`)"),
    ("completions", "Print a shell completion script"),
    ("version", "Print the phase version"),
];

/// Runs `phase help [topic]`.
pub fn run(args: &HelpArgs, _ctx: &Ctx) -> Result<Report, PhaseError> {
    match args.topic.as_deref() {
        None => Ok(overview_report()),
        Some(raw) => match raw.trim().to_ascii_lowercase().as_str() {
            "orchestrator" => Ok(Report::new(
                "help",
                json!({
                    "topic": "orchestrator",
                    "content": ORCHESTRATOR_PLAYBOOK,
                }),
                ORCHESTRATOR_PLAYBOOK,
            )
            .with_next(vec!["phase status --json".to_owned()])),
            "worker" => Ok(Report::new(
                "help",
                json!({
                    "topic": "worker",
                    "content": WORKER_PLAYBOOK,
                }),
                WORKER_PLAYBOOK,
            )),
            other => Err(PhaseError::invalid_args(format!(
                "unknown help topic '{other}'; expected 'orchestrator' or 'worker'"
            ))
            .with_hint("run `phase help` to list available topics and commands")
            .with_fix("phase help")),
        },
    }
}

fn overview_report() -> Report {
    let mut human = String::from("Playbook topics:\n");
    for (name, desc) in TOPICS {
        human.push_str(&format!("  {name:<14} {desc}\n"));
    }
    human.push_str("\nCommands:\n");
    for (name, desc) in COMMANDS {
        human.push_str(&format!("  {name:<14} {desc}\n"));
    }

    let topics_json: Vec<_> = TOPICS
        .iter()
        .map(|(name, desc)| json!({ "name": name, "description": desc }))
        .collect();
    let commands_json: Vec<_> = COMMANDS
        .iter()
        .map(|(name, desc)| json!({ "name": name, "description": desc }))
        .collect();

    Report::new(
        "help",
        json!({
            "topics": topics_json,
            "commands": commands_json,
        }),
        human,
    )
    .with_next(vec![
        "phase help orchestrator".to_owned(),
        "phase help worker".to_owned(),
    ])
}
