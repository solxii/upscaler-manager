// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Developer tool: `UpscalerManager --screenshots DIR` renders the main screens to PNG files
//! so they can be compared with the design mockups. Built only with `--features screenshots`.
//! Run it on a display (Xvfb works): `SLINT_BACKEND=winit-software` keeps it independent of GL.

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use slint::{ComponentHandle, PhysicalSize};

use crate::app::{Command, View, with_app};
use crate::nav::{Dir, ids};
use crate::{AppWindow, app::App};

struct Step {
    name: &'static str,
    size: (u32, u32),
    setup: fn(&mut App),
}

fn open_menu_and_pick(a: &mut App, drop: i32, downs: usize) {
    a.debug_focus(drop);
    a.command(Command::Activate);
    for _ in 0..downs {
        a.command(Command::Move(Dir::Down));
    }
}

const STEPS: &[Step] = &[
    Step {
        name: "gallery-dark",
        size: (1280, 800),
        setup: |a| {
            a.debug_theme(2);
            a.debug_show(View::Gallery, 0);
            a.debug_select("Cyberpunk 2077");
        },
    },
    Step {
        name: "gallery-light",
        size: (1280, 800),
        setup: |a| a.debug_theme(1),
    },
    Step {
        name: "grid-dark",
        size: (1440, 900),
        setup: |a| {
            a.debug_theme(2);
            a.debug_show(View::Grid, 0);
            a.debug_select("Cyberpunk 2077");
            open_menu_and_pick(a, ids::SIDE_DROP, 0);
        },
    },
    Step {
        name: "grid-light",
        size: (1440, 900),
        setup: |a| a.debug_theme(1),
    },
    Step {
        name: "list-dark",
        size: (1440, 820),
        setup: |a| {
            a.debug_theme(2);
            a.debug_show(View::List, 0);
        },
    },
    Step {
        name: "list-light",
        size: (1440, 820),
        setup: |a| a.debug_theme(1),
    },
    Step {
        name: "gallery-800",
        size: (800, 600),
        setup: |a| {
            a.debug_theme(2);
            a.debug_show(View::Gallery, 0);
            a.debug_select("Stellar Blade");
        },
    },
    Step {
        name: "game-dark",
        size: (1280, 800),
        setup: |a| {
            a.debug_theme(2);
            a.debug_show(View::Gallery, 0);
            a.debug_open_game("Cyberpunk 2077");
            a.debug_focus(ids::GAME_MAIN);
        },
    },
    Step {
        name: "game-light",
        size: (1280, 800),
        setup: |a| a.debug_theme(1),
    },
    Step {
        name: "game-open-dark",
        size: (1280, 1000),
        setup: |a| {
            a.debug_theme(2);
            a.debug_focus(ids::VER_ROW);
            a.command(Command::Activate);
            a.debug_focus(ids::SRC_ROW);
            a.command(Command::Activate);
        },
    },
    Step {
        name: "settings-dark",
        size: (1280, 1000),
        setup: |a| {
            a.debug_theme(2);
            a.command(Command::Back);
            a.command(Command::OpenSettings);
        },
    },
    Step {
        name: "settings-light",
        size: (1280, 1000),
        setup: |a| a.debug_theme(1),
    },
];

pub fn run(ui: &AppWindow, dir: PathBuf) {
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("cannot create {}: {e}", dir.display());
        return;
    }
    if ui.show().is_err() {
        eprintln!("cannot show the window");
        return;
    }
    key_check(ui);
    wait_ready(ui.as_weak(), Rc::new(dir), 0);
    let _ = slint::run_event_loop();
}

/// Waits (developer tool only) until the fixture scan and the release cache are loaded.
fn wait_ready(ui: slint::Weak<AppWindow>, dir: Rc<PathBuf>, tries: u32) {
    let ready = with_app(|a| a.debug_ready()).unwrap_or(false);
    if ready || tries > 100 {
        step(ui, dir, 0);
        return;
    }
    slint::Timer::single_shot(Duration::from_millis(200), move || {
        wait_ready(ui, dir, tries + 1)
    });
}

fn step(ui: slint::Weak<AppWindow>, dir: Rc<PathBuf>, i: usize) {
    let Some(s) = STEPS.get(i) else {
        let _ = slint::quit_event_loop();
        return;
    };
    if let Some(u) = ui.upgrade() {
        u.window().set_size(PhysicalSize::new(s.size.0, s.size.1));
    }
    with_app(|a| (s.setup)(a));
    slint::Timer::single_shot(Duration::from_millis(900), move || {
        if let Some(u) = ui.upgrade() {
            match u.window().take_snapshot() {
                Ok(buf) => save(&dir.join(format!("{}.png", s.name)), &buf),
                Err(e) => eprintln!("snapshot {} failed: {e}", s.name),
            }
        }
        step(ui, dir, i + 1);
    });
}

fn save(path: &std::path::Path, buf: &slint::SharedPixelBuffer<slint::Rgba8Pixel>) {
    let file = match std::fs::File::create(path) {
        Ok(f) => f,
        Err(e) => return eprintln!("cannot write {}: {e}", path.display()),
    };
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), buf.width(), buf.height());
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    match enc
        .write_header()
        .and_then(|mut w| w.write_image_data(buf.as_bytes()))
    {
        Ok(()) => println!("wrote {}", path.display()),
        Err(e) => eprintln!("png error: {e}"),
    }
}

/// Sends real key events through the window to prove they reach the app (arrow, Enter, Esc).
fn key_check(ui: &AppWindow) {
    use slint::platform::WindowEvent;
    let press = |text: &str| {
        let t: slint::SharedString = text.into();
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: t.clone() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: t });
    };
    let focus = || ui.global::<crate::Nav>().get_focus_id();
    let start = focus();
    press("\u{f703}"); // right arrow
    let after_right = focus();
    press("\u{f701}"); // down arrow
    let after_down = focus();
    println!("key check: start {start}, right {after_right}, down {after_down}");
}
