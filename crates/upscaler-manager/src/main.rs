// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Upscaler Manager (Rust). Slint user interface; the logic lives in `upscaler-core`.
//!
//! Renderer: the winit backend with the femtovg (OpenGL ES) renderer, which is what Steam Deck,
//! Bazzite and most desktops can run well. If that cannot start (no GL, broken driver, a VM)
//! the app starts itself again with Slint's software renderer. `--software` or
//! `SLINT_BACKEND=winit-software` force it.

// No console window beside the app on Windows; commands use the terminal they came from.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod cli;
mod errors;
#[cfg(feature = "screenshots")]
mod fixture;
mod gaming;
mod glue;
mod input;
mod model;
mod nav;
mod pad;
mod page;
mod pick;
mod plan;
#[cfg(feature = "screenshots")]
mod screenshots;
mod selfupdate;
mod worker;
mod writer;

slint::include_modules!();

use slint::ComponentHandle;

pub fn log_line(s: &str) {
    upscaler_core::log!("{s}");
}

/// A windowed program starts without the terminal's output: take it from the parent.
/// Output that is redirected to a file or another program is not affected.
#[cfg(windows)]
fn attach_console() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(process: u32) -> i32;
        fn GetStdHandle(which: u32) -> *mut std::ffi::c_void;
    }
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    // SAFETY: plain calls with constant arguments, before any other thread is started.
    unsafe {
        if GetStdHandle(STD_OUTPUT_HANDLE).is_null() {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if cli::is_command(&args) {
        #[cfg(windows)]
        attach_console();
        std::process::exit(cli::run(&args));
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "Upscaler Manager {}\n\nOptions:\n  --software   use the software renderer\n  -h, --help   show this text\n\nRun with a command (scan, info, health, install, ...) for the command line; `UpscalerManager help` lists them.",
            app::app_version()
        );
        return;
    }
    if args.iter().any(|a| a == "--software") && std::env::var_os("SLINT_BACKEND").is_none() {
        // SAFETY: nothing else is running yet, so no other thread reads the environment.
        unsafe { std::env::set_var("SLINT_BACKEND", "winit-software") };
    }

    // The picture mode never sees the real home folder: it gets a made-up one.
    #[cfg(feature = "screenshots")]
    // `--fixture` runs the ordinary app on the same made-up library, for trying it by hand.
    let fake_home = args
        .iter()
        .any(|a| a == "--screenshots" || a == "--fixture")
        .then(|| {
            let home = std::env::temp_dir().join(format!("um-screenshots-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&home);
            if let Err(e) = fixture::enter_fake_home(&home, args.iter().any(|a| a == "--fixture")) {
                eprintln!("cannot build the fixture: {e}");
                std::process::exit(1);
            }
            home
        });

    // Everything the app logs goes to a file: it is usually started from a launcher or Steam's
    // Gaming Mode, where nobody sees the terminal.
    upscaler_core::logfile::install(false);

    let ui = match std::panic::catch_unwind(AppWindow::new) {
        Ok(Ok(ui)) => ui,
        other => {
            retry_in_software(&format!("{:?}", other.err().map(|_| "panic")));
            return;
        }
    };

    let mut state = app::App::new(&ui);
    input::watch_focus(&ui);
    state.attach_gamepad(input::start());
    app::install(state);
    wire(&ui);
    keep_desktop_entry(&args);
    // Held until the window closes.
    let _scale = gaming::keep_readable(&ui);

    #[cfg(feature = "screenshots")]
    if let Some(i) = args.iter().position(|a| a == "--screenshots") {
        let dir = args
            .get(i + 1)
            .cloned()
            .unwrap_or_else(|| "screenshots".into());
        app::with_app(|a| a.start());
        screenshots::run(&ui, std::path::PathBuf::from(dir));
        if let Some(home) = fake_home {
            let _ = std::fs::remove_dir_all(home);
        }
        return;
    }

    app::with_app(|a| a.start());

    let ran = ui.run();
    app::with_app(|a| a.finish_writes());
    if let Err(e) = ran {
        retry_in_software(&e.to_string());
    }
}

/// Makes sure the app has a launcher entry and icon (Linux). Only for a binary that was
/// unpacked from a release: a build under `target/` would leave an entry pointing at a
/// build folder, and the screenshot mode must not touch the real home folder at all.
fn keep_desktop_entry(args: &[String]) {
    if args.iter().any(|a| a == "--screenshots") || !cfg!(target_os = "linux") {
        return;
    }
    let from_build_tree = std::env::current_exe()
        .map(|exe| exe.components().any(|c| c.as_os_str() == "target"))
        .unwrap_or(true);
    if from_build_tree {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("ui:desktop-entry".into())
        .spawn(|| {
            upscaler_core::desktop::ensure_installed();
        });
}

fn wire(ui: &AppWindow) {
    ui.window().on_close_requested(|| {
        let mut close = true;
        app::with_app(|a| close = a.request_close());
        if close {
            slint::CloseRequestResponse::HideWindow
        } else {
            slint::CloseRequestResponse::KeepWindowShown
        }
    });
    let nav = ui.global::<Nav>();
    nav.on_key(|text, shift| {
        app::with_app(|a| a.key(&text, shift));
    });
    nav.on_activate(|id| {
        app::with_app(|a| a.click(id));
    });
    nav.on_focused(|id| {
        app::with_app(|a| a.focused(id));
    });
    nav.on_dismiss(|| {
        app::with_app(|a| a.dismiss());
    });
    nav.on_search_edited(|text| {
        app::with_app(|a| a.set_search(&text));
    });
    ui.global::<Filters>().on_hidden_changed(|n| {
        let _ = slint::invoke_from_event_loop(move || {
            app::with_app(|a| a.set_filters_hidden(n.max(0) as usize));
        });
    });
    // Reported while the window is being updated, when the app is busy: queued, or it is lost.
    ui.on_grid_columns(|n| {
        let _ = slint::invoke_from_event_loop(move || {
            app::with_app(|a| a.set_columns(n.max(1) as usize));
        });
    });
}

/// The GL renderer did not start. Run again with the software renderer, once.
fn retry_in_software(why: &str) {
    if std::env::var("SLINT_BACKEND").is_ok_and(|v| v.contains("software")) {
        eprintln!("Upscaler Manager could not open a window: {why}");
        std::process::exit(1);
    }
    eprintln!("The graphics renderer did not start ({why}). Trying the software renderer.");
    match std::env::current_exe().and_then(|exe| {
        std::process::Command::new(exe)
            .args(std::env::args().skip(1))
            .env("SLINT_BACKEND", "winit-software")
            .status()
    }) {
        Ok(s) => std::process::exit(s.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("Could not start again: {e}");
            std::process::exit(1);
        }
    }
}
