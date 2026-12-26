// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Settings' sections, driven without a display.

use std::collections::HashSet;

use super::app_tests::{app, game};
use super::settings_nav::{ABOUT, GENERAL, NETWORK, OPTISCALER};
use super::*;

fn settings(narrow: bool) -> (AppWindow, App) {
    let (ui, mut a) = app(vec![game("a", None)], AppConfiguration::default());
    let width = if narrow { 800 } else { 1280 };
    ui.window().set_size(slint::PhysicalSize::new(width, 800));
    assert_eq!(ui.get_settings_narrow(), narrow);
    a.command(Command::OpenSettings);
    (ui, a)
}

fn press(a: &mut App, d: Dir) {
    a.command(Command::Move(d));
}

fn tab(i: usize) -> Id {
    ids::SET_TAB + i as Id
}

#[test]
fn settings_opens_on_general_then_on_the_section_last_used() {
    let (_ui, mut a) = settings(false);
    assert_eq!((a.tab, a.focus), (GENERAL, tab(GENERAL)));
    a.command(Command::NextSection);
    a.command(Command::NextSection);
    assert_eq!((a.tab, a.focus), (NETWORK, tab(NETWORK)));
    a.command(Command::Back);
    assert!(a.screen == Screen::Home);
    a.command(Command::OpenSettings);
    assert_eq!((a.tab, a.focus), (NETWORK, tab(NETWORK)));
}

#[test]
fn shoulder_buttons_and_brackets_step_round_the_sections() {
    let (_ui, mut a) = settings(false);
    for want in [OPTISCALER, NETWORK, ABOUT, GENERAL] {
        a.key("]", false);
        assert_eq!((a.tab, a.focus), (want, tab(want)));
    }
    a.key("[", false);
    assert_eq!(a.tab, ABOUT);
    // From inside a section too, and the focus is never left on a control that went.
    a.command(Command::Activate);
    a.command(Command::NextSection);
    assert_eq!((a.tab, a.focus), (GENERAL, tab(GENERAL)));
}

#[test]
fn the_list_of_sections_and_their_content() {
    let (_ui, mut a) = settings(false);
    press(&mut a, Dir::Down);
    assert_eq!(a.tab, OPTISCALER);
    press(&mut a, Dir::Up);
    press(&mut a, Dir::Up);
    assert_eq!((a.tab, a.focus), (GENERAL, ids::SET_BACK));
    press(&mut a, Dir::Down);
    assert_eq!(a.focus, tab(GENERAL));
    // Right and A both go in; Left from the first control of a line and B both come back.
    press(&mut a, Dir::Right);
    assert_eq!(a.focus, ids::SET_THEME);
    press(&mut a, Dir::Right);
    assert_eq!(a.focus, ids::SET_THEME + 1);
    press(&mut a, Dir::Left);
    press(&mut a, Dir::Left);
    assert_eq!(a.focus, tab(GENERAL));
    a.command(Command::Activate);
    assert_eq!(a.focus, ids::SET_THEME);
    press(&mut a, Dir::Up);
    assert_eq!(a.focus, ids::SET_THEME, "the top of the content stays");
    press(&mut a, Dir::Down);
    a.command(Command::Back);
    assert_eq!(a.focus, tab(GENERAL));
    assert!(a.screen == Screen::Settings);
    a.command(Command::Back);
    assert!(a.screen == Screen::Home);
}

#[test]
fn a_row_of_sections_when_narrow() {
    let (_ui, mut a) = settings(true);
    press(&mut a, Dir::Right);
    assert_eq!((a.tab, a.focus), (OPTISCALER, tab(OPTISCALER)));
    press(&mut a, Dir::Down);
    assert_eq!(a.focus, ids::SET_KEY);
    press(&mut a, Dir::Up);
    assert_eq!(a.focus, tab(OPTISCALER), "not the section above the key");
    a.command(Command::Activate);
    press(&mut a, Dir::Left);
    assert_eq!(a.focus, tab(OPTISCALER));
    press(&mut a, Dir::Up);
    assert_eq!(a.focus, ids::SET_BACK);
    press(&mut a, Dir::Down);
    assert_eq!(
        a.focus,
        tab(OPTISCALER),
        "Back goes down to the section shown"
    );
    a.command(Command::Back);
    assert!(a.screen == Screen::Home);
}

#[test]
fn every_control_of_every_section_can_be_reached() {
    for narrow in [false, true] {
        let (_ui, mut a) = settings(narrow);
        for t in [GENERAL, OPTISCALER, NETWORK, ABOUT] {
            a.click(tab(t));
            assert_eq!((a.tab, a.focus), (t, tab(t)), "a click only shows");
            let all = a.layout().order();
            assert_eq!(all.len(), all.iter().collect::<HashSet<_>>().len());
            let mut seen = HashSet::new();
            let mut queue = vec![tab(t)];
            while let Some(at) = queue.pop() {
                for d in [Dir::Up, Dir::Down, Dir::Left, Dir::Right] {
                    a.focus = at;
                    a.tab = t;
                    let next = a.settings_step(d);
                    assert!(a.layout().contains(next), "{at} {d:?} goes to {next}");
                    // Another section is another walk.
                    if super::settings_nav::tab_of(next).is_none() && seen.insert(next) {
                        queue.push(next);
                    }
                }
            }
            for id in all {
                // Back is above the first section.
                if id != ids::SET_BACK && super::settings_nav::tab_of(id).is_none() {
                    assert!(seen.contains(&id), "section {t}: {id} cannot be reached");
                }
            }
        }
    }
}

#[test]
fn tab_passes_the_section_shown_without_changing_it() {
    let (_ui, mut a) = settings(false);
    a.command(Command::Tab(true));
    assert_eq!((a.tab, a.focus), (GENERAL, ids::SET_THEME));
    a.command(Command::Tab(false));
    a.command(Command::Tab(false));
    assert_eq!((a.tab, a.focus), (GENERAL, ids::SET_BACK));
}

#[test]
fn the_app_update_menu_opens_general_on_the_update_button() {
    let (_ui, mut a) = settings(false);
    a.command(Command::NextSection);
    a.command(Command::Back);
    a.app_update = Some(AppUpdateInfo {
        current_version: "0.1.0".into(),
        latest_version: Some("9.9.9".into()),
        update_available: true,
        latest_is_testing: false,
        releases_url: String::new(),
        in_place_update: true,
    });
    a.click(ids::SETTINGS);
    a.click(ids::APP_MENU_UPDATE);
    assert_eq!((a.tab, a.focus), (GENERAL, ids::SET_UPDATE_APPLY));
}

#[test]
fn leaving_a_section_stops_what_was_waiting_for_a_second_press() {
    let (_ui, mut a) = settings(false);
    a.command(Command::NextSection);
    a.click(ids::SET_KEY + OTHER_KEY as Id);
    assert!(a.key_capture);
    a.click(tab(NETWORK));
    assert!(!a.key_capture);
}

/// A row made anew already holds the focus, so the section would not scroll to it.
#[test]
fn rows_are_kept_when_the_window_is_filled_again() {
    let (ui, mut a) = settings(false);
    a.sync();
    let before = (ui.get_net(), ui.get_themes(), ui.get_settings_tabs());
    a.command(Command::NextSection);
    let after = (ui.get_net(), ui.get_themes(), ui.get_settings_tabs());
    assert!(before == after);
}

#[test]
fn game_folders_are_part_of_general() {
    let mut cfg = AppConfiguration::default();
    cfg.scan_sources.custom_folders = vec!["/games/one".into(), "/games/two".into()];
    let (ui, mut a) = app(vec![game("a", None)], cfg);
    a.set_section(0);
    a.open_settings();
    a.command(Command::Activate);
    for want in [
        ids::SET_SIZE,
        ids::SET_ANIMATIONS,
        ids::SET_SCAN,
        ids::SET_FOLDER,
        ids::SET_FOLDER + 1,
        ids::SET_FOLDER_PATH,
    ] {
        press(&mut a, Dir::Down);
        assert_eq!(a.focus, want);
    }
    // The rows are kept when the app refreshes them, so the focused one can be revealed.
    let before = ui.get_game_folders();
    a.sync();
    assert!(ui.get_game_folders() == before);
}

/// A first run with no games at all: the scan ends while the setup is open.
#[test]
fn the_setup_keeps_the_focus_over_an_empty_library() {
    let (_ui, mut a) = app(Vec::new(), AppConfiguration::default());
    a.cfg.welcome_shown = false;
    a.fresh_focus = true;
    a.open_welcome();
    a.scanning = true;
    a.scan_done(Vec::new(), Vec::new());
    assert_eq!(a.focus, ids::WELCOME_GO);
    // Nothing behind the dialog can be reached.
    assert!(!a.layout().contains(ids::EMPTY_SCAN));
    a.click(ids::WELCOME_SKIP);
    assert!(a.layout().contains(ids::EMPTY_SCAN));
    assert!(a.layout().contains(a.focus), "focus {}", a.focus);
}

#[test]
fn an_empty_library_has_the_focus_on_something() {
    let (_ui, mut a) = app(Vec::new(), AppConfiguration::default());
    a.fresh_focus = true;
    a.scanning = true;
    a.scan_done(Vec::new(), Vec::new());
    assert!(a.layout().contains(a.focus), "focus {}", a.focus);
}

#[test]
fn the_setup_covers_the_kept_results_and_leaves_them_up() {
    let (_ui, mut a) = app(vec![game("a", None)], AppConfiguration::default());
    a.set_section(0);
    a.show_toast(1, "3 games installed.".into(), true);
    a.open_welcome();
    a.sync();
    assert!(!a.layout().contains(ids::TOAST_VIEW));
    a.command(Command::Back);
    assert!(!a.welcome);
    assert!(a.toast.as_ref().is_some_and(|t| t.view));
    assert!(a.layout().contains(ids::TOAST_VIEW));
}

#[test]
fn animations_are_a_switch_between_text_size_and_games() {
    let (ui, mut a) = settings(false);
    let reduce = || ui.global::<Motion>().get_reduce();
    assert!(a.cfg.animations_enabled && !reduce());
    a.command(Command::Activate);
    press(&mut a, Dir::Down);
    press(&mut a, Dir::Down);
    assert_eq!(a.focus, ids::SET_ANIMATIONS);
    a.command(Command::Activate);
    assert!(!a.cfg.animations_enabled && reduce() && !ui.get_animations_on());
    a.click(ids::SET_ANIMATIONS);
    assert!(a.cfg.animations_enabled && !reduce() && ui.get_animations_on());
    press(&mut a, Dir::Down);
    assert_eq!(a.focus, ids::SET_SCAN);
}

#[test]
fn the_system_asking_for_reduced_motion_is_followed_where_slint_reads_it() {
    use i_slint_backend_testing::{MotionPreference, set_motion_preference};
    let (ui, _a) = settings(false);
    assert!(!ui.global::<Motion>().get_system_reduce());
    set_motion_preference(MotionPreference::Reduced);
    let ui = AppWindow::new().expect("a window");
    let motion = ui.global::<Motion>();
    assert!(motion.get_system_reduce() && motion.get_reduce());
    assert!(!motion.get_app_reduce(), "the switch stays as it was");
}
