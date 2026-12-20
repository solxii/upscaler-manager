// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Upscaler Manager (Rust). Slint user interface; the logic lives in `upscaler-core`.
//!
//! Renderer: the winit backend with the femtovg (OpenGL ES) renderer, which is what Steam Deck,
//! Bazzite and most desktops can run well. If that cannot start (no GL, broken driver, a VM)
//! the app starts itself again with Slint's software renderer. `--software` or
//! `SLINT_BACKEND=winit-software` force it.

mod app;
mod cli;
mod input;
mod model;
mod nav;
mod sample;
#[cfg(feature = "screenshots")]
mod screenshots;

slint::include_modules!();

use slint::ComponentHandle;

pub fn log_line(s: &str) {
    upscaler_core::log!("{s}");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if cli::is_command(&args) {
        std::process::exit(cli::run(&args));
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "Upscaler Manager {}\n\nOptions:\n  --software   use the software renderer\n  -h, --help   show this text",
            env!("CARGO_PKG_VERSION")
        );
        return;
    }
    if args.iter().any(|a| a == "--software") && std::env::var_os("SLINT_BACKEND").is_none() {
        // SAFETY: nothing else is running yet, so no other thread reads the environment.
        unsafe { std::env::set_var("SLINT_BACKEND", "winit-software") };
    }

    let ui = match std::panic::catch_unwind(AppWindow::new) {
        Ok(Ok(ui)) => ui,
        other => {
            retry_in_software(&format!("{:?}", other.err().map(|_| "panic")));
            return;
        }
    };

    let mut state = app::App::new(&ui);
    state.attach_gamepad(input::start());
    app::install(state);
    wire(&ui);

    #[cfg(feature = "screenshots")]
    if let Some(i) = args.iter().position(|a| a == "--screenshots") {
        let dir = args
            .get(i + 1)
            .cloned()
            .unwrap_or_else(|| "screenshots".into());
        screenshots::run(&ui, std::path::PathBuf::from(dir));
        return;
    }

    if let Err(e) = ui.run() {
        retry_in_software(&e.to_string());
    }
}

fn wire(ui: &AppWindow) {
    let nav = ui.global::<Nav>();
    nav.on_key(|text, shift| {
        app::with_app(|a| a.key(&text, shift));
    });
    nav.on_activate(|id| {
        app::with_app(|a| a.click(id));
    });
    nav.on_search_edited(|text| {
        app::with_app(|a| a.set_search(&text));
    });
    ui.on_grid_columns(|n| {
        app::with_app(|a| a.set_columns(n.max(1) as usize));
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
