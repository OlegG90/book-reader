@AGENTS.md

## Claude Code

- Talk to the maintainer in Ukrainian; everything written into the repository stays in English.
- Step 5 of the workflow is `/code-review` against `main` for bugs and `/spec-review` against `main` for the
  repository's rules and the spec (`docs/spec.md`); step 6 is `/simplify`. Tell their sub-agents that the
  project uses no formatters.
- Sub-agents and parallel sessions never switch branches in a shared checkout; work that needs its own
  branch gets its own worktree.
- Installing tools or packages needs the maintainer's approval. The maintainer types passwords into the
  app themselves; never handle them in chat.
- When an APK is waiting to be built, watch the run the push started (`gh run watch`) rather than
  dispatching another one.
- Edit files with the Edit / Write tools, or with Python scripts written to a file and then run. Inline
  heredocs break on quotes in the code.
- SyncKit is edited only in its own repository, in a session started there. When a task here runs into
  SyncKit, keep the workaround here and draft the issue with the `synckit-steward` agent; give it the
  need as a capability, with the app's context only as an example. The maintainer's local settings deny edits
  to SyncKit's checkout and Cargo's copy of it.
- Start the desktop app for a check with the `run-breader` skill, never with `--data-dir` alone.
- Checking the desktop app: computer use knows the dev build as **Breader** (grant it by the exe path
  `src-tauri/target/debug/breader.exe`, or `target/fast` for a test copy). Windows' Click to Do
  overlay can take focus; bring the app forward again with `open_application`. The keyboard layout may be
  Ukrainian.

## Project notes (Obsidian)

The project's notes are beside the board, in `40 Проєкти/Book Reader/`:

- `Book Reader.md` is the overview and describes the current state only. After a stage or a notable change
  (a PR opened or merged, a release), update its «Стан» section, which lists the stages and pull requests.
- `Doc/` is a junction to this repository's `docs/`. Never edit the spec through it.
