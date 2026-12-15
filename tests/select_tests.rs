//! Tests for worker selection per todo level (DEC-016): the DEC-016 defaults,
//! least-used ordering with phase.toml ties, `--runner`, and the refusals for
//! level 5, a missing level, a level without workers and an outside runner.

use std::collections::BTreeMap;

use phase::config::{AgentSpec, CompiledConfig, Effort, Runner};
use phase::dispatch::select::select;
use phase::error::{EXIT_REFUSED, PhaseError};

/// The DEC-016 defaults that `phase init` writes into `[agents]`.
const DEC016_AGENTS: &str = r#"
live_check_cmd = "cargo run -- --help"

[[agents.levels.1]]
runner = "claude"
model = "claude-haiku-5-5"
effort = "xhigh"

[[agents.levels.2]]
runner = "claude"
model = "claude-sonnet-5-5"
effort = "high"

[[agents.levels.2]]
runner = "antigravity"
model = "gemini-4-neon"
effort = "low"

[[agents.levels.3]]
runner = "claude"
model = "claude-opus-5-5"
effort = "high"

[[agents.levels.3]]
runner = "antigravity"
model = "gemini-4-neon"
effort = "medium"

[[agents.levels.4]]
runner = "claude"
model = "claude-fable-5-2"
effort = "high"

[[agents.levels.4]]
runner = "antigravity"
model = "gemini-4-neon"
effort = "xhigh"
"#;

fn defaults() -> CompiledConfig {
    CompiledConfig::from_toml(DEC016_AGENTS, "phase.toml").expect("the DEC-016 defaults are valid")
}

/// The allowed workers of `level`, exactly as dispatch reads them from the config.
fn allowed(config: &CompiledConfig, level: u8) -> Vec<AgentSpec> {
    config.agents_for_level(level).to_vec()
}

fn usage(pairs: &[(Runner, u32)]) -> BTreeMap<Runner, u32> {
    pairs.iter().copied().collect()
}

fn runners(order: &[AgentSpec]) -> Vec<Runner> {
    order.iter().map(|spec| spec.runner).collect()
}

fn refused(result: Result<Vec<AgentSpec>, PhaseError>) -> PhaseError {
    let error = result.expect_err("selection should be refused");
    assert_eq!(error.code(), "gate_refused", "{error}");
    assert_eq!(error.exit_code(), EXIT_REFUSED, "{error}");
    error
}

/// Dispatches `times` tasks of one level, always taking the first candidate,
/// and returns the runner chosen each time.
fn dispatch_in_a_row(level: u8, candidates: &[AgentSpec], times: usize) -> Vec<Runner> {
    let mut counts: BTreeMap<Runner, u32> = BTreeMap::new();
    let mut picked = Vec::new();
    for _ in 0..times {
        let order =
            select("T-100", Some(level), candidates, &counts, None).expect("a worker exists");
        let first = order[0].runner;
        *counts.entry(first).or_default() += 1;
        picked.push(first);
    }
    picked
}

// ------------------------------------------------------- DEC-016 defaults

#[test]
fn level_one_gives_only_claude_haiku_xhigh() {
    let config = defaults();
    let candidates = allowed(&config, 1);
    let order = select("T-100", Some(1), &candidates, &usage(&[]), None).expect("a worker exists");

    assert_eq!(order.len(), 1);
    assert_eq!(order[0].runner, Runner::Claude);
    assert_eq!(order[0].model, "claude-haiku-5-5");
    assert_eq!(order[0].effort, Some(Effort::Xhigh));
}

#[test]
fn level_one_stays_on_claude_however_often_it_was_used() {
    let config = defaults();
    let candidates = allowed(&config, 1);
    let heavy = usage(&[(Runner::Claude, 9), (Runner::Antigravity, 0)]);
    let order = select("T-100", Some(1), &candidates, &heavy, None).expect("a worker exists");

    assert_eq!(runners(&order), [Runner::Claude]);
}

#[test]
fn levels_two_to_four_alternate_as_usage_grows() {
    let config = defaults();
    for level in 2..=4 {
        let candidates = allowed(&config, level);
        let mut counts: BTreeMap<Runner, u32> = BTreeMap::new();
        let mut picked = Vec::new();
        for _ in 0..4 {
            let order =
                select("T-100", Some(level), &candidates, &counts, None).expect("a worker exists");
            let first = order[0].runner;
            *counts.entry(first).or_default() += 1;
            picked.push(first);
        }
        assert_eq!(
            picked,
            [
                Runner::Claude,
                Runner::Antigravity,
                Runner::Claude,
                Runner::Antigravity
            ],
            "level {level}"
        );
    }
}

#[test]
fn level_three_second_pick_is_antigravity_gemini_medium() {
    let config = defaults();
    let candidates = allowed(&config, 3);
    let after_one_claude = usage(&[(Runner::Claude, 1)]);
    let order =
        select("T-100", Some(3), &candidates, &after_one_claude, None).expect("a worker exists");

    assert_eq!(order[0].runner, Runner::Antigravity);
    assert_eq!(order[0].model, "gemini-4-neon");
    assert_eq!(order[0].effort, Some(Effort::Medium));
    assert_eq!(runners(&order), [Runner::Antigravity, Runner::Claude]);
}

#[test]
fn dispatch_in_a_row_alternates_for_the_defaults() {
    let config = defaults();
    let picked = dispatch_in_a_row(4, &allowed(&config, 4), 3);
    assert_eq!(
        picked,
        [Runner::Claude, Runner::Antigravity, Runner::Claude]
    );
}

// ---------------------------------------------------------------- ordering

#[test]
fn least_used_runner_goes_first_and_the_rest_follow_as_fallbacks() {
    let config = defaults();
    let candidates = allowed(&config, 4);
    let counts = usage(&[(Runner::Claude, 3), (Runner::Antigravity, 1)]);
    let order = select("T-100", Some(4), &candidates, &counts, None).expect("a worker exists");

    assert_eq!(runners(&order), [Runner::Antigravity, Runner::Claude]);
}

#[test]
fn ties_keep_phase_toml_order_not_runner_order() {
    let antigravity_first = vec![
        AgentSpec {
            runner: Runner::Antigravity,
            model: "gemini-4-neon".to_string(),
            effort: Some(Effort::Low),
        },
        AgentSpec {
            runner: Runner::Claude,
            model: "claude-sonnet-5-5".to_string(),
            effort: Some(Effort::High),
        },
    ];
    let order =
        select("T-100", Some(2), &antigravity_first, &usage(&[]), None).expect("a worker exists");

    assert_eq!(runners(&order), [Runner::Antigravity, Runner::Claude]);
}

#[test]
fn order_holds_every_candidate_once() {
    let config = defaults();
    let candidates = allowed(&config, 3);
    let order = select("T-100", Some(3), &candidates, &usage(&[]), None).expect("a worker exists");

    assert_eq!(order.len(), candidates.len());
    for spec in &candidates {
        assert!(order.contains(spec), "missing {spec:?}");
    }
}

// --------------------------------------------------------------- --runner

#[test]
fn requested_antigravity_goes_first_even_when_claude_is_less_used() {
    let config = defaults();
    let candidates = allowed(&config, 2);
    let counts = usage(&[(Runner::Claude, 0), (Runner::Antigravity, 5)]);
    let order = select(
        "T-100",
        Some(2),
        &candidates,
        &counts,
        Some(Runner::Antigravity),
    )
    .expect("a worker exists");

    assert_eq!(runners(&order), [Runner::Antigravity, Runner::Claude]);
    assert_eq!(order[0].model, "gemini-4-neon");
}

#[test]
fn requested_claude_goes_first_even_when_it_is_more_used() {
    let config = defaults();
    let candidates = allowed(&config, 2);
    let counts = usage(&[(Runner::Claude, 5), (Runner::Antigravity, 0)]);
    let order = select("T-100", Some(2), &candidates, &counts, Some(Runner::Claude))
        .expect("a worker exists");

    assert_eq!(runners(&order), [Runner::Claude, Runner::Antigravity]);
    assert_eq!(order[0].model, "claude-sonnet-5-5");
}

#[test]
fn requested_runner_outside_the_level_is_refused() {
    let config = defaults();
    let candidates = allowed(&config, 1);
    let error = refused(select(
        "T-100",
        Some(1),
        &candidates,
        &usage(&[]),
        Some(Runner::Antigravity),
    ));

    assert!(error.to_string().contains("antigravity"), "{error}");
    assert_eq!(error.hint(), Some("allowed runners for level 1: claude"));
}

// ------------------------------------------------------------- refusals

#[test]
fn level_five_is_refused_with_the_split_hint() {
    let config = defaults();
    let candidates = allowed(&config, 4);
    let error = refused(select("T-100", Some(5), &candidates, &usage(&[]), None));

    assert_eq!(error.hint(), Some("todo split T-100"));
}

#[test]
fn level_five_is_refused_even_without_workers() {
    let error = refused(select("T-200", Some(5), &[], &usage(&[]), None));

    assert_eq!(error.hint(), Some("todo split T-200"));
}

#[test]
fn missing_level_is_refused() {
    let config = defaults();
    let candidates = allowed(&config, 1);
    let error = refused(select("T-100", None, &candidates, &usage(&[]), None));

    assert_eq!(error.hint(), Some("todo set T-100 --difficulty <1 to 4>"));
}

#[test]
fn level_without_candidates_is_refused() {
    let error = refused(select("T-100", Some(2), &[], &usage(&[]), None));

    assert!(error.to_string().contains("level 2"), "{error}");
    assert_eq!(
        error.hint(),
        Some("add a level 2 entry under [agents] levels in phase.toml")
    );
}

#[test]
fn level_outside_one_to_five_without_candidates_is_refused() {
    let config = defaults();
    let candidates = allowed(&config, 0);
    refused(select("T-100", Some(0), &candidates, &usage(&[]), None));
}
