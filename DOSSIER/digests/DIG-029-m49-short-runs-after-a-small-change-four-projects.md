<!-- dossier-format: 1 -->
# DIG-029 · M49: short runs after a small change, four projects at once, no Rust test lost

- kind: digest
- status: approved
- created: 2026-12-27T05:29:54+01:00
- author: reyna
- via: reyna - claude
- milestone: T-345
- tasks: T-345, T-346, T-347, T-348, T-349, T-350, T-357, T-358, T-359, T-360, T-361, T-368, T-390, T-392, T-393
- approved: 2026-12-27T05:29:54+01:00 by reyna
- valid-from: 2026-12-27T05:29:54+01:00
- history: 2026-12-27T05:29:54+01:00 reyna via reyna - claude: created
- history: 2026-12-27T05:29:54+01:00 reyna via reyna - claude: approved

## Summary

Runs after a small change are shorter, projects wait less for each other, and no Rust test target is lost. In this repository a run without changes picks 7 of 90 units (23 of 89 with 1.10.0).

- Queue (#48, #56, DEC-083): up to four projects share the compute lane when CPU and memory allow it. A run with nothing to do does not wait.
- No inputs any more (#47, DEC-082): files that phase, Dart and npm keep about their own runs, and two Windows devices. A Rust doc unit without doc tests is skipped.
- A unit that fails only under the tracer runs once. Git Bash is traced; the cause was a bug in Detours 4.0.1.
- Rust targets with required-features get a unit whenever cargo test builds them (#64, lost in 1.11.0), and targets left out are named (#58).
- A large pass history is saved less often (#51); a stopped run can lose its last minutes.

What to know: every project needs 1.12.0 for seats 3 and 4. Starting phase from another shell still selects every unit (T-396). A new or removed file in a PATH folder still selects every JavaScript test, so phase.old.exe stays in the install folder (T-394).
