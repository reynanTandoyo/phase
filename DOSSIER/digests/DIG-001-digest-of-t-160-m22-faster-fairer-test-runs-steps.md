<!-- dossier-format: 1 -->
# DIG-001 · Digest of T-160: [M22] Faster, fairer TEST runs: steps, durations, changed files, baseline

- kind: digest
- status: approved
- created: 2026-12-16T23:40:57+01:00
- author: reyna
- via: reyna - claude
- milestone: T-160
- tasks: T-160, T-161, T-162, T-163, T-164, T-165, T-166, T-167, T-168, T-169, T-170, T-171, T-172, T-173, T-174, T-175, T-176, T-191
- approved: 2026-12-17T00:23:27+01:00 by reyna
- valid-from: 2026-12-17T00:23:27+01:00
- history: 2026-12-16T23:40:57+01:00 reyna via reyna - claude: created
- history: 2026-12-17T00:23:27+01:00 reyna via reyna - claude: approved

## Summary

M22 (GitHub #5-#8, done 2026-12-16) made TEST runs faster and fairer.
Binding: DEC-039 (tasks created during a cycle count as the cycle's), DEC-040 (PHASE-STEP lines, every run recorded with duration, rerun warnings that never fail), DEC-041 (changed files measured from start_sha and handed to test_cmd; test_scope = "changed" makes the guard refuse whole-suite test commands in TEST), DEC-042 (owner-accepted baseline of start-commit failures, valid for one cycle).
Found: on Windows cmd.exe an empty variable counts as undefined, so test_cmd must use `if defined`; NoDefaultCurrentDirectoryInExePath stops scratch commands found only in the current folder.
Found: a task whose worker could not claim it was dispatched twice; T-191 makes dispatch refuse a dispatched, unlanded task unless --again is given.
Not tested live: the accepted-baseline pass path (needs the owner); tests cover it.
