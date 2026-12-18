<!-- dossier-format: 1 -->
# DEC-064 · [[test_stages]] run in order before the deferred checks and test_cmd; the first failing stage stops the run

- kind: decision
- status: approved
- created: 2026-12-18T21:11:58+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-18T21:11:58+01:00 by reyna
- valid-from: 2026-12-18T21:11:58+01:00
- task: T-253
- topic: testing,config
- revisit-if: a project's stages are independent and not load-sensitive, and the wall time of sequential stages becomes the bottleneck
- code: src/cmd/run.rs, src/config.rs, src/accepted.rs
- history: 2026-12-18T21:11:58+01:00 reyna via reyna - claude: created
- history: 2026-12-18T21:11:58+01:00 reyna via reyna - claude: approved

## Decision

phase.toml may list [[test_stages]] (name, cmd). phase run test runs them in order with test_cmd's environment plus PHASE_STAGE, stops at the first failing stage and records the run failed; when all pass it runs the given-back retry, the deferred wave and test_cmd as before. Any change to test_stages is a loosening the owner accepts.

## Reason

GitHub #27: a one-minute fmt or typecheck failure was followed by 30 to 45 minutes of browser suites and a 25 minute deferred-check compile. Stages stop early. They run one after another because #22 showed the project's tests break under load. A change to stages needs the owner's accept, as a change to test_cmd does.

## Rejected

Parallel stages (load-sensitive tests, see GitHub #22); skipping deferred checks a stage already ran (phase cannot see which commands a stage script ran); several test commands without names.
