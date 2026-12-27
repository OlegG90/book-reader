---
name: bump-dep
description: Move Book Reader to a new version of reader-core, SyncKit or Tauri, the dependencies Dependabot is told to leave alone. Use when one of them has a new version to take, or its tag was just cut.
argument-hint: "reader-core | synckit | tauri [version]"
---

# Move a dependency to a new version

For reader-core, SyncKit and Tauri's minor versions; the rest comes from Dependabot. The workflow of `AGENTS.md`
holds (ticket, branch, reviews, pull request), and its sections *Tauri*, *reader-core* and *SyncKit* have the
rules. One dependency per pull request.

## Before

1. The version now, and the one to take. For the two packages by tag:

   ```
   git ls-remote --tags https://github.com/OlegG90/reader-core.git
   git ls-remote --tags https://github.com/OlegG90/synckit.git
   ```

   The tag must exist already. Never point the app at a branch, a commit or a folder in a pull request.
2. **Every** change between the two versions, not only the last: the merged pull requests there, above all their
   *Compatibility* or breaking notes. Sort them: what the reader will notice, what the app has to change, what
   touches saved positions, files in the stores or logins. For the last three, ask the maintainer before
   going on if the release doesn't say how old data is carried over.

## reader-core

npm won't move an installed git dependency to another tag: uninstall it first, with the commands in `AGENTS.md`,
*reader-core*.

- The diff should be `package.json` and `package-lock.json`, with only reader-core's entries changed. Other packages
  that moved with it: put them back.
- Simple Reader uses the package too. When the way positions are written changes, both apps move together: say so
  to the maintainer.
- Tests run without layout. A change in pages, touch or appearance is looked at in the app: on Windows with the
  `run-breader` skill, on the phone with the APK that the push of the branch built, before the pull request.

## SyncKit

Change the `tag` in `src-tauri/Cargo.toml`, then, in `src-tauri`:

```
cargo update -p synckit
```

- In `Cargo.lock` only synckit's own entry should change, and crates it newly needs.
- `git grep SYNCKIT-CANDIDATE`: a workaround the new version makes unnecessary goes in the same pull request, with its
  tests moved to the new way.
- TLS stays rustls on ring: `cargo tree -i aws-lc-rs --target all` finds nothing. CI checks it too.
- Sync between devices is tried with the two copies of the `run-breader` skill. The real clouds and an older
  version on another device are the maintainer's to try: name both in the pull request.

## Tauri

The crates and the npm packages move together, or the build stops: the commands are in `AGENTS.md`, *Tauri*.

- `cargo tree -i zbus --target all`: once every zbus there is 6.9 or newer, the exception in
  `src-tauri/.cargo/audit.toml` goes.
- It brings new window and WebView libraries. Before the pull request, look at the app on Windows and, with the
  APK that the push of the branch built, on the phone, at the Back button too.

## After

1. `npx tsc --noEmit`, `npx vitest run`, and in `src-tauri` `cargo test` and `cargo clippy --all-targets`.
2. `docs/spec.md`, when the reader notices the change.
3. The pull request says what changes for the reader, what was tried by hand and what was not.
