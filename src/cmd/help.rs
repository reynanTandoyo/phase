//! `phase help [topic]...`: prints the embedded orchestrator and worker
//! playbooks, the test rules or the help of a command, or lists topics and
//! commands (DEC-015).

use clap::CommandFactory;
use clap::error::{ContextKind, ContextValue, ErrorKind};
use serde_json::json;

use crate::cli::{Cli, HelpArgs};
use crate::cmd::{Ctx, Report};
use crate::error::PhaseError;

/// Embedded orchestrator playbook (`src/assets/orchestrator.md`).
pub const ORCHESTRATOR_PLAYBOOK: &str = include_str!("../assets/orchestrator.md");

/// Embedded worker playbook (`src/assets/worker.md`).
pub const WORKER_PLAYBOOK: &str = include_str!("../assets/worker.md");

/// Embedded rules for the tests of a project (`src/assets/tests.md`, T-411).
pub const TEST_RULES: &str = include_str!("../assets/tests.md");

const TOPICS: &[(&str, &str)] = &[
    (
        "orchestrator",
        "Delivery cycle, command loop, dispatch/levels, defer, and commands that loosen a rule",
    ),
    (
        "worker",
        "Rules per phase, claiming/finishing dispatched tasks, and protected files",
    ),
    (
        "tests",
        "How to write and refactor tests so that few of them run, side by side",
    ),
];

/// Runs `phase help [topic]...`.
pub fn run(args: &HelpArgs, _ctx: &Ctx) -> Result<Report, PhaseError> {
    let words: Vec<String> = args
        .topic
        .iter()
        .map(|word| word.trim().to_ascii_lowercase())
        .collect();
    // The playbooks win over a command of the same name.
    match words.as_slice() {
        [] => Ok(overview_report()),
        [word] if word == "orchestrator" => Ok(topic_report(word, ORCHESTRATOR_PLAYBOOK)
            .with_next(vec!["phase status --json".to_owned()])),
        [word] if word == "worker" => Ok(topic_report(word, WORKER_PLAYBOOK)),
        [word] if word == "tests" => Ok(topic_report(word, TEST_RULES)),
        _ => command_report(&words),
    }
}

fn topic_report(topic: &str, content: &str) -> Report {
    Report::new(
        "help",
        json!({ "topic": topic, "content": content }),
        content,
    )
}

/// The text `phase <words> --help` prints, for a command or a subcommand.
fn command_report(words: &[String]) -> Result<Report, PhaseError> {
    let root = Cli::command();
    let mut command = &root;
    for word in words {
        command = command
            .find_subcommand(word)
            .filter(|sub| !sub.is_hide_set())
            .ok_or_else(|| unknown_topic(words))?;
    }
    let args = std::iter::once("phase")
        .chain(words.iter().map(String::as_str))
        .chain(std::iter::once("--help"));
    match Cli::command().try_get_matches_from(args) {
        Err(help) if help.kind() == ErrorKind::DisplayHelp => {
            Ok(topic_report(&words.join(" "), &help.to_string()))
        }
        _ => Err(unknown_topic(words)),
    }
}

fn unknown_topic(words: &[String]) -> PhaseError {
    let mut hint = "run `phase help` to list available topics and commands".to_owned();
    if let Some(similar) = similar_command(words) {
        hint.push_str(&format!("; did you mean `phase help {similar}`?"));
    }
    PhaseError::invalid_args(format!(
        "unknown help topic '{}'; expected 'orchestrator', 'worker', 'tests' or a command",
        words.join(" ")
    ))
    .with_hint(hint)
    .with_fix("phase help")
}

/// The command closest to the first unknown word, as clap suggests it.
fn similar_command(words: &[String]) -> Option<String> {
    let root = Cli::command();
    let mut command = &root;
    let mut path: Vec<&str> = Vec::new();
    for word in words {
        match command.find_subcommand(word) {
            Some(sub) => {
                command = sub;
                path.push(sub.get_name());
            }
            None => break,
        }
    }
    let unknown = words.get(path.len())?;
    let args = std::iter::once("phase")
        .chain(path.iter().copied())
        .chain(std::iter::once(unknown.as_str()));
    let error = Cli::command().try_get_matches_from(args).err()?;
    let name = match error.get(ContextKind::SuggestedSubcommand)? {
        ContextValue::String(name) => name,
        ContextValue::Strings(names) => names.last()?,
        _ => return None,
    };
    path.push(name);
    Some(path.join(" "))
}

fn overview_report() -> Report {
    let commands: Vec<(String, String)> = Cli::command()
        .get_subcommands()
        .filter(|command| !command.is_hide_set())
        .map(|command| {
            let about = command
                .get_about()
                .map(ToString::to_string)
                .unwrap_or_default();
            (command.get_name().to_owned(), about)
        })
        .collect();

    let mut human = String::from("Playbook topics:\n");
    for (name, desc) in TOPICS {
        human.push_str(&format!("  {name:<14} {desc}\n"));
    }
    human.push_str("\nCommands (`phase help <command>` prints the details):\n");
    for (name, desc) in &commands {
        human.push_str(&format!("  {name:<14} {desc}\n"));
    }

    let topics_json: Vec<_> = TOPICS
        .iter()
        .map(|(name, desc)| json!({ "name": name, "description": desc }))
        .collect();
    let commands_json: Vec<_> = commands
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
        "phase help tests".to_owned(),
    ])
}
