<!-- dossier-format: 1 -->
# FND-035 · Traced Flutter runs are untraceable because Windows adds a conhost.exe for each

- kind: finding
- status: approved
- created: 2026-12-17T02:50:58+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-17T02:50:58+01:00 by reyna
- valid-from: 2026-12-17T02:50:58+01:00
- task: T-223
- topic: testing
- history: 2026-12-17T02:50:58+01:00 reyna via reyna - claude: created
- history: 2026-12-17T02:50:58+01:00 reyna via reyna - claude: approved

## Observation

Traced Flutter runs are untraceable because Windows adds a conhost.exe for each console child started with CREATE_NO_WINDOW; it joins the launcher's job but never loads the tracer DLL, so its pid has a J line and no P line.

## Evidence

Traced python -c subprocess.run(['cmd','/c','echo hi'], creationflags=0x08000000): J 2220, J 6580, J 39912 with P lines only for 2220 and 6580; traced flutter test test/widget_test.dart in a MusicDownloader clone: J=21, P=15, H=1.
