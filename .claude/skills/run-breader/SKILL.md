---
name: run-breader
description: Start a test copy of Book Reader on Windows without touching the maintainer's running app, clouds or catalogs. Use whenever the app has to be started to check a change, take a screenshot or reproduce a bug.
---

# Run a test copy of Book Reader

`--data-dir` alone does not isolate a copy: the logins are in the Windows Credential Manager under one name
for every copy, and a launch is handed to a copy that is already running with the same identifier. So a test
copy has an identifier of its own and starts with the clouds and the catalogs turned off.

1. **Build** (from the repository root, in the background; the first build takes minutes, later ones seconds):

   ```
   npx tauri build --no-bundle --config .claude/skills/run-breader/test.conf.json -- --profile fast
   ```

2. **Start** it with a data folder in the scratchpad, never one with the maintainer's data:

   ```
   node .claude/skills/run-breader/start.mjs <data folder> samples/alice-in-wonderland.epub
   ```

   The script refuses a build without the test identifier and turns off every optional module except the
   formats. `--with folder,tools` keeps some on: `folder`, `organize`, `progress-sync`, `tools`. The library
   of a new data folder is `src-tauri/.dev-data/fast/lib`; choose another only inside the scratchpad.
3. **Check** the window with computer use (it is called *Breader*; grant it by the exe's path). Use the
   sample books, or made-up ones.
4. **Stop** it by the process number the script printed: `taskkill /PID <number> /T /F`. Closing the library
   window may leave the app in the tray. Never stop `breader` by its name: that is the maintainer's app too.
5. **Look** at `breader.json` in the data folder: no `sources` in it, or the copy reached the catalogs. Tell
   the maintainer at once if it did.

Anything that needs a cloud, a catalog or a phone is the maintainer's to check; say so in the pull request.

To test sync between two devices, build a second copy with another identifier and give each copy its own data
folder, with only `folder` and `progress-sync` on and the store in the scratchpad.
