<!-- dossier-format: 1 -->
# FND-056 · The Windows tracer cannot enter Git Bash: usr\bin\bash.exe gets no tracer DLL (e

- kind: finding
- status: approved
- created: 2026-12-27T00:24:55+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T00:24:55+01:00 by reyna
- valid-from: 2026-12-27T00:24:55+01:00
- task: T-349
- topic: cli
- code: tracer/windows/hook.cpp
- history: 2026-12-27T00:24:55+01:00 reyna via reyna - claude: created
- history: 2026-12-27T00:24:55+01:00 reyna via reyna - claude: approved

## Observation

The Windows tracer cannot enter Git Bash: usr\bin\bash.exe gets no tracer DLL (error 0), so bash, everything it starts, git hooks and a local git push make a test run every time

## Evidence

18 traced pytest files with one program each on phase 1.10.0: only bash -c, bash with a subshell, git commit with a pre-commit hook, git push to a local repository and rustc with linking (PhysicalDrive0) stayed untraceable; git, cmd, cmd start /b, 32-bit cmd, ping, taskkill, where, powershell, pwsh, node and rustc without linking were followed
