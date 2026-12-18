<!-- dossier-format: 1 -->
# DIG-011 · M32: GitHub #22, console for configured commands; set --force notes

- kind: digest
- status: approved
- created: 2026-12-18T09:53:16+01:00
- author: reyna
- via: reyna - claude
- milestone: T-246
- tasks: T-246, T-247, T-248
- approved: 2026-12-18T09:53:24+01:00 by reyna
- valid-from: 2026-12-18T09:53:24+01:00
- history: 2026-12-18T09:53:16+01:00 reyna via reyna - claude: created
- history: 2026-12-18T09:53:24+01:00 reyna via reyna - claude: approved

## Summary

M32 answered GitHub #22 (a Zephium Vitest+Playwright browser test fails only under phase run test).

- T-248 (DEC-060): runner::shell_command starts configured commands without CREATE_NO_WINDOW when phase has a console, so they share it as from a terminal; without a console it keeps CREATE_NO_WINDOW. stdin stays null, the job object stays.
- T-247: phase set --force to BUILD, LIVE_TEST or DONE prints which stamp is missing and the commands to get it.

Not reproduced: a headless Chromium probe and a Vitest browser-mode probe with Zephium's provider settings (deviceScaleFactor 2, locale en-US, node -> pwsh -File -> vitest) passed 3 of 3 under phase 0.8.0's own run test. An agent's tool shell also has a console without a window, so the console may not be the cause. The Zephium agent checks with 0.8.1; DEC-060 names the next suspects (the KILL_ON_JOB_CLOSE job object, non-TTY stdout), and another candidate is that phase-test.ps1 picks a different base and so a different step set under phase (it reads phase status itself).
