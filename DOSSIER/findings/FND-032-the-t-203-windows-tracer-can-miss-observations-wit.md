<!-- dossier-format: 1 -->
# FND-032 · The T-203 Windows tracer can miss observations without marking the trace untrace

- kind: finding
- status: approved
- created: 2026-12-17T00:52:42+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-17T00:52:42+01:00 by reyna
- valid-from: 2026-12-17T00:52:42+01:00
- task: T-220
- topic: testing
- history: 2026-12-17T00:52:42+01:00 reyna via reyna - claude: created
- history: 2026-12-17T00:52:42+01:00 reyna via reyna - claude: approved

## Observation

The T-203 Windows tracer can miss observations without marking the trace untraceable: lines buffered for up to 200 ms are lost when a process is killed (TerminateProcess skips DLL_PROCESS_DETACH), children not created through CreateProcessInternalW are never seen, a successful open whose path does not resolve is dropped silently, GetFinalPathNameByHandleW hides a retargeted symlink, and process images are never recorded.

## Evidence

Read tracer/windows/hook.cpp at 2f5bfe67: kFlushIntervalMs = 200 with flush only in the timer and DLL_PROCESS_DETACH; Hook_NtCreateFile skips record_path_event when the path is empty; launch.cpp has no Job object; parse_log_dir checks only C pids against P lines.
