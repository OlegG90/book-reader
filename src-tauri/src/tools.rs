//! The tools for the reader's books, on the desktop. One writes the reader's
//! corrections into a copy (`corrected_copy`). The other is a program run apart
//! from the app, `tools/epub_repair.py`, which is kept inside the exe and handed
//! to the reader's Python through its input, so there is no copy on the disk to
//! go stale or to be changed. See *Tools* in `docs/spec.md`.

use crate::corrected_copy::{look_up, Fate, Spot};
use crate::correction_sync;
use crate::library_cmds::{library_root, put_in_library, AddMode, LibraryBooks, Placed};
use crate::modules;
use crate::platform::Active;
use crate::store::{Correction, Store};
use crate::sync_cmds::SyncEngine;
use crate::{library, CmdResult};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tauri::{Emitter, State, Window};

const EPUB_REPAIR: &str = include_str!("../../tools/epub_repair.py");
/// The oldest Python the repair runs on; the Tools page (`src/tools-view.ts`) names it too.
const OLDEST: (u32, u32) = (3, 10);
/// A long book takes seconds; a program that takes this long hangs.
const REPAIR_TIME: Duration = Duration::from_secs(300);
const PROBE_TIME: Duration = Duration::from_secs(10);

/// The Python the repair runs with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Python {
    path: PathBuf,
    /// "3.14"
    version: String,
}

/// What a tool said when it ended.
struct Ended {
    code: Option<i32>,
    out: String,
    err: String,
}

/// Runs `python` with `args`, its input being `input`; stops it after `limit`.
/// Isolated (`-I`), so that neither the current folder nor the reader's own
/// Python setup changes what runs.
fn run(python: &Path, args: &[&std::ffi::OsStr], input: &str, limit: Duration) -> CmdResult<Ended> {
    let mut command = Command::new(python);
    command
        .args(["-I", "-X", "utf8"])
        .args(args)
        // Python's install manager answers to `python.exe` too, and would download one.
        .env("PYTHON_MANAGER_AUTOMATIC_INSTALL", "false")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window over the app.
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().map_err(|e| format!("{} doesn't start: {e}", python.display()))?;
    let (mut to, out, err) = (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let input = input.to_owned();
    // A program that ends early closes its input; what it says matters then, not this.
    std::thread::spawn(move || drop(to.write_all(input.as_bytes())));
    let (out, err) = (read_all(out), read_all(err));
    let started = Instant::now();
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) => break status,
            None if started.elapsed() > limit => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("It took too long and was stopped".into());
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    // What it started may still hold its output open: that isn't waited for long.
    let rest = |from: mpsc::Receiver<String>| from.recv_timeout(Duration::from_secs(5)).unwrap_or_default();
    Ok(Ended { code: status.code(), out: rest(out), err: rest(err) })
}

/// Reads a program's output to its end while the program runs.
fn read_all(mut from: impl Read + Send + 'static) -> mpsc::Receiver<String> {
    let (say, said) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = from.read_to_end(&mut bytes);
        let _ = say.send(String::from_utf8_lossy(&bytes).into_owned());
    });
    said
}

/// Asks a program whether it is a Python the tools can run on.
fn probe(path: &Path) -> CmdResult<Python> {
    let ended = run(path, &["-c".as_ref(), "import sys; print(*sys.version_info[:2])".as_ref()], "", PROBE_TIME)?;
    let version = python_version(&ended.out).filter(|_| ended.code == Some(0)).ok_or("That program is not Python")?;
    if version < OLDEST {
        return Err(format!("That is Python {}.{}, and the tools need {}.{} or later", version.0, version.1, OLDEST.0, OLDEST.1));
    }
    Ok(Python { path: path.into(), version: format!("{}.{}", version.0, version.1) })
}

/// "3 14" as numbers.
fn python_version(said: &str) -> Option<(u32, u32)> {
    let mut numbers = said.split_whitespace().map(str::parse);
    match (numbers.next(), numbers.next(), numbers.next()) {
        (Some(Ok(major)), Some(Ok(minor)), None) => Some((major, minor)),
        _ => None,
    }
}

/// Where a Python may be: what its installers wrote in the registry, then PATH.
fn candidates() -> Vec<PathBuf> {
    let mut found = Vec::new();
    #[cfg(windows)]
    {
        use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
        for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            let Ok(core) = winreg::RegKey::predef(hive).open_subkey(r"Software\Python\PythonCore") else { continue };
            for tag in core.enum_keys().flatten() {
                let Ok(at) = core.open_subkey(format!(r"{tag}\InstallPath")) else { continue };
                if let Ok(exe) = at.get_value::<String, _>("ExecutablePath") {
                    found.push(PathBuf::from(exe));
                }
            }
        }
    }
    let name = if cfg!(windows) { "python.exe" } else { "python3" };
    // Never a folder relative to the current one: it could hold anything.
    let path = std::env::var_os("PATH").unwrap_or_default();
    found.extend(std::env::split_paths(&path).filter(|dir| dir.is_absolute()).map(|dir| dir.join(name)));
    found.retain(|exe| exe.exists());
    found
}

/// The Python to run the tools with: the one the reader picked while it works,
/// else the first one found.
fn find_python(store: &Store) -> Option<Python> {
    let picked = store.read(|s| s.python.clone());
    picked.into_iter().chain(candidates()).find_map(|path| probe(&path).ok())
}

/// The Python the tools run with, for the Tools page; `None` when there is none.
#[tauri::command(async)]
pub(crate) fn tools_python(store: State<Store>) -> CmdResult<Option<Python>> {
    store.read(|s| modules::require(s, modules::id::TOOLS))?;
    Ok(find_python(&store))
}

/// Has the reader pick the Python to run the tools with; `None` when they cancel.
#[tauri::command(async)]
pub(crate) fn pick_python(window: Window, store: State<Store>) -> CmdResult<Option<Python>> {
    store.read(|s| modules::require(s, modules::id::TOOLS))?;
    let Some(path) = Active::pick_program(&window)? else { return Ok(None) };
    // Any other program would start just to be asked.
    if !is_python(&path) {
        return Err("That program is not Python: choose python.exe".into());
    }
    let python = probe(&path)?;
    store.update(|s| s.python = Some(path)).map_err(|e| e.to_string())?;
    Ok(Some(python))
}

/// Whether a file is named like Python: `python.exe`, `python3.12.exe`. `pythonw.exe` says nothing back.
fn is_python(path: &Path) -> bool {
    let name = crate::paths::file_name(path).to_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    name.strip_prefix("python").is_some_and(|version| version.chars().all(|c| c.is_ascii_digit() || c == '.'))
}

/// What the repair says about a book: how many of its paragraphs are broken,
/// and whether that is enough to repair it.
#[derive(Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Report {
    /// "broken", "repaired" or "sound"; an "error" is never handed on.
    status: String,
    /// Why there is nothing to repair.
    reason: String,
    paragraphs: u32,
    broken: u32,
}

/// Runs the repair on the EPUB `book`: into the new file `target`, or with none only to look.
fn epub_repair(python: &Path, book: &Path, target: Option<&Path>) -> CmdResult<Report> {
    let mut args = vec!["-".as_ref(), "--json".as_ref()];
    match target {
        Some(target) => args.extend([book.as_os_str(), target.as_os_str()]),
        None => args.extend(["--check".as_ref(), book.as_os_str()]),
    }
    let ended = run(python, &args, EPUB_REPAIR, REPAIR_TIME)?;
    match (ended.code, serde_json::from_str::<Report>(&ended.out)) {
        // 3: nothing to repair.
        (Some(0 | 3), Ok(report)) => Ok(report),
        (_, Ok(report)) if !report.reason.is_empty() => Err(report.reason),
        // Python's own error: its last line says what it is.
        _ => Err(ended.err.trim().lines().last().unwrap_or("The repair ended without a word").into()),
    }
}

/// The library EPUB `key` and the Python to repair it with.
fn ready(store: &Store, books: &LibraryBooks, key: &str) -> CmdResult<(PathBuf, Python)> {
    store.read(|s| modules::require(s, modules::id::TOOLS))?;
    let entry = books.entry(key)?;
    if entry.extension() != Some("epub") {
        return Err("Only an EPUB can be repaired".into());
    }
    let path = entry.absolute(&library_root(store)?);
    let python = find_python(store).ok_or_else(|| {
        format!("It needs Python {}.{} or later, which was not found on this computer. See Tools.", OLDEST.0, OLDEST.1)
    })?;
    Ok((path, python))
}

/// Looks whether a library book needs the repair; changes nothing.
#[tauri::command(async)]
pub(crate) fn check_epub(store: State<Store>, books: State<LibraryBooks>, key: String) -> CmdResult<Report> {
    let (book, python) = ready(&store, &books, &key)?;
    epub_repair(&python.path, &book, None)
}

/// Repairs a library book into a new one, put in the library beside it, and
/// returns the new one's key. The book itself stays as it is.
#[tauri::command(async)]
pub(crate) fn repair_epub(window: Window, store: State<Store>, books: State<LibraryBooks>, key: String) -> CmdResult<String> {
    let (book, python) = ready(&store, &books, &key)?;
    let added = repair_into_library(&store, &books, &book, &python)?;
    let _ = window.emit("library-updated", ());
    Ok(added)
}

/// Has `write` make a fixed copy outside the library, and moves it in once it is
/// whole: a tool that fails or is stopped leaves nothing there.
fn copy_into_library(store: &Store, books: &LibraryBooks, extension: &str, write: impl FnOnce(&Path) -> CmdResult<()>) -> CmdResult<Placed> {
    let work = WorkDir::new()?;
    let copy = work.0.join(format!("fixed.{extension}"));
    write(&copy)?;
    if !library::read_book(&copy).map_err(|e| e.to_string())?.1.book.repaired {
        return Err("The fixed copy came out without its mark".into());
    }
    put_in_library(store, books, &copy, AddMode::Move)
}

/// Puts the repaired copy of `book` in the library and returns its key.
fn repair_into_library(store: &Store, books: &LibraryBooks, book: &Path, python: &Python) -> CmdResult<String> {
    let placed = copy_into_library(store, books, "epub", |copy| {
        let report = epub_repair(&python.path, book, Some(copy))?;
        if report.status == "repaired" { Ok(()) } else { Err(report.reason) }
    })?;
    Ok(placed.added.path)
}

/// The library book `key`: its file, its fingerprint and what the reader noted to correct in it.
fn noted(store: &Store, books: &LibraryBooks, key: &str) -> CmdResult<(PathBuf, String, Vec<Correction>)> {
    store.read(|s| modules::require(s, modules::id::TOOLS))?;
    let entry = books.entry(key)?;
    let corrections = store.read(|s| s.corrections.get(&entry.fingerprint).cloned().unwrap_or_default());
    Ok((entry.absolute(&library_root(store)?), entry.fingerprint, corrections))
}

/// Looks which of a library book's corrections can go into its text; changes nothing.
#[tauri::command(async)]
pub(crate) fn check_corrections(store: State<Store>, books: State<LibraryBooks>, key: String, spots: Vec<Spot>) -> CmdResult<std::collections::HashMap<String, Fate>> {
    let (book, _, corrections) = noted(&store, &books, &key)?;
    Ok(look_up(&book, &corrections, &spots).map_err(|e| e.to_string())?.fates.into_iter().collect())
}

/// Writes a library book's corrections into a new copy, put in the library
/// beside it, and returns the copy's key. The book itself stays as it is, with
/// its corrections.
#[tauri::command(async)]
pub(crate) fn apply_corrections(window: Window, store: State<Store>, books: State<LibraryBooks>, engine: State<SyncEngine>, key: String, spots: Vec<Spot>) -> CmdResult<String> {
    let added = correct_into_library(&store, &books, &key, &spots)?;
    engine.request_corrections();
    let _ = window.emit("library-updated", ());
    Ok(added)
}

/// Puts the corrected copy in the library, notes which corrections it has in
/// its text, and returns its key.
fn correct_into_library(store: &Store, books: &LibraryBooks, key: &str, spots: &[Spot]) -> CmdResult<String> {
    let (book, fingerprint, mut corrections) = noted(store, books, key)?;
    let corrected = look_up(&book, &corrections, spots).map_err(|e| e.to_string())?;
    corrections.retain(|c| corrected.fates.iter().any(|(id, fate)| *id == c.id && *fate == Fate::Ready));
    if corrections.is_empty() {
        return Err("None of the corrections was found in the book's text".into());
    }
    let placed = copy_into_library(store, books, corrected.extension, |copy| corrected.write(&book, copy).map_err(|e| e.to_string()))?;
    store.update(|s| correction_sync::written_in(s, &fingerprint, &placed.fingerprint, &corrections)).map_err(|e| e.to_string())?;
    Ok(placed.added.path)
}

/// A folder of its own for one run of a tool, gone with what is left in it when dropped.
struct WorkDir(PathBuf);

impl WorkDir {
    /// Makes a new one among the temporary files.
    fn new() -> CmdResult<Self> {
        let dir = std::env::temp_dir().join(format!("breader-{:016x}", rand::random::<u64>()));
        std::fs::create_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(Self(dir))
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::State as Kept;
    use std::fs;

    /// The Python on this computer; the tests that need one are skipped without it.
    fn python() -> Option<Python> {
        let found = candidates().iter().find_map(|path| probe(path).ok());
        if found.is_none() {
            eprintln!("skipped: no Python here");
        }
        found
    }

    /// An EPUB whose every sentence is cut in two paragraphs, or in none.
    fn epub(path: &Path, cut: bool) {
        let between = if cut { "</p><p>" } else { " " };
        let text: String = (1..=60)
            .map(|n| format!("<p>Рядок номер {n} починає довге речення цієї книжки і йде далі{between}до самого свого кінця, де нарешті стоїть крапка номер {n}.</p>"))
            .collect();
        let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
        for (name, content) in [
            ("mimetype", "application/epub+zip".to_string()),
            ("META-INF/container.xml", r#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0"><rootfiles><rootfile full-path="book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#.into()),
            ("book.opf", r#"<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Книжка</dc:title><dc:creator>Автор</dc:creator><dc:identifier id="id">x</dc:identifier><dc:language>uk</dc:language></metadata><manifest><item id="t" href="text.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="t"/></spine></package>"#.into()),
            ("text.xhtml", format!(r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>x</title></head><body>{text}</body></html>"#)),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(content.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    /// A library folder and the app's state for it.
    fn library(dir: &Path) -> (Store, LibraryBooks, PathBuf) {
        let root = dir.join("Бібліотека");
        fs::create_dir(&root).unwrap();
        let store = Store::load(dir.join("breader.json"));
        store.update(|s: &mut Kept| s.library = Some(root.clone())).unwrap();
        (store, LibraryBooks::default(), root)
    }

    #[test]
    fn a_corrected_copy_lands_beside_the_book() {
        let dir = tempfile::tempdir().unwrap();
        let (store, books, root) = library(dir.path());
        let made = dir.path().join("book.fb2");
        fs::write(&made, "<FictionBook><description><title-info><book-title>Книга</book-title></title-info></description><body><section><p>Одна помлка тут.</p></section></body></FictionBook>").unwrap();
        let book = put_in_library(&store, &books, &made, AddMode::Move).unwrap();
        let (path, fingerprint) = (book.added.path, book.fingerprint);
        let entry = library::Entry { path: path.clone(), size: 0, modified: 0, fingerprint: fingerprint.clone(), book: Default::default(), cover: None, added: 0 };
        books.replace(vec![entry], &root);
        let slip = |id: &str, text: &str| Correction { id: id.into(), text: text.into(), fix: "помилка".into(), changed: 5, ..Default::default() };
        store.update(|s| drop(s.corrections.insert(fingerprint.clone(), vec![slip("a", "помлка"), slip("b", "нема")]))).unwrap();
        let spots: Vec<Spot> = serde_json::from_str(r#"[{"id":"a","changed":5,"file":null,"offset":4,"total":14},{"id":"b","changed":5,"file":null,"offset":null,"total":14}]"#).unwrap();

        let key = correct_into_library(&store, &books, &path, &spots).unwrap();
        assert_ne!(key, path);
        assert!(fs::read_to_string(library::join(&root, &key)).unwrap().contains("<p>Одна помилка тут.</p>"));
        assert!(fs::read_to_string(library::join(&root, &path)).unwrap().contains("помлка"), "the book stays");
        let copy = library::read_book(&library::join(&root, &key)).unwrap().0;
        store.read(|s| {
            assert_eq!(s.corrections[&fingerprint].len(), 2, "with its corrections");
            assert_eq!(s.removed_corrections.keys().cloned().collect::<Vec<_>>(), [format!("{copy}/a")]);
        });
        assert!(correct_into_library(&store, &books, &path, &spots[1..]).is_err(), "nothing to write");
    }

    #[test]
    fn python_says_its_version() {
        assert_eq!(python_version("3 14\r\n"), Some((3, 14)));
        assert_eq!(python_version("Python was not found"), None);
        assert_eq!(python_version(""), None);
    }

    #[test]
    fn only_python_is_asked() {
        for name in ["python.exe", "Python.EXE", "python3.exe", "python3.12.exe", "python3"] {
            assert!(is_python(Path::new(name)), "{name}");
        }
        for name in ["pythonw.exe", "notepad.exe", "python-3.14-setup.exe", "py.exe"] {
            assert!(!is_python(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn a_broken_book_gets_a_repaired_copy_beside_it() {
        let Some(python) = python() else { return };
        let dir = tempfile::tempdir().unwrap();
        let (store, books, root) = library(dir.path());
        let book = root.join("Книжка.epub");
        epub(&book, true);
        let before = fs::read(&book).unwrap();

        let report = epub_repair(&python.path, &book, None).unwrap();
        assert_eq!((report.status.as_str(), report.paragraphs, report.broken), ("broken", 120, 60));
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);

        let key = repair_into_library(&store, &books, &book, &python).unwrap();
        assert_eq!(fs::read(&book).unwrap(), before);
        let (_, copy) = library::read_book(&library::join(&root, &key)).unwrap();
        assert!(copy.book.repaired);
        assert_eq!(copy.book.title, "Книжка");
    }

    #[test]
    fn a_sound_book_is_left_alone() {
        let Some(python) = python() else { return };
        let dir = tempfile::tempdir().unwrap();
        let (store, books, root) = library(dir.path());
        let book = root.join("Книжка.epub");
        epub(&book, false);
        let report = epub_repair(&python.path, &book, None).unwrap();
        assert_eq!(report.status, "sound");
        assert!(repair_into_library(&store, &books, &book, &python).unwrap_err().contains("whole"));
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    }

    #[test]
    fn a_file_that_is_no_book_says_why() {
        let Some(python) = python() else { return };
        let dir = tempfile::tempdir().unwrap();
        let book = dir.path().join("x.epub");
        fs::write(&book, "not a book").unwrap();
        assert!(epub_repair(&python.path, &book, None).unwrap_err().contains("cannot be read"));
    }

    #[test]
    fn only_a_library_epub_with_the_module_on_is_repaired() {
        let dir = tempfile::tempdir().unwrap();
        let (store, books, root) = library(dir.path());
        let entries = ["a.epub", "b.fb2"].map(|name| library::Entry {
            path: name.into(),
            size: 0,
            modified: 0,
            fingerprint: name.into(),
            book: Default::default(),
            cover: None,
            added: 0,
        });
        books.replace(entries.into(), &root);
        assert!(ready(&store, &books, "b.fb2").unwrap_err().contains("Only an EPUB"));
        assert!(ready(&store, &books, "../a.epub").unwrap_err().contains("no longer in the library"));
        store.update(|s| {
            s.settings.insert("disabledModules".into(), serde_json::json!([modules::id::TOOLS]));
        })
        .unwrap();
        assert!(ready(&store, &books, "a.epub").unwrap_err().contains("Tools"));
    }

    #[test]
    fn a_program_that_hangs_is_stopped() {
        let Some(python) = python() else { return };
        let started = Instant::now();
        let ended = run(&python.path, &["-c".as_ref(), "import time; time.sleep(60)".as_ref()], "", Duration::from_millis(300));
        assert!(ended.is_err_and(|e| e.contains("too long")));
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn a_picked_python_that_is_gone_gives_way_to_one_found() {
        let Some(python) = python() else { return };
        let dir = tempfile::tempdir().unwrap();
        let (store, ..) = library(dir.path());
        store.update(|s| s.python = Some(dir.path().join("python.exe"))).unwrap();
        assert_eq!(find_python(&store), Some(python));
    }
}
