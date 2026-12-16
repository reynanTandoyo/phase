<!-- dossier-format: 1 -->
# DEC-033 · A line-ending-only change keeps a stamp fresh; run commands report tracked files they changed

- kind: decision
- status: approved
- created: 2026-12-16T11:33:25+01:00
- author: reyna
- via: reyna - claude opus 5.5 high
- approved: 2026-12-16T11:33:25+01:00 by reyna
- valid-from: 2026-12-16T11:33:25+01:00
- task: T-082
- tags: stamps,git,line-endings
- topic: state-machine
- code: src/git.rs, src/cmd/run.rs
- history: 2026-12-16T11:33:25+01:00 reyna via reyna - claude opus 5.5 high: created
- history: 2026-12-16T11:33:25+01:00 reyna via reyna - claude opus 5.5 high: approved

## Decision

A path whose only difference from the stamp, committed or not, is line endings does not make a stamp stale (compared with --ignore-cr-at-eol). After test_cmd, build_cmd or live_check_cmd runs, phase names the tracked files the command itself changed, says the stamp is stale until they are restored or committed, and puts git restore <paths> first in next. A generated file that a build rewrites with real changes can go into clean_ignore.

## Reason

GitHub issue #3 point 3: flutter test and build rewrote a tracked generated file with other line endings after every run, so each stamp was stale at the next phase status and the agent had to find out why three times.

## Rejected

A separate stamp_ignore list: clean_ignore already does this. Restoring the files automatically: phase does not discard changes in the working tree.
