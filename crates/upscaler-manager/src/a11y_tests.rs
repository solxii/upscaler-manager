// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! What screen readers and other assistive technology are given.

use std::cell::RefCell;
use std::rc::Rc;

use i_slint_backend_testing::{AccessibleLiveness, AccessibleRole, ElementHandle, ElementQuery};

use super::app_tests::{app, game};
use super::*;

/// Home in each view, a game's page and every Settings section, one after the other.
fn each_screen(mut look: impl FnMut(&str, &AppWindow)) {
    let games = vec![game("a", None), game("b", None)];
    let (ui, mut a) = app(games, AppConfiguration::default());
    ui.window().set_size(slint::PhysicalSize::new(1280, 800));
    for (name, view) in [
        ("gallery", View::Gallery),
        ("grid", View::Grid),
        ("list", View::List),
    ] {
        a.set_view(view);
        look(name, &ui);
    }
    a.open_game(0);
    look("game", &ui);
    a.command(Command::Back);
    a.command(Command::OpenSettings);
    for name in ["general", "optiscaler", "network", "about"] {
        look(name, &ui);
        a.command(Command::NextSection);
    }
}

fn of_role(ui: &AppWindow, role: AccessibleRole) -> Vec<ElementHandle> {
    ElementQuery::from_root(ui)
        .match_descendants()
        .match_accessible_role(role)
        .find_all()
}

const CONTROLS: [AccessibleRole; 4] = [
    AccessibleRole::Button,
    AccessibleRole::Checkbox,
    AccessibleRole::Switch,
    AccessibleRole::Tab,
];

#[test]
fn every_control_has_a_name_and_its_words_are_not_said_twice() {
    each_screen(|screen, ui| {
        for role in CONTROLS {
            for control in of_role(ui, role) {
                let name = control.accessible_label().unwrap_or_default();
                assert!(!name.is_empty(), "{screen}: a nameless {role:?}");
                // The words inside a control are part of its name, not things of their own.
                let inside = control
                    .query_descendants()
                    .match_accessible_role(AccessibleRole::Text)
                    .find_all();
                let inside: Vec<_> = inside.iter().map(|t| t.accessible_label()).collect();
                assert!(inside.is_empty(), "{screen}: {name} also reads {inside:?}");
            }
        }
    });
}

#[test]
fn switches_and_tabs_say_their_state() {
    each_screen(|screen, ui| {
        for s in of_role(ui, AccessibleRole::Switch) {
            let name = s.accessible_label().unwrap_or_default();
            assert!(s.accessible_checked().is_some(), "{screen}: {name}");
            assert!(
                !name.ends_with(": on") && !name.ends_with(": off"),
                "{name}"
            );
        }
        let tabs = of_role(ui, AccessibleRole::Tab);
        if screen != "game" {
            assert!(
                tabs.iter()
                    .any(|t| t.accessible_item_selected() == Some(true)),
                "{screen}: no tab says it is the current one"
            );
        }
    });
}

#[test]
fn the_default_action_is_a_press_and_a_disabled_control_takes_none() {
    let (ui, mut a) = app(vec![game("a", None)], AppConfiguration::default());
    ui.window().set_size(slint::PhysicalSize::new(1280, 2000));
    let pressed = Rc::new(RefCell::new(Vec::new()));
    let seen = pressed.clone();
    ui.global::<Nav>()
        .on_activate(move |id| seen.borrow_mut().push(id));
    let settle = || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(1));
    a.command(Command::OpenSettings);
    settle();
    let back = ElementHandle::find_by_accessible_label(&ui, "Back")
        .next()
        .expect("Back");
    back.invoke_accessible_default_action();
    assert_eq!(*pressed.borrow(), [ids::SET_BACK]);
    // About has a button with nothing to do.
    for _ in 0..3 {
        a.command(Command::NextSection);
    }
    settle();
    let idle = ElementHandle::find_by_accessible_label(&ui, "Nothing unused")
        .next()
        .expect("the disabled button");
    assert_eq!(idle.accessible_enabled(), Some(false));
    idle.invoke_accessible_default_action();
    assert_eq!(*pressed.borrow(), [ids::SET_BACK]);
}

#[test]
fn nothing_behind_a_dialog_is_pressed() {
    let (_ui, mut a) = app(vec![game("a", None)], AppConfiguration::default());
    a.welcome = true;
    a.click(ids::HERO_CUSTOMISE);
    assert!(a.screen == Screen::Home);
    a.welcome = false;
    a.click(ids::HERO_CUSTOMISE);
    assert!(a.screen == Screen::Game);
}

#[test]
fn focus_moved_by_assistive_technology_moves_the_marker() {
    let (ui, mut a) = app(vec![game("a", None)], AppConfiguration::default());
    ui.window().set_size(slint::PhysicalSize::new(1280, 800));
    a.command(Command::OpenSettings);
    a.focused(ids::SET_BACK);
    assert_eq!(a.focus, ids::SET_BACK);
    assert_eq!(ui.global::<Nav>().get_focus_id(), ids::SET_BACK);
    // A control of a screen that is not shown is ignored.
    a.focused(ids::HERO_MAIN);
    assert_eq!(a.focus, ids::SET_BACK);
}

#[test]
fn what_appears_by_itself_is_announced() {
    let (ui, mut a) = app(vec![game("a", None)], AppConfiguration::default());
    a.toast(1, "Saved.");
    let said = ElementHandle::find_by_accessible_label(&ui, "Saved.");
    let announcer: Vec<_> = said
        .filter(|e| e.accessible_live_region() == Some(AccessibleLiveness::Polite))
        .collect();
    assert_eq!(announcer.len(), 1, "one place speaks");
    assert_eq!(announcer[0].accessible_label().as_deref(), Some("Saved."));
    // The same words again are said again.
    a.toast(1, "Saved.");
    assert_ne!(announcer[0].accessible_label().as_deref(), Some("Saved."));

    a.note_game("a", 2, "Start it once first.".into());
    assert_eq!(ui.get_announcement(), "Start it once first.");

    a.busy.insert("a".into(), "Installing".into());
    let before = ui.get_announcement();
    a.op_progress("a", "Downloading 40%".into(), Some(40.0), true);
    assert_eq!(ui.get_announcement(), before, "each percent is not said");
    a.import_done("Added one file.".into(), Vec::new());
    assert_eq!(ui.get_announcement(), "Added one file.");
}

#[test]
fn progress_is_a_number_and_text_fields_have_a_name() {
    each_screen(|screen, ui| {
        for field in of_role(ui, AccessibleRole::TextInput) {
            let name = field.accessible_label().unwrap_or_default();
            assert!(!name.is_empty(), "{screen}: a nameless field");
        }
        for bar in of_role(ui, AccessibleRole::ProgressIndicator) {
            assert_eq!(bar.accessible_value_maximum(), Some(100.0), "{screen}");
        }
    });
}

#[test]
fn home_and_end_go_to_the_first_and_last() {
    let games = vec![game("a", None), game("b", None), game("c", None)];
    let (_ui, mut a) = app(games, AppConfiguration::default());
    let (home, end) = ("\u{f729}", "\u{f72b}");
    for view in [View::Gallery, View::Grid] {
        a.set_view(view);
        a.key(end, false);
        assert_eq!(a.focus, ids::TILE + 2);
        a.key(home, false);
        assert_eq!(a.focus, ids::TILE);
    }
    a.set_view(View::List);
    a.key(end, false);
    assert_eq!(a.focus, ids::LIST_ROW + 4 * 2 + 1);
    a.key("\u{f702}", false);
    a.key(home, false);
    assert_eq!(a.focus, ids::LIST_ROW, "the column is kept");

    // A game's page, then Settings: the section list and the section each have ends.
    a.open_game(0);
    a.key(end, false);
    let last = a.focus;
    a.key(home, false);
    assert_ne!(a.focus, last);
    a.command(Command::Back);
    a.command(Command::OpenSettings);
    a.key(end, false);
    assert_eq!(a.focus, ids::SET_TAB + 3);
    a.key(home, false);
    assert_eq!(a.focus, ids::SET_TAB);
    a.command(Command::Activate);
    a.key(end, false);
    assert_eq!(a.focus, ids::SET_UPDATE_NOW);
    a.key(home, false);
    assert_eq!(a.focus, ids::SET_THEME);

    // In a text field they stay with the text.
    a.editing = true;
    a.key(end, false);
    assert_eq!(a.focus, ids::SET_THEME);
    a.editing = false;
    // Choosing the OptiScaler menu key takes them as keys.
    a.key_capture = true;
    a.key(end, false);
    assert_eq!(a.focus, ids::SET_THEME);
    assert_eq!(a.cfg.menu_shortcut_key.as_deref(), Some("0x23"));
}

#[test]
fn text_goes_to_twice_the_size_and_the_strip_stays_reachable() {
    for (width, height) in [(1280, 800), (1280, 720), (1920, 1080)] {
        let (ui, mut a) = app(
            vec![game("a", None), game("b", None)],
            AppConfiguration::default(),
        );
        ui.window()
            .set_size(slint::PhysicalSize::new(width, height));
        ui.global::<Theme>().set_system_scale(2.0);
        assert_eq!(ui.global::<Theme>().get_scale(), 2.0);
        a.set_view(View::Gallery);
        a.set_focus(ids::TILE);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(1));
        let tile = ElementHandle::find_by_accessible_label(&ui, "a, Not installed")
            .next()
            .expect("the tile");
        let bottom = tile.absolute_position().y + tile.size().height;
        assert!(
            bottom <= height as f32,
            "{width}x{height}: the focused cover ends at {bottom}"
        );
    }
}

/// WCAG contrast of two opaque colours.
fn contrast(a: slint::Color, b: slint::Color) -> f32 {
    let light = |c: slint::Color| {
        let linear = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(c.red()) + 0.7152 * linear(c.green()) + 0.0722 * linear(c.blue())
    };
    let (a, b) = (light(a) + 0.05, light(b) + 0.05);
    a.max(b) / a.min(b)
}

/// A see-through colour laid over an opaque one.
fn over(top: slint::Color, under: slint::Color) -> slint::Color {
    let a = f32::from(top.alpha()) / 255.0;
    let mix = |t: u8, u: u8| (f32::from(t) * a + f32::from(u) * (1.0 - a)).round() as u8;
    slint::Color::from_rgb_u8(
        mix(top.red(), under.red()),
        mix(top.green(), under.green()),
        mix(top.blue(), under.blue()),
    )
}

#[test]
fn the_colour_pairs_in_use_have_enough_contrast() {
    let (ui, _a) = app(Vec::new(), AppConfiguration::default());
    let t = ui.global::<Theme>();
    for (theme, mode) in [("light", 1), ("dark", 2)] {
        t.set_mode(mode);
        let (bg, surface, surface_2) = (t.get_bg(), t.get_surface(), t.get_surface_2());
        let (inset, panel) = (t.get_inset(), t.get_panel());
        let (selected, raised) = (t.get_selected(), t.get_raised());
        let pages = [bg, surface, surface_2, inset, panel];
        let all = [bg, surface, surface_2, inset, panel, selected, raised];
        let need = |what: &str, fg: slint::Color, on: &[slint::Color], least: f32| {
            for (i, &under) in on.iter().enumerate() {
                let got = contrast(fg, under);
                assert!(got >= least, "{theme}: {what} on surface {i} is {got:.2}");
            }
        };
        // Words.
        need("text", t.get_text(), &all, 4.5);
        need("text-2", t.get_text_2(), &all, 4.5);
        need("muted", t.get_muted(), &all, 4.5);
        need("bad", t.get_bad(), &all, 4.5);
        need("placeholder", t.get_faint(), &[surface], 4.5);
        need("link and tertiary button", t.get_cobalt(), &pages, 4.5);
        let rust = t.get_rust();
        for (what, fill) in [
            ("primary", rust),
            ("primary hovered", t.get_rust_hover()),
            ("primary focused", t.get_rust_lit()),
            ("split hovered", over(t.get_wash_hover(), rust)),
            ("split focused", over(t.get_wash_lit(), rust)),
        ] {
            need(what, t.get_on_accent(), &[fill], 4.5);
        }
        // Edges, marks and icons.
        need("control border", t.get_control_border(), &all, 3.0);
        need("focus line", t.get_focus(), &all, 3.0);
        need("accent mark", rust, &all, 3.0);
        need("done mark", t.get_good(), &all, 3.0);
        need("warning mark", t.get_warn(), &all, 3.0);
        need("chevron", t.get_faint(), &[panel, surface], 3.0);
    }
}

#[test]
fn about_names_the_app_first_and_words_the_sources_for_everyone() {
    let (ui, mut a) = app(vec![game("a", None)], AppConfiguration::default());
    ui.window().set_size(slint::PhysicalSize::new(1280, 2000));
    a.command(Command::OpenSettings);
    for _ in 0..3 {
        a.command(Command::NextSection);
    }
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(1));
    let top = |label: &str| {
        ElementHandle::find_by_accessible_label(&ui, label)
            .map(|e| e.absolute_position().y)
            .next()
            .unwrap_or_else(|| panic!("no {label:?}"))
    };
    assert!(top("Upscaler Manager") < top("A SOLXII project"));
    let about = format!(
        "Version {}. Free software under GPL-3.0-or-later. No accounts, no telemetry. AMD driver files are optional and never downloaded. Community FSR 4 builds come from third-party projects, each with its own switch under Network, where every connection is listed.",
        ui.get_version()
    );
    top(&about);
}

/// The accessible names of the buttons that are wholly inside the window.
fn buttons_on_screen(ui: &AppWindow) -> Vec<String> {
    let window = ui.window().size();
    of_role(ui, AccessibleRole::Button)
        .into_iter()
        .filter(|b| {
            let (at, size) = (b.absolute_position(), b.size());
            at.y >= 0. && at.y + size.height <= window.height as f32
        })
        .filter_map(|b| b.accessible_label().map(|l| l.to_string()))
        .collect()
}

fn settle() {
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(1));
}

/// A small window with the text at twice its size.
fn large_text(games: Vec<Game>) -> (AppWindow, App) {
    let (ui, a) = app(games, AppConfiguration::default());
    ui.window().set_size(slint::PhysicalSize::new(1280, 720));
    ui.global::<Theme>().set_system_scale(2.0);
    a.sync();
    settle();
    (ui, a)
}

fn many_games() -> Vec<Game> {
    (0..12).map(|i| game(&format!("game {i}"), None)).collect()
}

fn text_named(ui: &AppWindow, name: &str) -> bool {
    ElementHandle::find_by_accessible_label(ui, name)
        .next()
        .is_some()
}

#[test]
fn the_confirm_dialog_is_named_and_its_buttons_are_on_screen() {
    let (ui, mut a) = large_text(many_games());
    a.ask_remove(0);
    a.sync();
    settle();
    let title = "Remove OptiScaler from game 0?";
    assert!(
        of_role(&ui, AccessibleRole::Groupbox)
            .iter()
            .any(|g| g.accessible_label().as_deref() == Some(title))
    );
    let buttons = buttons_on_screen(&ui);
    for want in ["Cancel", "Remove"] {
        assert!(buttons.iter().any(|b| b == want), "{want}: {buttons:?}");
    }
}

#[test]
fn a_batch_of_many_games_keeps_its_buttons_on_screen() {
    let (ui, mut a) = large_text(many_games());
    // Shorter than any of the screens aimed at: the test backend's letters are smaller.
    ui.window().set_size(slint::PhysicalSize::new(1280, 640));
    a.checked.extend(0..12);
    a.open_bulk();
    a.sync();
    settle();
    let buttons = buttons_on_screen(&ui);
    assert!(buttons.iter().any(|b| b == "Cancel"), "{buttons:?}");
    assert!(
        buttons.iter().any(|b| b.contains("12 games")),
        "{buttons:?}"
    );
}

#[test]
fn every_result_can_be_reached_with_the_arrows() {
    let (ui, mut a) = large_text(many_games());
    let rows = (0..12)
        .map(|i| (format!("game {i}"), i != 11, String::new()))
        .collect();
    a.summary = Some(BulkSummary { rows, total: 12 });
    a.open_results();
    a.sync();
    settle();
    assert!(buttons_on_screen(&ui).iter().any(|b| b == "Close"));
    assert!(text_named(&ui, "game 0: done"));
    assert!(!text_named(&ui, "game 11: failed. "), "all rows fit");
    for _ in 0..10 {
        a.command(Command::Move(Dir::Down));
    }
    settle();
    assert!(text_named(&ui, "game 11: failed. "));
    assert!(!text_named(&ui, "game 0: done"));
}

#[test]
fn a_long_recipe_menu_stays_in_the_window_and_follows_the_focus() {
    let (ui, mut a) = large_text(many_games());
    let mut list = a.cfg.recipes_or_standard();
    while list.len() < MAX_RECIPES {
        let mut r = list[0].clone();
        r.name = format!("Recipe {}", list.len());
        list.push(r);
    }
    a.cfg.recipes = list;
    a.sync();
    a.set_focus(ids::HERO_RECIPE);
    a.activate(ids::HERO_RECIPE);
    a.sync();
    settle();
    a.command(Command::Last);
    a.sync();
    // Once for the focus to arrive, once for the scroll it starts.
    settle();
    settle();
    let item = ElementHandle::find_by_accessible_label(&ui, "Recipe 6")
        .next()
        .expect("the last recipe is in view");
    let (at, size) = (item.absolute_position(), item.size());
    // Under the top bar and inside the window.
    assert!(
        at.y >= 124. && at.y + size.height <= 720.,
        "{at:?} {size:?}"
    );
}

#[test]
fn the_menu_of_the_last_row_opens_beside_its_row() {
    let (ui, mut a) = app(many_games(), AppConfiguration::default());
    ui.window().set_size(slint::PhysicalSize::new(1280, 720));
    a.set_view(View::List);
    settle();
    let opener = a.row_id(11, 3);
    a.set_focus(opener);
    a.sync();
    settle();
    settle();
    let row_at = |ui: &AppWindow| {
        ElementHandle::find_by_accessible_label(ui, "game 11, open")
            .next()
            .map(|e| e.absolute_position().y)
    };
    let before = row_at(&ui).expect("the last row is in view");
    a.activate(opener);
    a.sync();
    settle();
    settle();
    assert_eq!(row_at(&ui), Some(before), "opening the menu moved the list");
    // The rows' own buttons name their game; the menu's item does not.
    let items: Vec<f32> = of_role(&ui, AccessibleRole::Button)
        .iter()
        .filter(|e| {
            e.accessible_label()
                .is_some_and(|l| l.starts_with("Check health") && !l.contains("game "))
        })
        .map(|e| e.absolute_position().y)
        .collect();
    // The query finds the one item several times.
    assert!(!items.is_empty(), "no Check health item");
    assert!(
        items.iter().all(|y| (y - before).abs() < 200.),
        "{items:?} {before}"
    );
}
