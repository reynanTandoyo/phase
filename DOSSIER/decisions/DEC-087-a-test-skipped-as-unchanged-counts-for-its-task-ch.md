<!-- dossier-format: 1 -->
# DEC-087 · A test skipped as unchanged counts for its task check

- kind: decision
- status: approved
- created: 2026-12-27T06:55:21+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T06:55:21+01:00 by reyna
- valid-from: 2026-12-27T06:55:21+01:00
- task: T-386
- topic: testing
- code: src/select/covered.rs, src/cmd/test_changed.rs
- history: 2026-12-27T06:55:21+01:00 reyna via reyna - claude: created
- history: 2026-12-27T06:55:21+01:00 reyna via reyna - claude: approved

## Decision

phase test-changed reports a task check as covered when every test unit the check names ran and passed in this run, or was skipped because nothing it depends on changed since its last pass. Only a check that phase understands completely is reported: plain calls of cargo test, vitest, jest, pytest or flutter test on whole targets or files. Every other check still runs. This refines DEC-071, whose other rules stay: checks are marked only when the stages passed and test_cmd exited 0 on the same commit.

## Reason

Projects that call phase test-changed ran the tests of their task checks twice (GitHub #50). A unit that is skipped as unchanged has passed with the same inputs, which is what the check asks for. The owner approved it on 2026-12-27.

## Rejected

Counting only units that ran in this run: the checks of tasks whose tests are unchanged would still run a second time.
