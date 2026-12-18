<!-- dossier-format: 1 -->
# DEC-060 · Configured commands share phase's console when phase has one; CREATE_NO_WINDOW only without a console

- kind: decision
- status: approved
- created: 2026-12-18T09:41:45+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-18T09:41:45+01:00 by reyna
- valid-from: 2026-12-18T09:41:45+01:00
- topic: architecture
- revisit-if: the Zephium agent reports the browser test still fails under phase 0.8.1; next suspects are the KILL_ON_JOB_CLOSE job object (no breakaway for Chromium) and non-TTY stdout
- code: src/runner.rs
- history: 2026-12-18T09:41:45+01:00 reyna via reyna - claude: created
- history: 2026-12-18T09:41:45+01:00 reyna via reyna - claude: approved

## Decision

On Windows, runner::shell_command starts the cmd /D /S /C shell without CREATE_NO_WINDOW when the phase process itself is attached to a console (GetConsoleProcessList or GetConsoleWindow reports one), so the command and its children share that console exactly as from a terminal. Only when phase has no console (started from a GUI host or detached) does it keep CREATE_NO_WINDOW, so no window pops up. stdin stays null and the job-object containment stays.

## Reason

GitHub #22: a headless browser test passed from a terminal and failed under phase run test 4 of 4 times; the reporter's only found difference was CREATE_NO_WINDOW (no console) and null stdin. The owner said on 2026-12-18 to just fix it, release it, and have the Zephium agent check it.

## Rejected

A new console with SW_HIDE: std Command cannot set STARTUPINFO show flags without a raw CreateProcess path. Inheriting stdin: a test that reads stdin would hang an unattended run. A phase.toml switch: not needed unless the default does not help.
