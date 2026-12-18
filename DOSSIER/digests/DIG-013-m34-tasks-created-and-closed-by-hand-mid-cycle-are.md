<!-- dossier-format: 1 -->
# DIG-013 · M34: tasks created and closed by hand mid-cycle are checked

- kind: digest
- status: approved
- created: 2026-12-18T21:46:00+01:00
- author: reyna
- via: reyna - claude
- milestone: T-255
- tasks: T-255, T-256
- approved: 2026-12-18T21:46:03+01:00 by reyna
- valid-from: 2026-12-18T21:46:03+01:00
- history: 2026-12-18T21:46:00+01:00 reyna via reyna - claude: created
- history: 2026-12-18T21:46:03+01:00 reyna via reyna - claude: approved

## Summary

M34 closed the gap the M33 live test found (FND-048): the CODE -> TEST dispatch-record gate now also looks up tasks created after phase start (numbers above start_max_task_id, at most the highest 500), so a task added and closed by hand mid-cycle needs a dispatch or phase adopt (T-256). TEST, BUILD and live-check passed on the first run; a scratch-repo rerun of the M33 scenario showed the blocker with the phase adopt fix, cleared by the adoption.
