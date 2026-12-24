//! The built-in worker models per level (DEC-067): the owner's list, the
//! override per level, old defaults, the frozen cycle and the documentation.

use std::collections::BTreeMap;

use phase::accepted::{ChangeKind, classify};
use phase::config::{AgentSpec, CompiledConfig, Effort, PhaseConfig, Runner};
use phase::levels::{DISPATCH_LEVELS, builtin, is_old_default};

fn spec(runner: Runner, model: &str, effort: Option<Effort>) -> AgentSpec {
    AgentSpec {
        runner,
        model: model.to_owned(),
        effort,
    }
}

fn config(levels: &[(&str, Vec<AgentSpec>)]) -> CompiledConfig {
    let mut raw = PhaseConfig {
        live_check_cmd: "echo ok".to_owned(),
        ..PhaseConfig::default()
    };
    for (level, specs) in levels {
        raw.agents.levels.insert((*level).to_owned(), specs.clone());
    }
    CompiledConfig::compile(raw).unwrap()
}

/// The level lists phase init wrote up to 0.10.0.
fn old_defaults() -> Vec<(&'static str, Vec<AgentSpec>)> {
    use Runner::{Antigravity, Claude};
    vec![
        (
            "1",
            vec![spec(Claude, "claude-haiku-5-5", Some(Effort::Xhigh))],
        ),
        (
            "2",
            vec![
                spec(Claude, "claude-sonnet-5-5", Some(Effort::High)),
                spec(Antigravity, "gemini-4-neon", Some(Effort::Low)),
            ],
        ),
        (
            "3",
            vec![
                spec(Claude, "claude-opus-5-5", Some(Effort::High)),
                spec(Antigravity, "gemini-4-neon", Some(Effort::Medium)),
            ],
        ),
        (
            "4",
            vec![
                spec(Claude, "claude-fable-5-2", Some(Effort::High)),
                spec(Antigravity, "gemini-4-neon-xhigh", None),
            ],
        ),
    ]
}

#[test]
fn built_in_models_are_the_owners_choice() {
    use Runner::{Antigravity, Claude};
    assert_eq!(
        builtin(1),
        [
            spec(Claude, "claude-haiku-5-5", Some(Effort::Xhigh)),
            spec(Antigravity, "gemini-4-neon", Some(Effort::Low)),
        ]
    );
    assert_eq!(
        builtin(2),
        [
            spec(Claude, "claude-sonnet-5-6", Some(Effort::Low)),
            spec(Antigravity, "gemini-4-neon", Some(Effort::Medium)),
        ]
    );
    assert_eq!(
        builtin(3),
        [
            spec(Claude, "claude-opus-5-6", Some(Effort::Low)),
            spec(Antigravity, "gemini-4-neon-xhigh", None),
        ]
    );
    assert_eq!(
        builtin(4),
        [spec(Claude, "claude-opus-5-6", Some(Effort::Xhigh))]
    );
    assert!(builtin(0).is_empty());
    assert!(builtin(5).is_empty());
}

#[test]
fn old_defaults_in_phase_toml_give_the_built_in_models() {
    let config = config(&old_defaults());
    for level in DISPATCH_LEVELS {
        assert_eq!(config.agents_for_level(level), builtin(level));
    }
}

#[test]
fn a_level_set_in_phase_toml_overrides_only_that_level() {
    let own = vec![spec(Runner::Claude, "my-model", Some(Effort::Max))];
    let config = config(&[("2", own.clone())]);
    assert!(!is_old_default(2, &own));
    assert_eq!(config.agents_for_level(2), own);
    for level in [1, 3, 4] {
        assert_eq!(config.agents_for_level(level), builtin(level));
    }
}

#[test]
fn an_empty_level_allows_no_worker() {
    assert!(config(&[("4", Vec::new())]).agents_for_level(4).is_empty());
}

#[test]
fn deleting_old_defaults_needs_no_owner_but_other_models_do() {
    let old = config(&old_defaults());
    let built_in = config(&[]);
    let changes = classify(&old.raw, &built_in.raw);
    assert_eq!(changes.len(), 4);
    assert!(changes.iter().all(|c| c.kind == ChangeKind::Neutral));

    let own = config(&[("2", vec![spec(Runner::Claude, "my-model", None)])]);
    for (from, to) in [(&built_in, &own), (&own, &built_in)] {
        let changes = classify(&from.raw, &to.raw);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind, ChangeKind::Loosening);
        assert_eq!(changes[0].key, "agents.levels.2");
    }
}

#[test]
fn a_running_cycle_keeps_its_frozen_models() {
    let frozen = BTreeMap::from([(1, vec![spec(Runner::Claude, "older-model", None)])]);
    let running = config(&[]).with_frozen_levels(&frozen);
    assert_eq!(running.agent_levels, frozen);

    let without = config(&[]).with_frozen_levels(&BTreeMap::new());
    assert_eq!(without.agents_for_level(1), builtin(1));
}

#[test]
fn readme_and_playbook_list_the_built_in_models() {
    let readme = include_str!("../README.md");
    let playbook = include_str!("../src/assets/orchestrator.md");
    for level in DISPATCH_LEVELS {
        let mut workers = Vec::new();
        for spec in builtin(level) {
            let (runner, model) = (spec.runner, &spec.model);
            let (cell, text) = match spec.effort {
                Some(effort) => (
                    format!("`{}`", effort.as_str()),
                    format!("`{}`", effort.as_str()),
                ),
                None => ("*(no effort flag)*".to_owned(), "no effort flag".to_owned()),
            };
            let row = format!("| {level} | `{runner}` | `{model}` | {cell} |");
            assert!(readme.contains(&row), "README.md lacks: {row}");
            workers.push(format!("`{runner}` (`{model}`, {text})"));
        }
        let line = format!("  - Level {level}: {}\n", workers.join(" or "));
        assert!(
            playbook.replace("\r\n", "\n").contains(&line),
            "orchestrator.md lacks: {line}"
        );
    }
}
