<!-- dossier-format: 1 -->
# DIG-034 · M57: no owner-only commands, fewer needless marks, 2.3.0

- kind: digest
- status: approved
- created: 2026-12-27T17:30:16+01:00
- author: reyna
- via: reyna - claude
- milestone: T-425
- tasks: T-425, T-426, T-427, T-428, T-429, T-430, T-431, T-432, T-433, T-434, T-435, T-436, T-437, T-438, T-439
- approved: 2026-12-27T17:30:16+01:00 by reyna
- valid-from: 2026-12-27T17:30:16+01:00
- history: 2026-12-27T17:30:16+01:00 reyna via reyna - claude: created
- history: 2026-12-27T17:30:16+01:00 reyna via reyna - claude: approved

## Summary

Released and installed as 2.3.0 on 2026-12-27; GitHub #70 and #71 are closed.
- DEC-094 replaces DEC-015: off, set --force, repair, config accept, baseline accept, hooks uninstall, queue free-screen and run test --all run with --reason and without a terminal. The journal keeps the reason; phase status, DONE and phase finish show it. A dispatched worker is refused, with or without a reason.
- The guard no longer blocks these commands, and every hint prints the whole command.
- #70: cargo's lock files and .d files in a target folder are no clash. The warning, the mark and --json name every clashing file.
- #71: a Vitest file whose mark came from a call of its own is offered to the shared call again. It loses the mark only when its own processes do not use the file there. What Vite writes below node_modules/.vite is no clash, except its deps folders.
- A warning says when marks keep Vitest files out of the shared call, also when no shared call is left.
- live/clashes.py checks both with real cargo and Vitest. The previous version fails it with the reported symptoms.
- TEST: 303 of 305 at first, then green after two test fixes and one small fix (a worker is refused before a missing reason is named).
- Lesson: a worker stood still for 10 minutes because of a stray cat > /dev/null.
