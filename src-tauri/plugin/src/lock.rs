//! One app at a time works with the library's state: Book Reader, or another
//! app with the library inside. Two would write over each other's changes.
//! Whoever has it holds `breader.lock` beside the state file open; Windows
//! lets go of it when the process ends, however it ends. MediaHub keeps the
//! same kind of file for its own sections.

use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// An app that has the library, as the others see it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Holder {
    /// The app's name, for the reader.
    pub app: String,
    /// What to start with `--quit` to close it.
    pub exe: PathBuf,
}

/// Another app has the library; which one isn't known when it hasn't written
/// its name yet.
#[derive(Debug)]
pub struct Taken(pub Option<Holder>);

/// Holds the library while it lives.
#[derive(Debug)]
pub(crate) struct Lock(#[allow(dead_code)] Option<File>);

impl Lock {
    /// Takes the lock file for `me`, or says who has it. Where the file can't
    /// be made (a read-only folder, a full disk) the state can't be saved
    /// either, so the library opens without it.
    pub(crate) fn take(path: &Path, me: &Holder) -> Result<Self, Taken> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match open_alone(path) {
            Ok(mut file) => {
                // Without the name the others still see that it is held.
                let _ = file.set_len(0).and_then(|()| file.write_all(&serde_json::to_vec(me)?));
                Ok(Lock(Some(file)))
            }
            Err(e) if is_held(&e) => Err(Taken(holder(path))),
            Err(_) => Ok(Lock(None)),
        }
    }
}

fn holder(path: &Path) -> Option<Holder> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Opens the file for writing; until it is closed others may only read it.
#[cfg(windows)]
fn open_alone(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    OpenOptions::new().write(true).create(true).truncate(false).share_mode(FILE_SHARE_READ).open(path)
}

#[cfg(windows)]
fn is_held(error: &io::Error) -> bool {
    const ERROR_SHARING_VIOLATION: i32 = 32;
    error.raw_os_error() == Some(ERROR_SHARING_VIOLATION)
}

/// Elsewhere no other app has the library: a phone's is the app's own.
#[cfg(not(windows))]
fn open_alone(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create(true).truncate(false).open(path)
}

#[cfg(not(windows))]
fn is_held(_error: &io::Error) -> bool {
    false
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn one_app_has_the_library_until_it_ends() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("breader.lock");
        let app = |name: &str| Holder { app: name.into(), exe: format!("{name}.exe").into() };
        let first = Lock::take(&path, &app("MediaHub")).unwrap();
        let Err(Taken(holder)) = Lock::take(&path, &app("Book Reader")) else { panic!("it is not held") };
        assert_eq!(holder, Some(app("MediaHub")));
        drop(first);
        Lock::take(&path, &app("Book Reader")).unwrap();
    }
}
