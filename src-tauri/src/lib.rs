//! Book Reader's shell: the command line, the single running copy and the
//! first window. The reader itself is the plugin in `plugin`.

#[cfg(desktop)]
mod cli;
#[cfg(desktop)]
#[cfg_attr(not(windows), path = "console_stdout.rs")]
mod console;
#[cfg(desktop)]
mod takeover;
#[cfg(desktop)]
mod version;

#[cfg(desktop)]
use cli::Command;
use plugin_books::Launch;
#[cfg(desktop)]
use plugin_books::{register, Listing};
#[cfg(desktop)]
use std::path::Path;
#[cfg(mobile)]
use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // The desktop app takes a book and options on the command line.
    #[cfg(desktop)]
    let (launch, data_dir, quitting) = {
        let cwd = std::env::current_dir().unwrap_or_default();
        match cli::parse(std::env::args().skip(1), &cwd) {
            Command::Open { launch, data_dir } => (launch, data_dir, false),
            Command::Quit => (Launch::default(), None, true),
            other => std::process::exit(run_command(other)),
        }
    };
    #[cfg(mobile)]
    let launch = Launch::default();

    let builder = tauri::Builder::default();
    // Must come first: a second launch hands its arguments to this process and exits.
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, argv, cwd| {
        match cli::parse(argv.into_iter().skip(1), Path::new(&cwd)) {
            Command::Open { launch, .. } => takeover::open_later(app, launch),
            Command::Quit => plugin_books::quit(app),
            _ => {}
        }
    }));
    plugin_books::platform_plugins(builder)
        .plugin(tauri_plugin_opener::init())
        .plugin(plugin_books::init())
        .on_window_event(plugin_books::on_window_event)
        .setup(move |app| {
            #[cfg(desktop)]
            if quitting {
                // Nothing to close: a running copy would have been told, and this one ended.
                std::process::exit(0);
            }
            // Loaded here, in the one running app: a second launch hands over
            // its file and exits before setup, so it never touches the data file.
            // On Android the app's private storage keeps the state.
            #[cfg(mobile)]
            let data_dir = Some(app.path().app_data_dir()?);
            #[cfg(mobile)]
            {
                plugin_books::start(app.handle(), data_dir.as_deref()).map_err(|_| "another app has the library")?;
                plugin_books::open_or_focus(app.handle(), launch)?;
            }
            #[cfg(desktop)]
            takeover::start(app.handle().clone(), launch, data_dir);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Book Reader");
}

/// Runs a command that doesn't open a window; returns the exit code.
#[cfg(desktop)]
fn run_command(command: Command) -> i32 {
    match command {
        Command::Help => report(Ok(()), cli::USAGE),
        Command::PrintLibrary { json, data_dir } => match Listing::read(&plugin_books::state_file(data_dir.as_deref())) {
            Ok(listing) => report(Ok(()), &if json { listing.json() } else { listing.text() }),
            Err(e) => report(Err(std::io::Error::other(e)), ""),
        },
        Command::Version => report(Ok(()), &version::text(tauri::webview_version().ok().as_deref())),
        Command::Invalid(message) => {
            console::print(&format!("{message}\n\n{}", cli::USAGE));
            2
        }
        Command::Register => report(
            std::env::current_exe().and_then(|exe| register::register(&exe)),
            &format!(
                "Book Reader is registered for {}.\nIf another app still opens them, right-click a file > Open with > \
                 Choose another app > Book Reader, and tick \"Always\".",
                register::extensions().join(", ")
            ),
        ),
        Command::Unregister => report(register::unregister(), "Book Reader is no longer registered for any file types."),
        Command::Open { .. } | Command::Quit => unreachable!("handled by run()"),
    }
}

#[cfg(desktop)]
fn report(result: std::io::Result<()>, success: &str) -> i32 {
    match result {
        Ok(()) => {
            console::print(success);
            0
        }
        Err(e) => {
            console::print(&format!("Failed: {e}"));
            1
        }
    }
}
