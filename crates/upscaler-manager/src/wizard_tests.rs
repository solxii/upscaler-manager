// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The setup on the welcome screen: every way through it, and what it saves.

use super::app_tests::{app, game, recipe};
use super::*;

/// The setup opened from Settings, About on a saved configuration.
fn setup(config: AppConfiguration) -> (AppWindow, App) {
    let (ui, mut a) = app(vec![game("a", None)], config);
    a.command(Command::OpenSettings);
    a.click(ids::SET_TAB + 3);
    a.click(ids::SET_WELCOME);
    assert!(a.welcome);
    (ui, a)
}

fn go(a: &mut App) {
    a.click(ids::WELCOME_GO);
}

/// A default recipe with every field set, second in the list.
fn full_recipes() -> AppConfiguration {
    let mut own = recipe("Mine", Some("0.9.4"));
    own.fsr4_source = Some("faster:lossy".into());
    own.fsr4_builds = Some(vec!["optiscaler".into()]);
    own.profile = Some("Quiet".into());
    own.upscaler = Some("xess".into());
    own.advanced.insert("Fakenvapi".into(), 1);
    AppConfiguration {
        recipes: vec![recipe("Other", None), own],
        default_recipe: 1,
        menu_shortcut_key: Some("0x41".into()),
        text_size: "large".into(),
        gamepad_navigation: false,
        ..Default::default()
    }
}

/// Everything the setup can write.
fn saved(a: &App) -> (Vec<InstallRecipe>, usize, Option<String>, String, bool) {
    let c = &a.cfg;
    (
        c.recipes.clone(),
        c.default_recipe,
        c.menu_shortcut_key.clone(),
        c.text_size.clone(),
        c.gamepad_navigation,
    )
}

#[test]
fn going_on_at_every_step_changes_nothing() {
    for config in [AppConfiguration::default(), full_recipes()] {
        let (_ui, mut a) = setup(config);
        let before = saved(&a);
        for step in 0..4 {
            assert_eq!((a.welcome_step, a.focus), (step, ids::WELCOME_GO));
            a.command(Command::Activate);
        }
        assert!(!a.welcome);
        assert_eq!(saved(&a), before);
        assert_eq!(a.focus, ids::SET_WELCOME, "back where it was opened");
    }
}

#[test]
fn skipping_and_going_back_at_every_step_change_nothing() {
    for skip_at in 0..3 {
        let (_ui, mut a) = setup(full_recipes());
        let before = saved(&a);
        (0..skip_at).for_each(|_| go(&mut a));
        a.click(ids::WELCOME_SKIP);
        assert!(!a.welcome);
        assert_eq!(saved(&a), before);
    }
    // B and Esc: a step back each time, and on the first step out.
    let (_ui, mut a) = setup(full_recipes());
    let before = saved(&a);
    (0..3).for_each(|_| go(&mut a));
    for step in [2, 1, 0] {
        a.command(Command::Back);
        assert_eq!(a.welcome_step, step);
    }
    a.key("\u{1b}", false);
    assert!(!a.welcome);
    assert_eq!(saved(&a), before);
    // The Back button.
    let (_ui, mut a) = setup(full_recipes());
    (0..3).for_each(|_| go(&mut a));
    a.click(ids::WELCOME_BACK);
    assert_eq!(a.welcome_step, 2);
}

#[test]
fn a_full_setup_saves_each_choice_and_leaves_the_rest_of_the_recipe() {
    let (ui, mut a) = setup(full_recipes());
    go(&mut a);
    a.click(ids::WELCOME_PAD);
    a.click(ids::WELCOME_SIZE);
    a.click(ids::WELCOME_KEY + 1);
    go(&mut a);
    // Newest stable, and whatever OptiScaler picks.
    a.click(ids::WELCOME_VERSION);
    a.click(ids::WELCOME_UPSCALER);
    go(&mut a);
    let summary: Vec<String> = ui
        .global::<crate::Setup>()
        .get_summary()
        .iter()
        .map(|l| l.value.to_string())
        .collect();
    assert_eq!(
        summary,
        [
            "On",
            "Small",
            "Home",
            "Newest stable",
            "Whatever OptiScaler picks"
        ]
    );
    go(&mut a);
    assert!(!a.welcome);
    let mut want = full_recipes();
    want.recipes[1].opti_scaler_version = None;
    want.recipes[1].upscaler = None;
    assert_eq!(a.cfg.recipes, want.recipes);
    assert_eq!(a.cfg.default_recipe, 1);
    assert_eq!(a.cfg.menu_shortcut_key.as_deref(), Some("0x24"));
    assert_eq!(a.cfg.text_size, "small");
    assert!(a.cfg.gamepad_navigation);
}

#[test]
fn skipping_keeps_what_was_already_chosen() {
    let (_ui, mut a) = setup(AppConfiguration::default());
    go(&mut a);
    go(&mut a);
    a.click(ids::WELCOME_VERSION + 1);
    a.click(ids::WELCOME_SKIP);
    assert_eq!(
        a.cfg.recipes[0].opti_scaler_version.as_deref(),
        Some("nightly")
    );
    assert_eq!(a.cfg.recipes[0].upscaler, None);
}

#[test]
fn the_versions_offered_keep_what_the_recipe_says() {
    let labels = |version: Option<&str>| -> Vec<String> {
        let cfg = AppConfiguration {
            recipes: vec![recipe("Mine", version)],
            ..Default::default()
        };
        let (ui, mut a) = setup(cfg);
        go(&mut a);
        go(&mut a);
        ui.global::<crate::Setup>()
            .get_versions()
            .iter()
            .filter(|c| !c.label.is_empty())
            .map(|c| format!("{}{}", c.label, if c.on { "*" } else { "" }))
            .collect()
    };
    assert_eq!(labels(None), ["Newest stable*", "Newest nightly"]);
    assert_eq!(
        labels(Some("nightly")),
        ["Newest stable", "Newest nightly*"]
    );
    assert_eq!(
        labels(Some("beta")),
        ["Newest stable", "Newest nightly", "Newest beta*"]
    );
    assert_eq!(
        labels(Some("0.9.4")),
        ["Newest stable", "Newest nightly", "Keep 0.9.4*"]
    );
}

#[test]
fn the_first_recipe_works_before_the_card_and_the_releases_are_read() {
    let (ui, mut a) = setup(AppConfiguration::default());
    a.device_known = false;
    a.target = None;
    a.latest_nightly = None;
    go(&mut a);
    go(&mut a);
    let s = ui.global::<crate::Setup>();
    assert_eq!(s.get_versions_note(), "");
    let offered: Vec<String> = s
        .get_upscalers()
        .iter()
        .map(|c| c.label.to_string())
        .collect();
    assert_eq!(
        offered,
        ["Whatever OptiScaler picks", "FSR (FidelityFX)", "XeSS"],
        "nothing that needs a card not yet read"
    );
    a.click(ids::WELCOME_VERSION + 1);
    assert_eq!(
        a.cfg.recipes[0].opti_scaler_version.as_deref(),
        Some("nightly")
    );
}

#[test]
fn every_control_of_every_step_can_be_reached_with_the_d_pad() {
    let (_ui, mut a) = setup(full_recipes());
    for step in 0..4 {
        let all = a.layout().order();
        let mut seen = vec![a.focus];
        let mut at = 0;
        while let Some(&id) = seen.get(at) {
            for d in [Dir::Up, Dir::Down, Dir::Left, Dir::Right] {
                a.focus = id;
                let next = a.welcome_move(d);
                assert!(all.contains(&next), "step {step}: {next}");
                if !seen.contains(&next) {
                    seen.push(next);
                }
            }
            at += 1;
        }
        assert_eq!(seen.len(), all.len(), "step {step}");
        a.focus = ids::WELCOME_GO;
        a.command(Command::Activate);
    }
}

#[test]
fn down_into_the_buttons_lands_on_next() {
    let (_ui, mut a) = setup(AppConfiguration::default());
    go(&mut a);
    a.focus = ids::WELCOME_KEY + 3;
    a.command(Command::Move(Dir::Down));
    assert_eq!(a.focus, ids::WELCOME_GO);
    a.command(Command::Move(Dir::Left));
    assert_eq!(a.focus, ids::WELCOME_SKIP);
}

#[test]
fn another_menu_key_is_asked_for_and_answered_on_the_step() {
    let other = ids::WELCOME_KEY + OTHER_KEY as Id;
    let (ui, mut a) = setup(AppConfiguration::default());
    let note = || ui.global::<crate::Setup>().get_note().to_string();
    go(&mut a);
    a.click(other);
    assert!(a.key_capture && note().starts_with("Press the key"));
    a.key("\u{1b}", false);
    assert_eq!((a.welcome_step, a.cfg.menu_shortcut_key.clone()), (1, None));
    assert_eq!(note(), "OptiScaler menu key unchanged.");
    a.click(other);
    a.key("k", false);
    assert_eq!(a.cfg.menu_shortcut_key.as_deref(), Some("0x4B"));
    // Going on gives up waiting for a key.
    a.click(other);
    go(&mut a);
    assert!(!a.key_capture);
}

#[test]
fn it_shows_by_itself_only_until_it_is_closed_once() {
    let (_ui, a) = app(Vec::new(), AppConfiguration::default());
    assert!(!a.welcome, "closed before: welcome_shown is set");
    let (_ui, mut a) = app(Vec::new(), AppConfiguration::default());
    a.cfg.welcome_shown = false;
    a.open_welcome();
    a.click(ids::WELCOME_SKIP);
    assert!(a.cfg.welcome_shown);
}

#[test]
fn the_update_notice_waits_for_the_setup_to_close() {
    let (_ui, mut a) = setup(AppConfiguration::default());
    a.scanning = false;
    a.update_toast = Some("Version 9.9.9 of this app is ready.".into());
    a.flush_update_toast();
    go(&mut a);
    assert!(a.toast.is_none() && a.update_toast.is_some());
    a.click(ids::WELCOME_SKIP);
    assert!(a.toast.is_some());
}
