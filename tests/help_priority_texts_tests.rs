//! The playbooks and the skill tell agents about `--priority` and when to leave
//! it out (T-515).

const ORCHESTRATOR: &str = include_str!("../src/assets/orchestrator.md");
const WORKER: &str = include_str!("../src/assets/worker.md");
const SKILL: &str = include_str!("../src/assets/SKILL.md");

const LEAVE_IT_OUT: &str = "Leave it out unless it is necessary";

#[test]
fn playbooks_and_skill_name_priority() {
    for (name, text) in [
        ("orchestrator.md", ORCHESTRATOR),
        ("worker.md", WORKER),
        ("SKILL.md", SKILL),
    ] {
        assert!(
            text.contains("--priority"),
            "{name} does not name --priority"
        );
    }
}

#[test]
fn orchestrator_and_skill_say_to_leave_priority_out_unless_necessary() {
    for (name, text) in [("orchestrator.md", ORCHESTRATOR), ("SKILL.md", SKILL)] {
        assert!(
            text.contains(LEAVE_IT_OUT),
            "{name} does not say: {LEAVE_IT_OUT}"
        );
    }
}
