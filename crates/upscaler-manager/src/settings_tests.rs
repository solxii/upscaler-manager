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
