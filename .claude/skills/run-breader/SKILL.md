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

   It replaces the maintainer's own `npm run build:fast` exe, if there is one: say so when you are done.

2. **Start** it with a data folder in the scratchpad, never one with the maintainer's data:

   ```
   node .claude/skills/run-breader/start.mjs <data folder> samples/alice-in-wonderland.epub
   ```

   The script refuses a build without the test identifier and turns off every optional module except the
   formats. `--with folder,tools` keeps some on: `folder`, `organize`, `progress-sync`, `tools`. The library
   is `lib` in the data folder; choose another only inside the scratchpad.
   It opens a copy of the book, and refuses a data folder that it didn't make.

   **Never press Disconnect in Settings › Sync, and never turn modules on in Settings › Modules.** The copy
   still sees the maintainer's cloud logins: Disconnect works with its module off and deletes the login for
   the real app too.
3. **Check** the window with computer use (it is called *Breader*; grant it by the exe's path). Use the
   sample books, or made-up ones.
4. **Stop** it by the process number the script printed: `node -e "process.kill(<number>)"`. Closing the library
   window may leave the app in the tray. Never stop `breader` by its name: that is the maintainer's app too.
5. **Look** at `breader.json` in the data folder: no `sources` in it, or the copy reached the catalogs. Tell
   the maintainer at once if it did.

Anything that needs a cloud, a catalog or a phone is the maintainer's to check; say so in the pull request.

## Two devices

Two copies sync through a folder in the scratchpad, `<store>` below, that stands for the cloud.

1. Copy the build from `src-tauri/target/fast/breader.exe` into the scratchpad as `breader-one.exe`. Build again
   with a config of your own there, whose identifier is `com.olegg90.bookreader.test2`, and copy that one as
   `breader-two.exe`: copies with one identifier can't run side by side.
2. Put a sample book into `<data one>/lib`, then start the first copy:

   ```
   node .claude/skills/run-breader/start.mjs <data one> --store <store> --exe <scratchpad>/breader-one.exe
   ```

   `--store` connects the folder and turns on `folder` and `progress-sync`. It refuses a folder with files that aren't from a test. Within seconds `<store>` holds a
   `book-…` file. When it doesn't, look at the next comparison: they come at the start, after a scan that found
   books come or go, and every 10 minutes.
3. Start the second copy the same way, with `<data two>` and `breader-two.exe`. The book lands in
   `<data two>/lib`.
4. **A position** goes to the store when a book's window closes, not when the process is killed. Stop the first
   copy, start it again with the book after `<data one>`, and close the window as a reader does, from
   PowerShell: `(Get-Process -Id <number>).CloseMainWindow()`. `<store>` gets a `positions-…` file.
5. The second copy takes positions at its start: stop it, start it again, and look at `positions` in its
   `breader.json`.

The script puts an empty list of books into a new `<store>`, since the app uploads no library book to a store
that has none. To check the first upload to an empty cloud itself, delete that list while no copy runs and
connect the folder in `breader.json` (`syncStores.folder`) without `--store`, with `--with folder,progress-sync`.
