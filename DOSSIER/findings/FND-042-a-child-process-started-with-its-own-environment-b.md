<!-- dossier-format: 1 -->
# FND-042 · A child process started with its own environment block gets the tracer DLL but n

- kind: finding
- status: approved
- created: 2026-12-17T03:50:33+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-17T03:50:33+01:00 by reyna
- valid-from: 2026-12-17T03:50:33+01:00
- task: T-229
- topic: testing
- history: 2026-12-17T03:50:33+01:00 reyna via reyna - claude: created
- history: 2026-12-17T03:50:33+01:00 reyna via reyna - claude: approved

## Observation

A child process started with its own environment block gets the tracer DLL but no PHASE_TRACE_DIR, so it writes no log and the unit is always untraceable ('child N was not traced').

## Evidence

Traced python t.py with subprocess.run(['cmd','/c','type nul'], env={'SystemRoot': ...}): C 35188 and J 35188 C:\Windows\System32\cmd.exe but no P line for 35188; MusicDownloader albums_ffi_test.dart reported 'child 21748 was not traced'.
