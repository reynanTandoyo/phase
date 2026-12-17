<!-- dossier-format: 1 -->
# FND-040 · Traced commands were parsed by two cmd instances: run_shell's cmd parsed the lau

- kind: finding
- status: approved
- created: 2026-12-17T03:01:59+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-17T03:01:59+01:00 by reyna
- valid-from: 2026-12-17T03:01:59+01:00
- task: T-224
- topic: testing
- history: 2026-12-17T03:01:59+01:00 reyna via reyna - claude: created
- history: 2026-12-17T03:01:59+01:00 reyna via reyna - claude: approved

## Observation

Traced commands were parsed by two cmd instances: run_shell's cmd parsed the launcher line, which carried the command inside quotes, so quotes within the command flipped the quote state and a quoted pipe or redirection ran in the outer cmd ('Out-Null' is not recognized).

## Evidence

traced_child_killed_after_read_keeps_read_and_trace_is_valid failed with exit 255 and stderr "'Out-Null' is not recognized" for powershell -Command "Get-Content ... | Out-Null; ..."; fixed in launch.cpp and trace_windows.rs with --command-file, all 22 select_trace_windows_tests pass.
