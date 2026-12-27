<!-- dossier-format: 1 -->
# DIG-036 · M59: tasks wait with their milestones, faster release build, 2.3.2

- kind: digest
- status: approved
- created: 2026-12-27T20:44:11+01:00
- author: reyna
- via: reyna - claude
- milestone: T-445
- tasks: T-445, T-446, T-447
- approved: 2026-12-27T20:44:11+01:00 by reyna
- valid-from: 2026-12-27T20:44:11+01:00
- history: 2026-12-27T20:44:11+01:00 reyna via reyna - claude: created
- history: 2026-12-27T20:44:11+01:00 reyna via reyna - claude: approved

## Summary

Released and installed as 2.3.2 on 2026-12-27; GitHub #73 is closed.
- waiting_on holds the unfinished dependencies of the task and of every milestone above it. Status, next, gates and dispatch read this field.
- phase dispatch asks todo about each unfinished milestone above the task, because todo show of the task does not name what they depend on.
- DEC-096: thin LTO and 8 codegen units. BUILD took 53 s instead of 270 to 300 s; the program is 7 % larger and as fast.
- TEST failed once on the limit of 500 lines for a test file; the new tests have a file of their own.
- Checked by hand with the real todo: 2.3.1 offers the task too early, 2.3.2 does not.
