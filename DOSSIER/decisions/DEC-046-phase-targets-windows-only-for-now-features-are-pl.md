<!-- dossier-format: 1 -->
# DEC-046 · phase targets Windows only for now. Features are planned and tested for Windows;

- kind: decision
- status: approved
- created: 2026-12-16T23:35:40+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-16T23:35:40+01:00 by reyna
- valid-from: 2026-12-16T23:35:40+01:00
- tags: windows,platform
- topic: architecture
- history: 2026-12-16T23:35:40+01:00 reyna via reyna - claude: created
- history: 2026-12-16T23:35:40+01:00 reyna via reyna - claude: approved

## Decision

phase targets Windows only for now. Features are planned and tested for Windows; on other systems a feature must fall back safely (phase test-changed has no tracer there and runs every unit). The code keeps compiling on Linux. The Linux tracer task T-201 is dropped and can be reopened later.

## Reason

The owner has one Windows laptop and cannot use or test Linux-only work (owner, 2026-12-16).
