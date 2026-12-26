# Working on Book Reader

Instructions for coding agents (and people) changing this repository. `CLAUDE.md` adds what is specific
to Claude Code.

## The project

Book Reader (`breader.exe`) is a compact FB2 / EPUB / PDF reader for Windows and Android. It keeps a local
library folder, reads OPDS catalogs (Calibre-Web-Automated, the Calibre Content Server) and syncs reading
progress through KOSync. It started as a fork of Simple Reader. The source of truth is
[docs/spec.md](docs/spec.md) (behaviour) together with [docs/roadmap.md](docs/roadmap.md) (stages, open
questions). The UI design and its decisions are in [docs/design/ui-refresh.md](docs/design/ui-refresh.md).

| Path | What |
|---|---|
| `src` | Frontend: TypeScript with no framework, one page (`index.html`), styles in `src/style.css` |
| `src-tauri/src` | Rust backend (Tauri 2). One crate serves Windows and Android, split with `cfg(desktop)` / `cfg(mobile)` |
| `src-tauri/src/platform_desktop.rs`, `platform_android.rs` | Platform code; both files offer the same functions |
| `src-tauri/gen/android` | Gradle project (made by `tauri android init`, kept and edited by hand: `SystemPlugin.kt`, the manifest, signing) |
| `docs` | Spec, roadmap, design |
| `samples` | Sample books for development (binary in git) |
| `scripts` | `clean.mjs`, the FB2 and PDF sample generators |
| `tools` | Programs for the reader's books, run apart from the app: `epub_repair.py` (Python, no packages; the desktop app carries it and runs it, see `src-tauri/src/tools.rs`) and its tests |
| `.github/workflows` | `ci.yml` (tests and checks), `audit.yml` (known vulnerabilities), `windows.yml` (exes), `android.yml` (APK), `release.yml` (releases) |

The reading part of the frontend (BookView, touch, appearance, layout, page labels, DOM helpers such as
`el()`, the vendored foliate-js) is the separate public package
[reader-core](https://github.com/OlegG90/reader-core), shared with Simple Reader. Change it there, not in
`node_modules`.

## Rules

- **English** for everything in the repository: code, comments, docs, commit messages, PRs.
- **The spec changes with the code.** A change in behaviour updates `docs/spec.md` (and
  `docs/roadmap.md` when a stage moves) in the same branch.
- **Write like the surrounding code:** its naming, its comment density and its style. Every function
  gets a doc comment that says what it does for the reader in plain sentences, not how.
- **No formatters.** The project uses neither `rustfmt` / `cargo fmt` nor Prettier. Running them
  rewrites files that the change never touched. Keep each file's line endings.
- **The frontend never passes file paths.** It names books by keys: a library key, a recent-book
  fingerprint, a window's current book. The backend resolves them, so book content can't make the app
  read arbitrary files.
- **Keyboard shortcuts must work in any keyboard layout.** Use `e.key` when it is a printable ASCII
  character, else, for a letter or the comma, `e.code` (see `src/keys.ts`).
- Icons come from the sprite in `index.html` via `icon(name)` (`src/icons.ts`).
- Colours, fonts and radii are tokens on `:root` in `style.css`, defined per theme (light, sepia,
  dark). Don't hard-code colours in rules.
- Never commit secrets: keystores, passwords, tokens, catalog credentials or personal book files.
- Delete or overwrite files, branches, tags or data only after the maintainer confirms.

## Workflow

Every change goes through a branch and a pull request; nothing is committed to `main` directly.

0. **Record first, then do.** The task has a ticket on the board before the first edit: `todo`, with a
   description and acceptance criteria. Set it to `progress` before starting. No ticket, no work; a small
   fix needs one line. Work found on the way gets a ticket of its own.
1. **Requirements.** Work out what is asked for, what it changes for the reader, and what is unclear.
   Compare it with the spec and with what the app already does. Ask before writing code.
2. **Sync:** `git fetch`, switch to `main`, `git pull --ff-only`. If the checkout has uncommitted
   changes, stop and ask; never stash or discard them silently. When someone else may be working in the
   same checkout, use a separate `git worktree`.
3. **Branch** from the updated `main`: `feat/…`, `fix/…`, `docs/…`, `ci/…`, `chore/…`.
4. **Implement** on that branch, with tests where logic changes (vitest next to the module, `cargo test`
   in the Rust module), and the spec updated.
5. **Review** the branch diff for bugs against the spec, and fix what the review confirms.
6. **Simplify:** a quality pass over the diff (reuse, simplification, efficiency, depth of the fix),
   with no change in behaviour.
7. **Pull request** against `main`, never against another branch. Say what changed and why, and how it
   was verified: tests, plus what was checked by hand on Windows and on the phone, and what wasn't. Note
   any breaking change, such as renamed commands or settings migrations, and list review points left out
   on purpose; `Closes #n` when there is an issue. The checks must be green; a red one is fixed, not
   bypassed.
8. **Merging is the maintainer's call.** Before anything that depends on a merge (a tag, deleting a
   branch), check that `gh pr view <n> --json state` says `MERGED` and that the commit is in `main`. After
   the merge, sync `main`, delete the branch and set the ticket to `done`.

Pull requests of Dependabot need no ticket. The maintainer merges them once the checks are green; one that
needs changes in the code gets a ticket first. On their branches the Android app is only compiled, without
the signing key, so there is no APK to install.

A milestone closes when the maintainer has walked its scenario in a real build, not when the tests pass. A
change of concept stops new tasks and goes back to the spec.

## Board

The tickets are in the maintainer's Obsidian vault, in Ukrainian: `40 Проєкти/Book Reader/Board`. The rules
of that folder are in the `AGENTS.md` beside it. Milestones there follow the stages in `docs/roadmap.md`.
Without access to the vault, say in the pull request which ticket it needs.

## Building and testing

```
npm install
npx tauri dev -- -- ../samples/alice-in-wonderland.epub   # dev app (Vite on port 1420) with a sample book; the app runs in src-tauri, so the path starts with ../
npm test                 # vitest, then cargo test
npx tsc --noEmit         # types
python -m unittest discover tools   # the tools' tests
cd src-tauri && cargo clippy --all-targets
npm run build:x64        # src-tauri/target/x86_64-pc-windows-msvc/release/breader.exe
npm run build:arm64      # src-tauri/target/aarch64-pc-windows-msvc/release/breader.exe
npm run build            # this machine's architecture
npm run build:fast       # without LTO, to try a change: src-tauri/target/fast/breader.exe
npm run clean            # removes dist and src-tauri/target
```

- **Toolchain:** Node.js, Rust (MSVC), and Visual Studio Build Tools with the C++ workload. For ARM64,
  also LLVM (`winget install LLVM.LLVM`): the TLS library (ring, under rustls) compiles C with clang, and
  `src-tauri/.cargo/config.toml` points at `C:/Program Files/LLVM`. Cargo reads that file only when it runs
  in `src-tauri`; with `--manifest-path` from the root it doesn't find clang.
- **Dev profile:** the dev app keeps its settings, positions and first library folder in
  `src-tauri/.dev-data/debug`, and another build from `target` in a folder of its own there; `npm run clean`
  leaves them. An exe copied elsewhere keeps `breader.json` next to itself, or in `%APPDATA%` if that
  folder is read-only.
- `npm run build:fast` rebuilds in seconds after an edit, `npm run build` in minutes. Try changes in the fast
  build; releases come from the full one.
- **CI** runs on every pull request: types, both test suites, clippy, `clean` with a new build of the page,
  and an audit of the dependencies.
- **Vite** watches only the page: `vite.config.ts` ignores `src-tauri`, `docs` and `samples`, and limits
  the dependency scan to `index.html`. Keep it that way, or the dev window can stay blank for a long time.
- `build.rs` writes the library list for `--version` from `Cargo.toml`/`Cargo.lock`, `package.json` and
  reader-core's `foliate-js` field.
- **Check UI changes in the running app,** on Windows and, when they touch the phone, on the phone,
  before the pull request.

### Android

- **The APK is built only in GitHub Actions** (workflow *Android*, on every push that touches the app).
  The Android SDK and NDK have no Windows-on-ARM64 builds, and the TLS library needs the NDK's clang, so
  Android compile errors show up in CI. Watch the run that the push started; don't dispatch another.
- The APK is a release build **signed with the personal release key** (repository secrets
  `ANDROID_KEYSTORE`, base64 of the `.jks` with alias `book-reader`, and `ANDROID_KEYSTORE_PASSWORD`). The
  workflow fails without them, except on Dependabot's branches, which never get the key. **Never generate a new key:** an APK signed with another key won't install
  over the app, and uninstalling wipes the app's data on the phone.
- Install with `adb install -r <apk>` (the artifact `book-reader-apk`).
- On the phone the library is `Documents/Books`, reached through *All files access*. The minimum is
  Android 11, so `minSdk` is 30.

### Tauri

The crate `tauri` and `@tauri-apps/api` must have the same minor version, and so must a plugin's crate and
its npm package (`tauri-plugin-opener` and `@tauri-apps/plugin-opener`), or the build stops. Dependabot
doesn't offer their minor updates; raise both sides in one pull request:

```
cd src-tauri && cargo update -p tauri -p tauri-build -p tauri-plugin-opener -p tauri-plugin-single-instance -p tauri-plugin-dialog
npm install @tauri-apps/api@^X.Y.Z @tauri-apps/plugin-opener@^X.Y.Z
npm install -D @tauri-apps/cli@^X.Y.Z
```

### reader-core

reader-core is consumed as `git+https://github.com/OlegG90/reader-core.git#vX.Y.Z`. To change it:

1. Open a PR in reader-core; the maintainer merges it.
2. Tag the merge commit, only after checking that the PR is `MERGED`.
3. Bump each app that uses it (this one and Simple Reader).

npm 12 (`allow-git=root` in `.npmrc`) won't move an installed git dependency to another tag, so bump it
with:

```
npm uninstall reader-core
npm install git+https://github.com/OlegG90/reader-core.git#vX.Y.Z
```

`tsconfig.json` sets `maxNodeModuleJsDepth: 3` so TypeScript reads the types of reader-core's
JavaScript (foliate-js).

### SyncKit

Sync (the stores, sign-in, the engine, the merge rules) comes from
[SyncKit](https://github.com/OlegG90/synckit), shared with PswManager and consumed by tag in
`src-tauri/Cargo.toml`. Change it there, never here: not in Cargo's git cache, not through a path
dependency, not by copying its code into the app.

When the app needs something SyncKit doesn't give:

1. Solve it in the app first, behind SyncKit's existing interfaces (a `Store` wrapper, a hook, the
   app's own code around a call), with a comment `SYNCKIT-CANDIDATE: <what is missing>`.
2. File an issue in SyncKit with the *Feature request* form. Describe the capability, not this app: no
   books, catalogs, positions or KOSync in it. Say why the API as it is does not do it, and the smallest
   form that would.
3. Don't design SyncKit's API in this repository's PRs. Once SyncKit has a tag with the change, a PR here
   bumps the tag and removes the workaround.

## Versions and releases

- The version lives only in `src-tauri/Cargo.toml`. About and `breader --version` show it, and
  Android's version code follows it.
- *Windows* (`windows.yml`) builds `breader.exe` for x64 and ARM64 on every push that touches the app
  (artifact `book-reader-windows`).
- To release:
  1. Bump the version on a branch, open a PR, and wait for the maintainer to merge it.
  2. Tag `main` with `vX.Y.Z` (annotated) and push the tag.
  3. *Release* (`release.yml`) checks that the tag matches the version, runs the tests and the builds side
     by side, and once all of them pass publishes `breader-x64.exe`, `breader-arm64.exe` and the signed
     `book-reader-android.apk` to a GitHub Release. No other workflow builds a tag.
- Tags are cut from `main` only, after the merge.
