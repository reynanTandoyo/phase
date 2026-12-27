<!-- dossier-format: 1 -->
# DIG-035 · M58: Flutter's notes about build hooks select no test, 2.3.1

- kind: digest
- status: approved
- created: 2026-12-27T19:32:12+01:00
- author: reyna
- via: reyna - claude
- milestone: T-440
- tasks: T-440, T-441, T-442, T-443, T-444
- approved: 2026-12-27T19:32:12+01:00 by reyna
- valid-from: 2026-12-27T19:32:12+01:00
- history: 2026-12-27T19:32:12+01:00 reyna via reyna - claude: created
- history: 2026-12-27T19:32:12+01:00 reyna via reyna - claude: approved

## Summary

Released and installed as 2.3.1 on 2026-12-27; GitHub #72 is closed.
- In .dart_tool/hooks_runner the files .lock, stdout.txt, stderr.txt and dependencies.dependencies_hash_file.json are no input of a test. output.json is compared without its time stamp, because it names the built libraries.
- input.json, the hook source and the built library stay inputs. Old records with the notes select nothing because of them.
- live/flutter_hooks.py checks this with real Flutter: 2.3.0 fails with the files of the report, 2.3.1 passes.
- The live check of the cycle failed once because the script itself changed its sample (FND-077); fixed and passed with the released program.
- Work 24 minutes, waiting for other projects 57 minutes.
