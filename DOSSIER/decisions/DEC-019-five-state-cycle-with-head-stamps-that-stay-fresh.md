<!-- dossier-format: 1 -->
# DEC-019 · Five-state cycle with HEAD stamps that stay fresh across commits touching only clean_ignore paths

- kind: decision
- status: approved
- created: 2026-12-15T00:37:36+01:00
- author: reyna
- via: reyna - claude opus 5.5
- tags: state-machine,stamps,git,clean-tree,todo
- topic: state-machine
- approved: 2026-12-15T00:39:12+01:00 by reyna
- valid-from: 2026-12-15T00:39:12+01:00
- supersedes: DEC-010
- history: 2026-12-15T00:37:36+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T00:37:36+01:00 reyna via reyna - claude opus 5.5: proposed
- history: 2026-12-15T00:39:12+01:00 reyna via reyna - claude opus 5.5: accepted
- history: 2026-12-15T00:39:12+01:00 reyna via reyna - claude opus 5.5: changed — supersedes DEC-010

## Decision

Replaces DEC-010. Every delivery cycle moves through CODE (finish all in-scope tasks code-only and merge all branches into the target branch), TEST (run unit tests, fix and retest until green), BUILD (build only with a fresh test stamp; a build error bounces back to CODE), LIVE_TEST (run live tests without editing source code, filing bugs in todo) and DONE. Test, build and live stamps record the HEAD SHA. A stamp is fresh when the working tree is clean and git diff --name-only <stamp SHA> HEAD is empty, both ignoring the paths in clean_ignore (default TODO.md, TODO-archive.md and DOSSIER/). A commit or edit to any other path makes the stamp stale.

## Reason

DEC-010 invalidates stamps on any new commit, so committing a TODO.md or DOSSIER update, which agents do all the time, would invalidate TEST and BUILD stamps and block the cycle even though no code changed.

## Rejected

Invalidating stamps on every new commit (DEC-010): blocks the cycle on task-tracker commits. Trusting LLM self-reporting of passes.
