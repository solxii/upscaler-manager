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

// ----- FSR suggested on a first run --------------------------------------------

use upscaler_core::gpu::RadeonGeneration as G;

fn card(a: &mut App, generation: G) {
    a.device_known = true;
    a.device.generation = Some(generation);
    a.faster_refusal = upscaler_core::components::fsr4_shader_overrides::refusal_for(generation)
        .map(str::to_string);
    a.apply_defaults();
}

/// The setup as a first launch shows it, on the recipe step.
fn first_run(config: AppConfiguration, generation: Option<G>) -> (AppWindow, App) {
    let (ui, mut a) = app(vec![game("a", None)], config);
    a.device_known = false;
    if let Some(g) = generation {
        card(&mut a, g);
    }
    a.cfg.welcome_shown = false;
    a.open_welcome();
    go(&mut a);
    go(&mut a);
    a.sync();
    (ui, a)
}

/// The upscaler shown as chosen, and the line under it.
fn shown(ui: &AppWindow) -> (String, String) {
    let s = ui.global::<crate::Setup>();
    let on = s.get_upscalers().iter().find(|c| c.on).expect("one chosen");
    (on.label.to_string(), s.get_upscaler_note().to_string())
}

fn upscaler(a: &App) -> Option<&str> {
    a.cfg.recipes.first().and_then(|r| r.upscaler.as_deref())
}

const FSR: &str = "FSR (FidelityFX)";
const AUTO: &str = "Whatever OptiScaler picks";

#[test]
fn fsr_is_suggested_where_fsr4_works_and_saved_on_going_on() {
    for g in [G::Rdna4, G::Rdna3, G::Rdna2, G::SteamDeck] {
        let (ui, mut a) = first_run(AppConfiguration::default(), Some(g));
        let (label, why) = shown(&ui);
        assert_eq!(label, FSR, "{g:?}");
        assert!(why.starts_with("FSR is suggested"));
        assert_eq!(upscaler(&a), None, "nothing is saved by looking");
        go(&mut a);
        assert_eq!(upscaler(&a), Some("ffx"));
        let summary = ui.global::<crate::Setup>().get_summary();
        assert_eq!(summary.row_data(4).unwrap().value, FSR);
    }
}

#[test]
fn nothing_is_suggested_on_other_cards() {
    for g in [G::NotRadeon, G::Unknown] {
        let (ui, mut a) = first_run(AppConfiguration::default(), Some(g));
        assert_eq!(shown(&ui), (AUTO.to_string(), String::new()), "{g:?}");
        go(&mut a);
        assert_eq!(upscaler(&a), None);
    }
}

#[test]
fn a_changed_recipe_gets_no_suggestion() {
    let named = recipe("Mine", None);
    let nightly = recipe("Standard", Some("nightly"));
    let mut xess = recipe("Standard", None);
    xess.upscaler = Some("xess".into());
    for recipes in [
        vec![named],
        vec![nightly],
        vec![xess],
        vec![recipe("Standard", None), recipe("Two", None)],
    ] {
        let cfg = AppConfiguration {
            recipes: recipes.clone(),
            ..Default::default()
        };
        let (ui, mut a) = first_run(cfg, Some(G::Rdna3));
        assert_eq!(shown(&ui).1, "", "{recipes:?}");
        go(&mut a);
        assert_eq!(a.cfg.recipes, recipes);
    }
}

#[test]
fn a_rerun_from_about_gets_no_suggestion() {
    let (ui, mut a) = setup(AppConfiguration::default());
    card(&mut a, G::Rdna3);
    go(&mut a);
    go(&mut a);
    assert_eq!(shown(&ui), (AUTO.to_string(), String::new()));
    go(&mut a);
    assert_eq!(upscaler(&a), None);
}

#[test]
fn skipping_or_backing_out_takes_no_suggestion() {
    // Skip on the first step, the second, the recipe step, and B back to the start.
    for way in 0..4 {
        let (_ui, mut a) = first_run(AppConfiguration::default(), Some(G::Rdna3));
        let before = a.cfg.recipes.clone();
        match way {
            0..=1 => {
                (way..2).for_each(|_| a.command(Command::Back));
                a.click(ids::WELCOME_SKIP);
            }
            2 => a.click(ids::WELCOME_SKIP),
            _ => (0..3).for_each(|_| a.command(Command::Back)),
        }
        assert!(!a.welcome, "way {way}");
        assert_eq!(a.cfg.recipes, before, "way {way}");
    }
}

#[test]
fn the_suggestion_follows_a_card_read_late_unless_already_chosen() {
    let (ui, mut a) = first_run(AppConfiguration::default(), None);
    assert_eq!(shown(&ui), (AUTO.to_string(), String::new()));
    card(&mut a, G::Rdna3);
    a.sync();
    assert_eq!(shown(&ui).0, FSR);
    // Chosen before the card is read, even the one already marked: it stays.
    let (ui, mut a) = first_run(AppConfiguration::default(), None);
    a.click(ids::WELCOME_UPSCALER);
    card(&mut a, G::Rdna3);
    a.sync();
    assert_eq!(shown(&ui), (AUTO.to_string(), String::new()));
    go(&mut a);
    assert_eq!(upscaler(&a), None);
}

#[test]
fn the_person_s_pick_wins_over_the_suggestion() {
    for (pick, want) in [(0, None), (1, Some("ffx")), (2, Some("dlss"))] {
        let (ui, mut a) = first_run(AppConfiguration::default(), Some(G::Rdna3));
        a.click(ids::WELCOME_UPSCALER + pick);
        assert_eq!(shown(&ui).1, "");
        go(&mut a);
        assert_eq!(upscaler(&a), want);
        a.command(Command::Back);
        assert_eq!(upscaler(&a), want);
    }
}

#[test]
fn closing_the_setup_and_then_the_window_loses_nothing() {
    let (_ui, mut a) = first_run(AppConfiguration::default(), Some(G::Rdna3));
    // Something slow is queued first: what the setup saves waits behind it.
    a.writer
        .write(|_| std::thread::sleep(std::time::Duration::from_millis(300)));
    go(&mut a);
    a.command(Command::Back);
    a.command(Command::Back);
    a.click(ids::WELCOME_KEY + 1);
    a.click(ids::WELCOME_SKIP);
    assert!(a.request_close());
    let saved = a.session.settings();
    assert!(saved.welcome_shown);
    assert_eq!(saved.menu_shortcut_key, a.cfg.menu_shortcut_key);
    assert!(saved.menu_shortcut_key.is_some());
    assert_eq!(saved.recipes[0].upscaler.as_deref(), Some("ffx"));
}
