// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! `ComponentManagementService.LoadConfiguration`: which config the app starts with.
//!
//! The pure rules live in [`crate::config`] (`fill_default_sources`) and
//! [`crate::net::AppRepository`] (`retarget`); this module is the orchestration around
//! them and the writes it makes.
//!
//! 1. A config.json in the app-data folder is the user's and wins. With no such file, a
//!    default config is used. A damaged one is renamed (never overwritten) first.
//! 2. Every blank download source gets the built-in one, and the file is written.
//! 3. The App update repository is retargeted whenever the stored name is one that has
//!    been moved away from, and the file rewritten.
//!
//! No other file is read: a config.json beside the program or in the folder it was started
//! from has no say in where downloads come from.
//!
//! Unlike the C# app there is no process-wide shared copy: the caller keeps the returned
//! value and passes it where it is needed.

use crate::config;
use crate::log;
use crate::models::AppConfiguration;
use crate::net::AppRepository;
use std::path::Path;

/// The configuration to start with, and what to tell the user about it.
#[derive(Debug, Clone, Default)]
pub struct Loaded {
    pub config: AppConfiguration,
    /// Set when a damaged settings file was set aside.
    pub notice: Option<String>,
}

/// [`load_configuration`] on the app's own config file.
pub fn load_default_configuration() -> Loaded {
    load_configuration(&crate::paths::config_file())
}

/// Loads the configuration as described in the module docs. Never fails: a damaged file is
/// set aside and the defaults used; one that cannot be opened at all is left untouched.
pub fn load_configuration(config_file: &Path) -> Loaded {
    let _lock = config::lock(config_file)
        .inspect_err(|e| log!("[Config] Could not lock the settings: {e}"))
        .ok();
    let (stored, damaged, writable) = match config::read_current(config_file) {
        Ok((stored, damaged)) => (stored, damaged, true),
        Err(e) => {
            log!("[Config] Failed to load configuration, using defaults: {e}");
            (None, None, false)
        }
    };
    let existed = stored.is_some();
    let mut cfg = stored.unwrap_or_default();
    // The App repo can be stored under a name we no longer publish to.
    let filled = config::fill_default_sources(&mut cfg);
    let retargeted = AppRepository::retarget(&mut cfg.app);
    if writable
        && (!existed || filled || retargeted)
        && let Err(e) = config::save(config_file, &cfg)
    {
        log!("[Config] Failed to save configuration: {e}");
    }
    Loaded {
        config: cfg,
        notice: damaged.as_deref().map(config::damaged_notice),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manage::ComponentManager;
    use crate::models::RepositoryConfig;
    use crate::net::test_server::{Reply, TestServer};
    use crate::net::{CancelToken, GitHubClient, HttpClient};
    use std::time::Duration;

    /// The file form, since NaN window positions make `==` false.
    fn same(c: &AppConfiguration) -> String {
        crate::models::json::to_string(c).unwrap()
    }

    fn filled() -> AppConfiguration {
        let mut c = AppConfiguration {
            app: AppRepository::current(),
            ..Default::default()
        };
        config::fill_default_sources(&mut c);
        c
    }

    fn sources(c: &AppConfiguration) -> [&RepositoryConfig; 8] {
        [
            &c.app,
            &c.opti_scaler,
            &c.opti_scaler_betas,
            &c.opti_scaler_nightly,
            &c.opti_scaler_extras,
            &c.fakenvapi,
            &c.nukem_fg,
            &c.opti_patcher,
        ]
    }

    #[test]
    fn a_new_install_has_every_source_and_the_check_asks_for_them() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("data");
        let file = root.join("config.json");

        let cfg = load_configuration(&file).config;
        assert!(sources(&cfg).iter().all(|r| !r.is_blank()));
        assert!(!cfg.scan_exclusions.is_empty());
        assert_eq!(same(&config::load(&file).unwrap()), same(&cfg), "persisted");
        // The optional third-party source is off, and the file says so.
        assert!(!cfg.source_opti_scaler_extras);
        let written = std::fs::read_to_string(&file).unwrap();
        assert!(
            written.contains("\"SourceOptiScalerExtras\": false"),
            "{written}"
        );

        let server = TestServer::start(|_| Reply::ok("[]"));
        let http = HttpClient::new(None);
        let mut manager = ComponentManager::with_parts(
            root.clone(),
            root.join("Cache"),
            cfg,
            http.clone(),
            GitHubClient::new(http).with_base(&server.url("")),
        )
        .with_timing(|| 1_800_000_000, Duration::ZERO, vec![Duration::ZERO]);
        let _ = manager.check_for_updates(false, &CancelToken::new());
        let asked: Vec<String> = server.requests().iter().map(|r| r.target.clone()).collect();
        for repo in [
            "optiscaler/OptiScaler",
            "Agustinm28/OptiScaler-Betas",
            "optiscaler/OptiScaler-nightly",
            "optiscaler/fakenvapi",
            "optiscaler/OptiPatcher",
        ] {
            let url = format!("/repos/{repo}/releases?per_page=30");
            assert!(asked.contains(&url), "{url} not in {asked:?}");
        }
        assert!(
            asked
                .iter()
                .any(|t| t.starts_with("/repos/Nukem9/dlssg-to-fsr3/")),
            "{asked:?}"
        );
        assert!(
            !asked.iter().any(|t| t.contains("OptiScaler-Extras")),
            "{asked:?}"
        );
    }

    #[test]
    fn an_existing_file_keeps_extras_as_it_had_it() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("config.json");
        // Written while the source was on by default, without the key.
        for (stored, on) in [
            (r#"{ "Language": "it" }"#, true),
            (r#"{ "SourceOptiScalerExtras": true }"#, true),
            (r#"{ "SourceOptiScalerExtras": false }"#, false),
        ] {
            std::fs::write(&file, stored).unwrap();
            // The first start fills in the blank sources and writes the file.
            let cfg = load_configuration(&file).config;
            assert_eq!(cfg.source_opti_scaler_extras, on, "{stored}");
            assert_eq!(config::load(&file).unwrap().source_opti_scaler_extras, on);
            // And so does a later start.
            assert_eq!(
                load_configuration(&file).config.source_opti_scaler_extras,
                on
            );
            let written = std::fs::read_to_string(&file).unwrap();
            let line = format!("\"SourceOptiScalerExtras\": {on}");
            assert!(written.contains(&line), "{written}");
        }
    }

    #[test]
    fn a_written_config_with_blank_sources_is_filled_and_a_chosen_source_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("config.json");
        // What a release without a config.json template used to write.
        config::save(&file, &AppConfiguration::default()).unwrap();
        let cfg = load_configuration(&file).config;
        assert!(sources(&cfg).iter().all(|r| !r.is_blank()));
        assert!(!cfg.scan_exclusions.is_empty());

        let mut old = filled();
        old.opti_scaler_nightly = RepositoryConfig::default();
        old.opti_scaler = RepositoryConfig::new("me", "my-fork");
        old.language = "es".into();
        old.scan_exclusions.clear();
        config::save(&file, &old).unwrap();
        let cfg = load_configuration(&file).config;
        assert_eq!(cfg.language, "es");
        assert_eq!(cfg.opti_scaler, RepositoryConfig::new("me", "my-fork"));
        assert_eq!(cfg.opti_scaler_nightly, filled().opti_scaler_nightly);
        assert!(
            cfg.scan_exclusions.is_empty(),
            "the user's empty list stays"
        );
        assert_eq!(
            config::load(&file).unwrap().opti_scaler_nightly,
            cfg.opti_scaler_nightly
        );
    }

    #[test]
    fn a_complete_file_is_not_rewritten() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("config.json");
        config::save(&file, &filled()).unwrap();
        let before = std::fs::read(&file).unwrap();
        let cfg = load_configuration(&file).config;
        assert_eq!(cfg.opti_scaler.repo_name, "OptiScaler");
        assert_eq!(std::fs::read(&file).unwrap(), before);
    }

    #[test]
    fn a_superseded_app_repository_is_retargeted_and_saved() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("config.json");
        let mut old = filled();
        old.app = RepositoryConfig::new("Agustinm28", "OptiScaler-Client");
        config::save(&file, &old).unwrap();
        let cfg = load_configuration(&file).config;
        assert_eq!(cfg.app, AppRepository::current());
        assert_eq!(config::load(&file).unwrap().app, AppRepository::current());
    }

    #[test]
    fn a_damaged_file_is_set_aside_and_the_user_told_where() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("config.json");
        for (n, kept) in ["config.json.damaged", "config.json.damaged-2"]
            .into_iter()
            .enumerate()
        {
            std::fs::write(&file, format!("{{ not json {n}")).unwrap();
            let loaded = load_configuration(&file);
            assert_eq!(same(&loaded.config), same(&filled()));
            let kept = tmp.path().join(kept);
            assert!(loaded.notice.unwrap().contains(&*kept.to_string_lossy()));
            assert_eq!(
                std::fs::read_to_string(&kept).unwrap(),
                format!("{{ not json {n}")
            );
            assert_eq!(same(&config::load(&file).unwrap()), same(&filled()));
        }
        assert!(load_configuration(&file).notice.is_none());
    }
}
