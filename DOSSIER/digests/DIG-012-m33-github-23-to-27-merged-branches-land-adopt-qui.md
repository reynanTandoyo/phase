<!-- dossier-format: 1 -->
# DIG-012 · M33: GitHub #23 to #27, merged branches land, adopt, quick checks, test stages

- kind: digest
- status: approved
- created: 2026-12-18T21:36:32+01:00
- author: reyna
- via: reyna - claude
- milestone: T-249
- tasks: T-249, T-250, T-251, T-252, T-253, T-254
- approved: 2026-12-18T21:36:36+01:00 by reyna
- valid-from: 2026-12-18T21:36:36+01:00
- history: 2026-12-18T21:36:32+01:00 reyna via reyna - claude: created
- history: 2026-12-18T21:36:36+01:00 reyna via reyna - claude: approved

## Summary

M33 answered the Zephium orchestrator's GitHub issues 23 to 27 (DEC-061 to DEC-065).
- phase land squashes a task branch that merged its target onto the merge base before rebasing, so a conflict resolved by merging stays resolved (T-250, GitHub 23).
- phase adopt <id> --reason clears the dispatch-record blocker of a task the orchestrator closed by hand, journaled and listed in phase status (T-251, GitHub 24).
- The land check gets PHASE_TASK and the changed files; phase land <id> --check runs it before landing without changing anything (T-252, GitHub 25).
- [[test_stages]] run in order at the start of phase run test and the first failing stage stops the run before the task checks and test_cmd (T-253, GitHub 27).
- The CODE refusal points to allowed_in_code for generators; the worker and orchestrator playbooks describe the new flow (T-254, GitHub 26).
TEST needed one fix round: three tests still expected the old dispatch fix line, the subcommand list lacked adopt, and a runner test raced the survivor's echo. A scratch-repo live test confirmed the guard hint, adopt, land --check, the merged-branch squash and a stopping stage. It also found FND-048: a task created and closed by hand during a cycle escapes the dispatch-record gate; follow-up T-256 in M34.
