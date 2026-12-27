<!-- dossier-format: 1 -->
# FND-068 · Python code that lists a folder without one of the nine words of DEC-085 is not

- kind: finding
- status: approved
- created: 2026-12-27T11:12:20+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T11:12:20+01:00 by reyna
- valid-from: 2026-12-27T11:12:20+01:00
- task: T-375
- topic: testing
- history: 2026-12-27T11:12:20+01:00 reyna via reyna - claude: created
- history: 2026-12-27T11:12:20+01:00 reyna via reyna - claude: approved

## Observation

Python code that lists a folder without one of the nine words of DEC-085 is not noticed

## Evidence

src/select/python.rs FOLDER_WORDS; report of the T-375 worker, 2026-12-27: a test that copies its own tests folder or the project folder with shutil.copytree (also make_archive, filecmp.dircmp) has none of the nine words, so a new test file there does not select it. Folders that are not on the way to the test file are not affected. An audit run (phase test-changed --audit) shows such a test.
