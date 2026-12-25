<!-- dossier-format: 1 -->
# DIG-022 · Digest of T-293: [M43] Two projects share the CPU when the PC has room

- kind: digest
- status: approved
- created: 2026-12-25T20:06:57+01:00
- author: reyna
- via: reyna - claude
- milestone: T-293
- tasks: T-293, T-294, T-295, T-296, T-297, T-298, T-299, T-300, T-301
- approved: 2026-12-25T20:06:58+01:00 by reyna
- valid-from: 2026-12-25T20:06:58+01:00
- history: 2026-12-25T20:06:57+01:00 reyna via reyna - claude: created
- history: 2026-12-25T20:06:58+01:00 reyna via reyna - claude: approved

## Summary

phase 1.5.0 gives the compute lane two seats (DEC-074). A second test or build starts beside a running one when the PC was measured to have room: at most 50 percent CPU use over 15 seconds and enough free memory for both. Otherwise it waits in order of arrival and says why. Both keep the same below-normal priority; no core is reserved.

phase run test --alone and phase baseline run without a neighbour. Every run records its CPU time, its peak memory and its neighbours; phase queue, phase status and phase history show them. A failed shared test names its neighbour and stays a failure.

Found on the way: the CPU average could describe the run before the current one, so a second run waits until the running one is 15 seconds old. The first memory rule counted what the running project already uses twice (DEC-073, replaced). A run whose checks todo starts had no measured values, so phase now measures its whole process tree.

Checked: 1761 tests passed. Live with the release binary: a run beside a real MusicDownloader test under phase 1.4.0 after 15 seconds; a run that waited because the CPU was busy; --alone; two sharing while a third waits; the hint after a shared failure.

Not known yet: how much waiting this saves, and whether shared tests fail more often. phase history counts both from now on. Runs of an older phase record nothing about sharing.
