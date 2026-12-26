// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The window's state, driven without a display. The games are made up and unknown to the
//! session, so an install that is started goes nowhere; what it asked for is kept for
//! Retry, which is what these tests read.

use std::sync::Mutex;

use upscaler_core::session::{GpuSource, SessionOptions};

use super::*;

/// Makes `open` with an app-data folder of its own, never the real one. The app takes in
/// what another copy of it writes to the same settings, so tests running side by side must
/// not share them. The folder is process-wide, hence the lock while a session reads it.
fn in_own_root<T>(open: impl FnOnce() -> T) -> T {
    static ROOTS: Mutex<usize> = Mutex::new(0);
    let mut n = ROOTS.lock().unwrap_or_else(|e| e.into_inner());
    *n += 1;
    let all = std::env::temp_dir().join(format!("um-app-tests-{}", std::process::id()));
    if *n == 1 {
        let _ = std::fs::remove_dir_all(&all);
    }
    let dir = all.join(n.to_string());
    std::fs::create_dir_all(&dir).expect("a temp folder");
    upscaler_core::paths::set_root_override(Some(dir));
    open()
}

pub(super) fn game(name: &str, installed: Option<&str>) -> Game {
    Game {
        id: format!("test:{name}"),
        name: name.into(),
        short: name.to_uppercase(),
        bg: 0,
        fg: 0,
        store: "Steam".into(),
        runtime: "Steam".into(),
        has_list: String::new(),
        has: Vec::new(),
        installed: installed.map(str::to_string),
        fsr_from: String::new(),
        anti_cheat: false,
        anti_cheat_name: String::new(),
        has_upscaler: true,
        launchable: true,
        path: "/nowhere".into(),
    }
}

/// An app past its startup: the games listed, the releases and the device read.
pub(super) fn app(games: Vec<Game>, config: AppConfiguration) -> (AppWindow, App) {
    // Once per test thread; a test may open more than one window.
    thread_local!(static BACKEND: () = i_slint_backend_testing::init_no_event_loop());
    BACKEND.with(|_| ());
    let ui = AppWindow::new().expect("a window");
    let session = in_own_root(|| {
        Session::with_options(SessionOptions {
            config: Some(AppConfiguration {
                welcome_shown: true,
                check_app_updates: false,
                check_component_releases: false,
                download_cover_art: false,
                ..config
            }),
            github_base: Some("http://127.0.0.1:9".into()),
            gpu: GpuSource::Fixed(None),
            scanners: Some(Vec::new()),
            steam_root: Some(None),
            ..Default::default()
        })
    });
    let mut app = App::with_session(&ui, session);
    app.games = games;
    app.target = Some("0.9.5".into());
    app.latest_beta = Some("0.9.6-pre1".into());
    app.latest_nightly = Some("nightly-20261218".into());
    app.device_known = true;
    app.releases_known = true;
    app.rebuild_visible();
    (ui, app)
}

pub(super) fn recipe(name: &str, version: Option<&str>) -> InstallRecipe {
    InstallRecipe {
        name: name.into(),
        opti_scaler_version: version.map(str::to_string),
        ..Default::default()
    }
}

/// The version the install that was just started asked for.
fn asked(app: &App, game: usize) -> Option<String> {
    app.retry_of[&app.games[game].id].req.version.clone()
}

/// Lets the next press start another install.
fn finish(app: &mut App) {
    app.busy.clear();
    app.ops.clear();
    app.retry_of.clear();
}

#[test]
fn two_test_windows_do_not_share_settings() {
    let (_ui, a) = app(vec![], AppConfiguration::default());
    let (_ui, b) = app(vec![], AppConfiguration::default());
    a.session
        .update_settings(|c| c.menu_shortcut_key = Some("0x24".into()));
    b.session.update_settings(|_| ());
    assert_eq!(b.session.settings().menu_shortcut_key, None);
}

#[test]
fn update_to_installs_the_version_it_names_on_every_route() {
    let (_ui, mut a) = app(vec![game("a", Some("0.9.4"))], AppConfiguration::default());
    // The page.
    a.open_game(0);
    assert_eq!(a.page_primary(), "Update to 0.9.5");
    a.activate(ids::GAME_MAIN);
    assert_eq!(asked(&a, 0).as_deref(), Some("0.9.5"));
    assert_eq!(a.retry_of["test:a"].verb, "Updating");
    finish(&mut a);
    // "Update and play" from the page's menu.
    a.open_menu(0, 0);
    a.run_menu(1);
    assert_eq!(asked(&a, 0).as_deref(), Some("0.9.5"));
    finish(&mut a);
    // The library's button and menu.
    a.leave_screen();
    assert_eq!(a.home_primary(0), "Update to 0.9.5");
    a.row_action(0, false);
    assert_eq!(asked(&a, 0).as_deref(), Some("0.9.5"));
    finish(&mut a);
    a.open_menu(0, 0);
    a.run_menu(0);
    assert_eq!(asked(&a, 0).as_deref(), Some("0.9.5"));
    // What is remembered of it follows the newest, so the next update moves on.
    assert_eq!(a.retry_of["test:a"].keep.opti_scaler_version, None);
    finish(&mut a);
    // A batch.
    a.checked.insert(0);
    a.open_bulk();
    let plan = a.bulk_plan(a.bulk.as_ref().expect("the dialog"));
    assert_eq!(plan[0].1.version.as_deref(), Some("0.9.5"));
}

#[test]
fn the_page_never_takes_its_version_from_the_default_recipe() {
    let mut cfg = AppConfiguration {
        recipes: vec![recipe("Edge", Some("nightly")), recipe("Calm", None)],
        ..Default::default()
    };
    cfg.game_recipes.insert("test:a".into(), "Calm".into());
    cfg.game_recipes.insert("test:b".into(), "Calm".into());
    let games = vec![game("a", Some("0.9.5")), game("b", None)];
    let (_ui, mut a) = app(games, cfg);
    a.apply_defaults();
    a.open_game(0);
    a.page.dirty = true;
    assert_eq!(a.page_primary(), "Apply changes");
    a.activate(ids::GAME_MAIN);
    assert_eq!(asked(&a, 0).as_deref(), Some("0.9.5"));
    finish(&mut a);
    a.open_game(1);
    a.activate(ids::GAME_MAIN);
    assert_eq!(asked(&a, 1), None, "the newest stable, not the nightly");
}

#[test]
fn a_kept_version_stays_and_is_not_offered_past() {
    let cfg = AppConfiguration {
        recipes: vec![recipe("Held", Some("0.9.4"))],
        ..Default::default()
    };
    let games = vec![game("at", Some("0.9.4")), game("behind", Some("0.9.3"))];
    let (_ui, mut a) = app(games, cfg);
    assert!(a.status_of(0) == Status::Installed);
    assert_eq!(a.home_primary(1), "Update to 0.9.4");
    a.row_action(1, false);
    assert_eq!(asked(&a, 1).as_deref(), Some("0.9.4"));
    assert_eq!(
        a.retry_of["test:behind"]
            .keep
            .opti_scaler_version
            .as_deref(),
        Some("0.9.4")
    );
}

#[test]
fn reinstall_in_the_page_menu_installs() {
    let (_ui, mut a) = app(vec![game("a", Some("0.9.5"))], AppConfiguration::default());
    a.open_game(0);
    assert_eq!(a.page_primary(), "Play");
    assert_eq!(a.build_menu(0, true)[0].label, "Reinstall");
    a.open_menu(0, 0);
    a.run_menu(0);
    assert_eq!(asked(&a, 0).as_deref(), Some("0.9.5"));
    assert_eq!(a.retry_of["test:a"].verb, "Reinstalling");
}

#[test]
fn update_and_reinstall_keep_what_was_installed() {
    let (_ui, mut a) = app(vec![game("a", Some("0.9.4"))], AppConfiguration::default());
    let kept = InstallRecipe {
        advanced: [("Spoof".to_string(), 1), ("Fakenvapi".to_string(), 1)].into(),
        ..Default::default()
    };
    a.remember("test:a", Some(kept));
    let spoofed = |a: &App| {
        let r = &a.retry_of["test:a"].req;
        r.add_fakenvapi && r.spoof == upscaler_core::session::SpoofKind::On
    };
    a.row_action(0, false);
    assert!(spoofed(&a));
    assert_eq!(asked(&a, 0).as_deref(), Some("0.9.5"));
    finish(&mut a);
    a.open_game(0);
    assert!(a.page_custom(), "it differs from the recipe, and says so");
    assert!(a.page_origin().contains("last installed"));
    a.activate(ids::GAME_MAIN);
    assert!(spoofed(&a));
    finish(&mut a);
    // Reset goes to the recipe, and picking the recipe's own version changes nothing.
    a.reset_page();
    assert!(!a.page_custom());
    a.page.picked = Some("0.9.5".into());
    assert!(!a.page_custom());
    assert_eq!(a.page_primary(), "Update to 0.9.5");
    // Picking a recipe for the game replaces what was remembered.
    a.open_game(0);
    a.pick_recipe(0);
    assert!(a.cfg.last_installs.is_empty());
    a.leave_screen();
    a.row_action(0, false);
    assert!(!spoofed(&a));
}

#[test]
fn a_batch_is_not_started_while_one_runs() {
    let (_ui, mut a) = app(
        vec![game("a", None), game("b", None)],
        AppConfiguration::default(),
    );
    a.checked.insert(0);
    a.open_bulk();
    a.confirm_bulk();
    assert!(a.bulk_run.is_some());
    a.checked = [1].into();
    a.open_bulk();
    assert!(a.bulk.is_none(), "no second dialog");
    let plan = vec![(1, a.planned(1, &a.effective_page(1)).expect("a plan"))];
    a.update_games(plan.into_iter().map(|(g, (r, k))| (g, r, k)).collect());
    assert!(!a.busy.contains_key("test:b"));
}

#[test]
fn a_batch_leaves_anti_cheat_games_out() {
    let mut cheat = game("hunt", None);
    cheat.anti_cheat = true;
    let (_ui, mut a) = app(
        vec![game("a", Some("0.9.4")), cheat],
        AppConfiguration::default(),
    );
    a.checked = [0, 1].into();
    assert_eq!(a.bulk_label(&[0, 1]), "Update 1");
    a.open_bulk();
    let b = a.bulk.as_ref().expect("the dialog");
    let plan = a.bulk_plan(b);
    assert_eq!(plan.iter().map(|p| p.0).collect::<Vec<_>>(), [0]);
    let data = a.bulk_data();
    assert_eq!(data.go, "Update");
    assert!(data.go_enabled);
    assert_eq!(data.title, "Update OptiScaler on 1 game");
    assert!(
        data.summary
            .contains("Left out because of anti-cheat: hunt")
    );
    a.close_bulk();
    // Only anti-cheat games ticked: the dialog says why and installs nothing.
    a.checked = [1].into();
    assert_eq!(a.bulk_label(&[1]), "Review selection");
    a.open_bulk();
    assert!(!a.bulk_data().go_enabled);
    a.confirm_bulk();
    assert!(a.bulk_run.is_none() && a.busy.is_empty());
    // The one-game route is still there.
    a.close_bulk();
    a.open_game(1);
    a.activate(ids::GAME_MAIN);
    assert!(a.confirm.is_some());
}

#[test]
fn a_batch_is_named_for_what_it_does() {
    assert_eq!(go_label("Update", 2), "Update 2 games");
    assert_eq!(go_label("Reinstall", 2), "Reinstall on 2 games");
    assert_eq!(
        go_label("Install or update", 3),
        "Install or update on 3 games"
    );
    assert_eq!(done_word(&["Updating", "Updating"]), "updated");
    assert_eq!(done_word(&["Reinstalling"]), "reinstalled");
    assert_eq!(done_word(&["Installing", "Updating"]), "done");
}

#[test]
fn nothing_is_installed_before_this_computer_and_the_releases_are_read() {
    let (_ui, mut a) = app(vec![game("a", None)], AppConfiguration::default());
    a.releases_known = false;
    assert_eq!(a.home_primary(0), "Reading versions...");
    a.row_action(0, false);
    a.open_game(0);
    assert_eq!(a.page_primary(), "Reading versions...");
    a.activate(ids::GAME_MAIN);
    a.checked.insert(0);
    a.open_bulk();
    assert!(a.retry_of.is_empty() && a.bulk.is_none());
    // Offline with checks off: the read still comes back, and Install works.
    let (updates, versions) = read_releases(&a.session);
    a.releases_ready(updates, versions);
    assert_eq!(a.page_primary(), "Install");
    a.activate(ids::GAME_MAIN);
    assert!(!a.retry_of.is_empty());
}

#[test]
fn an_open_page_is_filled_again_when_the_releases_arrive() {
    let cfg = AppConfiguration {
        recipes: vec![recipe("Early", Some("beta"))],
        ..Default::default()
    };
    let (_ui, mut a) = app(vec![game("a", None)], cfg);
    a.releases_known = false;
    a.latest_beta = None;
    a.open_game(0);
    assert_eq!(a.page.follow, None);
    let updates = ComponentUpdates {
        latest_stable: Some("0.9.5".into()),
        latest_beta: Some("0.9.6-pre1".into()),
        ..a.session.component_updates()
    };
    a.releases_ready(updates, Vec::new());
    a.activate(ids::GAME_MAIN);
    assert_eq!(asked(&a, 0).as_deref(), Some("0.9.6-pre1"));
}

#[test]
fn a_recipe_that_names_something_gone_is_said_not_replaced() {
    let mut r = recipe("Mine", None);
    r.fsr4_source = Some("driver:9.9".into());
    let cfg = AppConfiguration {
        recipes: vec![r],
        ..Default::default()
    };
    let (_ui, mut a) = app(vec![game("a", None), game("b", None)], cfg);
    a.row_action(0, false);
    assert!(a.retry_of.is_empty());
    assert!(a.screen == Screen::Game);
    assert!(a.page_origin().contains("the AMD driver files 9.9"));
    a.leave_screen();
    a.checked = [0, 1].into();
    a.open_bulk();
    assert!(a.bulk_plan(a.bulk.as_ref().expect("the dialog")).is_empty());
    assert!(a.bulk_data().summary.contains("Not on this computer"));
}

#[test]
fn settings_are_written_in_order_and_before_the_window_closes() {
    let (_ui, mut a) = app(vec![game("a", None)], AppConfiguration::default());
    // Something slow is queued first: what follows must still be there at the close.
    a.writer
        .write(|_| std::thread::sleep(std::time::Duration::from_millis(300)));
    for theme in ["light", "dark", "system", "light"] {
        a.change(Change::Theme(theme));
    }
    a.change(Change::GameRecipe("test:a".into(), Some("Mine".into())));
    assert!(a.request_close());
    let saved = a.session.settings();
    assert_eq!(saved.theme, "light");
    assert_eq!(saved.game_recipes["test:a"], "Mine");
}

#[test]
fn a_recipe_is_renamed_on_leaving_the_field_and_names_stay_apart() {
    let mut cfg = AppConfiguration {
        recipes: vec![recipe("Standard", None), recipe("Lean", None)],
        ..Default::default()
    };
    cfg.game_recipes.insert("test:a".into(), "Standard".into());
    let (_ui, mut a) = app(vec![game("a", None)], cfg);
    let names = |a: &App| -> Vec<String> { a.recipes().into_iter().map(|r| r.name).collect() };
    a.set_section(4);
    a.click(ids::RCP + 1);
    a.click(ids::RCP_NAME);
    // Typing "Standard 2" passes through "Standard".
    a.set_search("Standard");
    a.set_search("Standard 2");
    assert_eq!(names(&a), ["Standard", "Lean"]);
    a.command(Command::Activate);
    assert_eq!(names(&a), ["Standard", "Standard 2"]);
    assert_eq!(a.cfg.game_recipes["test:a"], "Standard");
    // A name another recipe has is refused.
    a.click(ids::RCP_NAME);
    a.set_search("standard");
    a.click(ids::RCP);
    assert_eq!(names(&a), ["Standard", "Standard 2"]);
    assert!(a.toast.is_some());
}

#[test]
fn a_game_that_does_not_start_says_what_to_do() {
    let (_ui, mut a) = app(vec![game("a", None)], AppConfiguration::default());
    a.launch_failed(
        "test:a",
        "a",
        "No such file or directory (os error 2)".into(),
    );
    let r = &a.results["test:a"];
    assert_eq!(
        r.text,
        "Couldn\u{2019}t start a. Start it from its launcher instead."
    );
    assert!(r.details.contains("os error 2"));
}

#[test]
fn the_side_panel_and_the_list_describe_what_was_installed() {
    let mut cfg = AppConfiguration::default();
    cfg.last_installs.insert(
        "test:a".into(),
        InstallRecipe {
            upscaler: Some("xess".into()),
            fsr4_source: Some("extras:4.0.2".into()),
            ..Default::default()
        },
    );
    let (_ui, mut a) = app(vec![game("a", Some("0.9.4")), game("b", None)], cfg);
    a.opts.sources.push(crate::page::Source {
        label: "FSR 4.0.2".into(),
        sub: String::new(),
        group: "Extras".into(),
        kind: crate::page::SourceKind::Extras("4.0.2".into()),
    });
    a.selected = 0;
    let rows = a.side_rows();
    assert_eq!(rows[0].1, "Installed 0.9.4");
    assert_eq!(rows[1].1, a.opts.upscalers[a.effective_page(0).up].label);
    assert_ne!(rows[1].1, "Whatever OptiScaler picks");
    assert!(rows[2].1.contains("FSR 4.0.2"), "{}", rows[2].1);
    assert!(a.fsr_from(0).contains("FSR 4.0.2"));
    a.selected = 1;
    assert_eq!(a.side_rows()[1].1, "Whatever OptiScaler picks");
}

#[test]
fn undoing_an_unfinished_install_asks_nothing_about_anti_cheat() {
    use upscaler_core::session::{DoctorReport, GameSummary};
    let mut g = game("a", None);
    g.anti_cheat = true;
    let (_ui, mut a) = app(vec![g], AppConfiguration::default());
    a.open_game(0);
    a.page.doctor = Some(DoctorReport {
        game: GameSummary {
            id: "test:a".into(),
            name: "a".into(),
            platform: "Steam".into(),
            install_path: "/nowhere".into(),
            app_id: "1".into(),
            optiscaler_installed: false,
            optiscaler_version: None,
            dlss_version: None,
            dlss_frame_gen_version: None,
            fsr_version: None,
            xess_version: None,
            anti_cheat: Some("Easy Anti-Cheat".into()),
            has_upscaler: true,
            launchable: true,
        },
        checks: Vec::new(),
        healthy: false,
        unfinished_install: true,
    });
    assert_eq!(a.page_primary(), "Repair");
    a.activate(ids::GAME_MAIN);
    assert!(a.confirm.is_none());
    assert!(a.busy.contains_key("test:a"));
}

#[test]
fn what_an_install_placed_is_named_even_when_it_is_not_on_offer() {
    let (_ui, mut a) = app(vec![game("a", None)], AppConfiguration::default());
    let (_, keep) = a.planned(0, &a.effective_page(0)).expect("a plan");
    assert_eq!(keep.fsr4_source, None);
    assert_eq!(keep.fsr4_source_placed.as_deref(), Some("optiscaler"));
    a.games[0].installed = Some("0.9.5".into());
    a.games[0].fsr_from = "from the files".into();
    // No record, or an old one: as before.
    assert_eq!(a.fsr_from(0), "from the files");
    let mut placed = keep;
    placed.fsr4_source_placed = Some("driver:9.9".into());
    a.cfg.last_installs.insert("test:a".into(), placed);
    assert_eq!(a.fsr_from(0), "AMD driver files 9.9");
    assert_eq!(a.side_rows()[2].1, "AMD driver files 9.9");
}

#[test]
fn a_clicked_text_field_takes_the_keyboard() {
    use slint::platform::WindowEvent;
    use std::cell::RefCell;
    use std::rc::Rc;
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(100));

    let (ui, mut a) = app(vec![game("a", None)], AppConfiguration::default());
    let shortcuts = Rc::new(RefCell::new(String::new()));
    let typed = Rc::new(RefCell::new(String::new()));
    let nav = ui.global::<Nav>();
    let seen = shortcuts.clone();
    nav.on_key(move |text, _| seen.borrow_mut().push_str(&text));
    let seen = typed.clone();
    nav.on_search_edited(move |text| *seen.borrow_mut() = text.to_string());
    ui.show().expect("a window");

    let type_x = || {
        for event in [
            WindowEvent::KeyPressed { text: "x".into() },
            WindowEvent::KeyReleased { text: "x".into() },
        ] {
            ui.window().dispatch_event(event);
        }
    };
    for view in [View::Gallery, View::Grid, View::List] {
        a.set_view(view);
        a.set_focus(ids::HERO_DROP);
        settle();
        typed.borrow_mut().clear();
        a.click(ids::SEARCH);
        settle();
        type_x();
        assert_eq!(*typed.borrow(), "x", "{view:?}");
        assert_eq!(*shortcuts.borrow(), "", "{view:?}");
        a.back();
        settle();
    }
}

#[test]
fn letter_shortcuts_do_nothing_while_typing() {
    let (_ui, mut a) = app(vec![game("a", None)], AppConfiguration::default());
    a.click(ids::SEARCH);
    assert!(a.editing);
    for key in ["x", "y", "v", "s", " ", ",", ".", "[", "\u{8}"] {
        a.key(key, false);
    }
    assert!(a.retry_of.is_empty() && a.toast.is_none());
    assert!(a.editing && a.view == View::Gallery && a.screen == Screen::Home);
    for c in [Command::QuickInstall, Command::Play, Command::ChangeView] {
        a.command(c);
    }
    assert!(a.retry_of.is_empty() && a.view == View::Gallery);
}

#[test]
fn nothing_acts_behind_a_dialog_or_a_menu() {
    let shortcuts = ["x", "y", "v", "s", "[", "]", ",", "."];
    for open in ["welcome", "results", "confirm", "bulk", "menu"] {
        let (_ui, mut a) = app(vec![game("a", None)], AppConfiguration::default());
        match open {
            "welcome" => a.welcome = true,
            "results" => a.results_open = true,
            "confirm" => a.ask_anyway(0, "Install", false, false),
            "bulk" => {
                a.checked.insert(0);
                a.open_bulk();
            }
            _ => a.open_menu(0, 0),
        }
        for key in shortcuts {
            a.key(key, false);
        }
        assert!(a.retry_of.is_empty() && a.toast.is_none(), "{open}");
        assert!(
            a.screen == Screen::Home && a.view == View::Gallery,
            "{open}"
        );
        assert!(a.section == 0 && a.store == 0, "{open}");
    }
}

#[test]
fn the_controller_is_ignored_while_the_window_is_away() {
    use upscaler_core::input::{GamepadAction, GamepadEvent, GamepadInput};
    let (_ui, mut a) = app(vec![game("a", None)], AppConfiguration::default());
    let press = |pressed| {
        GamepadEvent::Input(GamepadInput {
            action: GamepadAction::West,
            pressed,
        })
    };
    a.window_focus(true);
    a.window_focus(false);
    a.gamepad(press(true));
    assert!(a.retry_of.is_empty());
    a.window_focus(true);
    a.gamepad(press(true));
    assert!(a.retry_of.is_empty(), "held from before");
    a.gamepad(press(false));
    a.gamepad(press(true));
    assert!(!a.retry_of.is_empty());
}

// ── The view selector belongs to the Library ────────────────────────────────

const VIEW_TABS: [Id; 3] = [ids::VIEW_GALLERY, ids::VIEW_GRID, ids::VIEW_LIST];

#[test]
fn recipes_has_no_view_to_change() {
    let (ui, mut a) = app(
        vec![game("a", None), game("b", None)],
        AppConfiguration::default(),
    );
    a.set_view(View::Grid);
    a.set_section(4);
    a.command(Command::ChangeView);
    for tab in VIEW_TABS {
        assert!(!a.layout().contains(tab));
        a.activate(tab);
    }
    assert!(a.view == View::Grid);
    assert_eq!(ui.get_view(), 1);
    a.set_section(0);
    assert!(a.view == View::Grid, "the Library is as it was left");
    assert!(VIEW_TABS.iter().all(|&t| a.layout().contains(t)));
}

#[test]
fn changing_the_view_stays_on_the_same_game() {
    // The list sorts what needs attention first, so positions differ between views.
    let (_ui, mut a) = app(
        vec![game("a", None), game("b", None), game("c", Some("0.9.0"))],
        AppConfiguration::default(),
    );
    a.set_focus(a.tile_id(a.pos_of(1)));
    for view in [
        View::List,
        View::Grid,
        View::Gallery,
        View::List,
        View::Gallery,
    ] {
        a.set_view(view);
        let pos = a.pos_of(1);
        let want = match view {
            View::List => a.row_id(pos, 1),
            _ => a.tile_id(pos),
        };
        assert_eq!((a.focus, a.selected), (want, 1));
    }
    // The gallery's big button goes with the gallery: on to its game. A control both
    // views have keeps the focus.
    a.set_focus(ids::HERO_MAIN);
    a.set_view(View::List);
    assert_eq!(a.focus, a.row_id(a.pos_of(1), 1));
    a.set_focus(ids::SEARCH);
    a.set_view(View::Grid);
    assert_eq!(a.focus, ids::SEARCH);
}

#[test]
fn focus_survives_the_selector_leaving_and_the_way_back() {
    let (_ui, mut a) = app(
        vec![game("a", None), game("b", None), game("c", None)],
        AppConfiguration::default(),
    );
    // From a game: back on the same one.
    let second = a.tile_id(1);
    a.set_focus(second);
    a.command(Command::NextSection);
    assert!(a.layout().contains(a.focus));
    a.command(Command::PrevSection);
    assert_eq!(a.focus, second);
    assert_eq!(a.pos_of(a.selected), 1);
    // From the selector itself: on to the page now shown.
    a.set_focus(ids::VIEW_LIST);
    a.command(Command::NextSection);
    assert_eq!(a.focus, ids::SEC_RECIPES);
}

#[test]
fn anti_cheat_is_agreed_to_once_on_every_route_to_an_install() {
    let mut g = game("a", None);
    g.anti_cheat = true;
    g.anti_cheat_name = "Easy Anti-Cheat".into();
    let (_ui, mut a) = app(vec![g], AppConfiguration::default());
    // Asked first: nothing starts.
    a.install_default(0, false);
    assert!(a.confirm.is_some() && a.retry_of.is_empty());
    a.confirm = None;
    // Agreed: what starts carries it, from the library as from the page.
    a.anyway_asked.insert("test:a".into());
    a.leave_screen();
    a.install_default(0, false);
    assert!(a.retry_of["test:a"].req.allow_anti_cheat);
    finish(&mut a);
    a.open_game(0);
    a.activate(ids::GAME_MAIN);
    assert!(a.retry_of["test:a"].req.allow_anti_cheat);
}

#[test]
fn an_install_without_agreement_never_claims_it() {
    let (_ui, mut a) = app(vec![game("a", None)], AppConfiguration::default());
    a.row_action(0, false);
    assert!(!a.retry_of["test:a"].req.allow_anti_cheat);
}

#[test]
fn closing_waits_for_a_running_change_and_a_second_try_closes() {
    let (_ui, mut a) = app(
        vec![game("a", None), game("b", None)],
        AppConfiguration::default(),
    );
    assert!(a.request_close(), "nothing runs: it closes");
    a.row_action(0, false);
    a.apply_update();
    assert!(!a.updating, "the app does not replace itself meanwhile");
    assert!(!a.request_close());
    assert!(a.cancels["test:a"].is_cancelled());
    a.row_action(1, false);
    assert!(!a.busy.contains_key("test:b"), "nothing new starts");
    assert!(a.request_close());
}

/// Ids with rows take a whole range, so ranges are compared, not only first ids. A new
/// id has to be listed here with the number of rows it can have.
#[test]
fn no_two_focus_ids_share_a_range() {
    use crate::nav::Id;
    macro_rules! ranges {
        ($($name:ident $rows:expr),* $(,)?) => {
            [$((stringify!($name), ids::$name, ($rows) as Id)),*]
        };
    }
    let recipes = MAX_RECIPES;
    let keys = OVERLAY_KEYS.len() + 1;
    let mut all = ranges![
        SEC_LIBRARY 1, SEC_RECIPES 1, VIEW_GALLERY 1, VIEW_GRID 1, VIEW_LIST 1, SETTINGS 1,
        HERO_MAIN 1, HERO_DROP 1, HERO_CUSTOMISE 1, HERO_CANCEL 1, HERO_RECIPE 1,
        SEARCH 1, FILTER_STORE 1, FILTER_ANTICHEAT 1, FILTER_NOUP 1, FILTER_MORE 1,
        FILTER_INSTALLED 1, FILTER_UPDATES 1, LIST_SORT 1, LIST_SELECTED 1, LIST_UPDATE 1,
        SIDE_FIELD 5, SIDE_MAIN 1, SIDE_DROP 1, SIDE_INI 1, SIDE_CANCEL 1, SIDE_RECIPE 1,
        RECIPE_PICK recipes, RESULT_ACTION 1, RESULT_DETAILS 1, RESULT_DISMISS 1,
        TOAST_VIEW 1, TOAST_CLOSE 1, RESULT_CHOOSE 1, GAME_BACK 1, GAME_RESET 1,
        GAME_RECIPE 1, VER_ROW 1, CHIP 4, VERSION 10, UP_PREV 1, UP_NEXT 1, SRC_ROW 1,
        OMNI_TOGGLE 1, ADV_ROW 1, SOURCE crate::page::SOURCE_IDS, ADV 16, GAME_MAIN 1,
        GAME_DROP 1, OP_CANCEL 1, MENU 20, SET_BACK 1,
        SET_TAB settings_nav::SECTIONS.len(), SET_CHECK 8, SET_THEME 3, SET_SIZE 3,
        SET_CHANNEL 2, SET_NET 10, SET_UPDATE_NOW 1, SET_DONATE 1, SET_UPDATE_APPLY 1,
        SET_LOGS 1, SET_WELCOME 1, SET_UNUSED 1, SET_PAD 1, SET_ANIMATIONS 1, RCP recipes, RCP_NEW 1,
        RCP_NAME 1, RCP_DEFAULT 1, RCP_DELETE 1, RCP_DUP 1, WELCOME_PAD 1, WELCOME_GO 1,
        WELCOME_BACK 1, WELCOME_SKIP 1, WELCOME_SIZE 3, WELCOME_KEY keys,
        WELCOME_VERSION 4, WELCOME_UPSCALER 8, BULK_SETUP 1, BULK_CUSTOM 1, BULK_CANCEL 1,
        BULK_GO 1, BULK_STOP 1, RESULTS_CLOSE 1, CONFIRM_CANCEL 1, CONFIRM_GO 1,
        SET_SCAN 1, SET_FOLDER_PATH 1, SET_FOLDER_BROWSE 1, SET_FOLDER_ADD 1, EMPTY_SCAN 1,
        SET_FOLDER FOLDER_ROWS, APP_MENU_UPDATE 1, APP_MENU_HIDE 1, APP_MENU_SETTINGS 1, BULK_PICK recipes,
        BULK_PICK_OWN 1, SET_KEY keys, SET_IMPORT 5, SET_PATH 1, SET_BROWSE 1, STORAGE 90,
        SWAP 40, TILE 1000, LIST_ROW 4000,
    ];
    let declared = include_str!("nav.rs")
        .lines()
        .filter(|l| l.trim().starts_with("pub const ") && l.contains(": Id = "))
        .count();
    assert_eq!(all.len(), declared, "an id is missing from this list");
    all.sort_by_key(|r| r.1);
    for w in all.windows(2) {
        let ((a, base, rows), (b, next, _)) = (w[0], w[1]);
        assert!(
            base + rows <= next,
            "{a} ({base} + {rows}) runs into {b} ({next})"
        );
    }
}

#[test]
fn a_game_folder_is_written_before_the_scan_that_reads_it() {
    let (_ui, mut a) = app(Vec::new(), AppConfiguration::default());
    let dir = std::env::temp_dir().join(format!("um-folder-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("Found Me")).unwrap();
    std::fs::write(
        dir.join("Found Me").join("foundme.exe"),
        vec![0u8; 2_000_000],
    )
    .unwrap();
    // Something slow is ahead in the queue: the folder is not written, so nothing may be
    // scanned yet.
    a.writer
        .write(|_| std::thread::sleep(std::time::Duration::from_millis(300)));
    a.folder_path = dir.to_string_lossy().into_owned();
    a.add_game_folder();
    assert!(a.scanning);
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(a.session.settings().scan_sources.custom_folders.is_empty());
    assert!(!a.session.has_scanned());
    a.finish_writes();
    assert_eq!(a.session.settings().scan_sources.custom_folders.len(), 1);
    let started = std::time::Instant::now();
    while a.session.games().is_empty() {
        assert!(started.elapsed().as_secs() < 30, "the scan never found it");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(a.session.games()[0].name, "Found Me");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn only_the_answer_for_the_page_that_is_open_offers_updates() {
    let (_ui, mut a) = app(
        vec![game("a", None), game("b", None)],
        AppConfiguration::default(),
    );
    let dll = || vec!["nvngx_dlss.dll".to_string()];
    a.open_game(0);
    let first = a.page_loads;
    assert!(
        a.page.newer.is_empty(),
        "nothing is offered before the answer"
    );
    // Left for the library, then for another game.
    a.screen = Screen::Home;
    a.newer_loaded(first, "test:a", dll());
    assert!(a.page.newer.is_empty());
    a.open_game(1);
    a.newer_loaded(first, "test:a", dll());
    assert!(a.page.newer.is_empty());
    // Opened again: the old answer is not this page's.
    a.open_game(0);
    a.newer_loaded(first, "test:a", dll());
    assert!(a.page.newer.is_empty());
    a.newer_loaded(a.page_loads, "test:a", dll());
    assert_eq!(a.page.newer, dll());
}

// Needs a DLL with a version to read, which only the picture mode can make:
// `cargo test --features screenshots`.
#[cfg(feature = "screenshots")]
#[test]
fn a_silent_archive_offers_nothing_and_holds_nothing_up() {
    // Accepts the connection and never says a word.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    silent.set_nonblocking(true).unwrap();
    let url = format!("http://{}/manifest.json", silent.local_addr().unwrap());
    let dir = std::env::temp_dir().join(format!("um-silent-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("nvngx_dlss.dll"), crate::fixture::pe("3.1.0.0")).unwrap();
    let (_ui, mut a) = app(Vec::new(), AppConfiguration::default());
    let session = Arc::new(in_own_root(|| {
        Session::with_options(SessionOptions {
            config: Some(AppConfiguration {
                swap_repository_downloads: true,
                check_app_updates: false,
                download_cover_art: false,
                ..Default::default()
            }),
            repository_manifest_url: Some(url),
            gpu: GpuSource::Fixed(None),
            scanners: Some(Vec::new()),
            steam_root: Some(None),
            ..Default::default()
        })
    }));
    let added = session.add_game(upscaler_core::models::Game {
        app_id: "silent".into(),
        name: "Silent".into(),
        install_path: dir.to_string_lossy().into_owned(),
        ..Default::default()
    });
    a.session = session;
    a.games = vec![glue::game_from_core(
        &a.session.game_info(&added.id).unwrap().game,
    )];
    a.cfg.swap_repository_downloads = true;
    a.rebuild_visible();
    let started = std::time::Instant::now();
    a.open_game(0);
    // The worker is now waiting on the archive.
    let held = loop {
        if let Ok((stream, _)) = silent.accept() {
            break stream;
        }
        assert!(
            started.elapsed().as_secs() < 30,
            "the archive was never asked"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let asked = std::time::Instant::now();
    a.page.info = a.session.game_info(&added.id).ok();
    a.sync();
    let rows = swap_rows(a.page.info.as_ref().unwrap(), None, &a.page.newer);
    assert!(!rows.is_empty(), "the DLL has its row");
    assert!(rows.iter().all(|r| r.a.is_none()), "and no Update button");
    a.activate(ids::GAME_BACK);
    a.open_game(0);
    assert!(a.session.doctor(&added.id).is_ok());
    assert!(asked.elapsed().as_secs() < 5);
    drop(held);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn nothing_is_promised_or_lit_before_this_computer_is_read() {
    let (ui, mut a) = app(vec![game("a", None)], AppConfiguration::default());
    a.device_known = false;
    a.sync();
    assert_eq!(a.x_label(), "");
    assert!(!ui.get_device().found);
    a.device_known = true;
    a.sync();
    assert_eq!(a.x_label(), "Install");
}
