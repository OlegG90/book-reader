//! Starting while another app (MediaHub) has the library: it can close that
//! app and go on.

use plugin_books::{Holder, Launch, Taken};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::AppHandle;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

/// How long an app may take to close after it was asked to.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(10);
const CHECK_INTERVAL: Duration = Duration::from_millis(100);
/// How long a Book Reader that just closed may still have the library.
const OWN_CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// What later starts asked to open before the library was open here.
static WAITING: Mutex<Vec<Launch>> = Mutex::new(Vec::new());

/// Opens the library and the first window. While another app has the library,
/// asks the reader whether to close that app; a no ends this one.
pub fn start(app: AppHandle, launch: Launch, data_dir: Option<PathBuf>) {
    match start_library(&app, &data_dir) {
        Ok(()) => open(&app, launch),
        Err(Taken(holder)) => {
            let name = name(holder.as_ref());
            app.dialog()
                .message(format!("{name} is open and has your library. Only one app at a time can use it."))
                .title("Book Reader")
                .buttons(MessageDialogButtons::OkCancelCustom(format!("Close {name}"), "Cancel".into()))
                .show(move |close| {
                    if !close {
                        return app.exit(0);
                    }
                    match take_over(&app, &data_dir) {
                        Ok(()) => open(&app, launch),
                        Err(reason) => give_up(app, &reason),
                    }
                });
        }
    }
}

/// Opens the library. A Book Reader that is just ending isn't asked about: it
/// lets go by itself.
fn start_library(app: &AppHandle, data_dir: &Option<PathBuf>) -> Result<(), Taken> {
    let start = Instant::now();
    let me = std::env::current_exe().ok();
    loop {
        match plugin_books::start(app, data_dir.as_deref()) {
            Err(Taken(Some(holder))) if Some(&holder.exe) == me.as_ref() && start.elapsed() < OWN_CLOSE_TIMEOUT => {
                std::thread::sleep(CHECK_INTERVAL);
            }
            started => return started,
        }
    }
}

/// Opens what a later start asked for: now, or once the library is open here.
pub fn open_later(app: &AppHandle, launch: Launch) {
    let mut waiting = WAITING.lock().unwrap();
    if !plugin_books::is_started(app) {
        return waiting.push(launch);
    }
    drop(waiting);
    let _ = plugin_books::open_or_focus(app, launch);
}

/// Closes the app that has the library, and opens the library here.
fn take_over(app: &AppHandle, data_dir: &Option<PathBuf>) -> Result<(), String> {
    let start = Instant::now();
    let mut asked: Option<Holder> = None;
    loop {
        let holder = match plugin_books::start(app, data_dir.as_deref()) {
            Ok(()) => return Ok(()),
            Err(Taken(holder)) => holder,
        };
        if start.elapsed() > CLOSE_TIMEOUT {
            return Err(format!("{} did not close. Close it yourself, then start Book Reader again.", name(holder.as_ref())));
        }
        if holder.is_some() && holder != asked {
            if let Some(Holder { app, exe }) = &holder {
                Command::new(exe).arg("--quit").spawn().map_err(|e| format!("{app}: {e}"))?;
            }
            asked = holder;
        }
        std::thread::sleep(CHECK_INTERVAL);
    }
}

fn open(app: &AppHandle, launch: Launch) {
    if let Err(e) = plugin_books::open_or_focus(app, launch) {
        return give_up(app.clone(), &e.to_string());
    }
    let waiting = std::mem::take(&mut *WAITING.lock().unwrap());
    for launch in waiting {
        let _ = plugin_books::open_or_focus(app, launch);
    }
}

/// Says why Book Reader can't start, and ends it.
fn give_up(app: AppHandle, reason: &str) {
    app.dialog().message(reason).title("Book Reader can't start").kind(MessageDialogKind::Error).show(move |_| app.exit(1));
}

fn name(holder: Option<&Holder>) -> String {
    holder.map_or_else(|| "Another app".into(), |holder| holder.app.clone())
}
