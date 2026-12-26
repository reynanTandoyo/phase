<!-- dossier-format: 1 -->
# DIG-023 · M44: landing without needless checks, a guard for real work orders, short output (phase 1.6.0)

- kind: digest
- status: approved
- created: 2026-12-26T10:12:55+01:00
- author: reyna
- via: reyna - claude
- milestone: T-302
- tasks: T-302, T-303, T-304, T-305, T-306, T-307, T-308, T-309, T-310, T-311, T-312, T-321
- approved: 2026-12-26T10:13:04+01:00 by reyna
- valid-from: 2026-12-26T10:13:04+01:00
- history: 2026-12-26T10:12:55+01:00 reyna via reyna - claude: created
- history: 2026-12-26T10:13:04+01:00 reyna via reyna - claude: approved

## Summary

phase 1.6.0 fixes GitHub #32, #33 and #36 to #39.

phase land runs the built-in Rust check only when Rust code really names a changed file, also through shared Rust files, macro crates and split build scripts. In Zephium 164 of 3,617 files outside the packages still need it; before it was nearly all of them. Fresh worktrees check one after the other and share the compiled dependencies in target/phase-land-check, which phase finish deletes.

phase dispatch --again records the new worktree also under the old name. phase land --already-landed records a commit that was put on the target by hand, after it checked that all changes of the worker are in it. phase land waits up to ten minutes for a clean main checkout and keeps its passed check.

The guard refuses a direct worker start only while a cycle runs and only for a real work order of that cycle. Its refusals show only the matching part and say that nothing ran. phase status is short in DONE and OFF: 537 instead of 8,443 characters in MusicDownloader. phase help works for every command.

Found on the way: the first version of the new rule missed files behind #[path] and macro crates (T-321). git reset --keep refuses a file that was only written again with the same content, so the index is refreshed first.

Checked: 1827 tests passed; 22 of 22 live checks with the release binary in a throwaway repository.
