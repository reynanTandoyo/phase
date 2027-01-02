<!-- dossier-format: 1 -->
# DEC-104 · Expected times come from the selected tests, and a hanging test is named but not stopped

- kind: decision
- status: approved
- created: 2027-01-02T16:35:06+01:00
- author: reyna
- via: reyna - claude
- approved: 2027-01-02T16:35:06+01:00 by reyna
- valid-from: 2027-01-02T16:35:06+01:00
- task: T-503
- topic: concurrency,testing
- code: src/queue.rs, src/cmd/test_changed.rs
- history: 2027-01-02T16:35:06+01:00 reyna via reyna - claude: created
- history: 2027-01-02T16:35:06+01:00 reyna via reyna - claude: approved

## Decision

phase says about when a run starts and ends, computed from the recorded times of the tests that were selected, and says nothing where it does not know. A test or run that takes far longer than usual is named in a warning; phase never stops it by itself.

## Reason

The owner agreed to both on 2027-01-02. The time of the run before was wrong by more than a factor of two in 9 of 21 comparisons, because each run picks other tests. Stopping by itself could end a test that is only slow.

## Rejected

The median of past runs as in agentq: also wrong by more than a factor of two in 9 of 21 comparisons. A time limit that stops tests: it can end a run that is only slow on a busy PC.
