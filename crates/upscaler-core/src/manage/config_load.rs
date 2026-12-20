// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! `ComponentManagementService.LoadConfiguration`: which config the app starts with.
//!
//! The pure rules live in [`crate::config`] (`misses_a_repository`,
//! `merge_repos_from_template`) and [`crate::net::AppRepository`] (`retarget`); this
//! module is the orchestration around them and the writes it makes.
//!
//! 1. A config.json in the app-data folder is the user's and wins. When any download
//!    source in it is blank (a file saved before that source existed) the sources are
//!    merged in from the install-dir template and the file is rewritten.
//! 2. With no such file, a default config is seeded with the template's sources and saved:
//!    the template is read this once, and never again.
//! 3. The App update repository is retargeted whenever the stored name is one that has
//!    been moved away from, and the file rewritten.
//!
//! Unlike the C# app there is no process-wide shared copy: the caller keeps the returned
//! value and passes it where it is needed.

use crate::config;
use crate::log;
use crate::models::AppConfiguration;
use crate::net::AppRepository;
use std::path::{Path, PathBuf};

/// Where the install-dir template may be: the working directory first, then the folder of
/// the running program.
pub fn default_template_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        out.push(cwd.join("config.json"));
    }
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        out.push(dir.join("config.json"));
    }
    out
}

/// [`load_configuration`] with the app's own config file and template places.
pub fn load_default_configuration() -> AppConfiguration {
    load_configuration(&crate::paths::config_file(), &default_template_candidates())
}

fn merge_from_template(target: &mut AppConfiguration, candidates: &[PathBuf]) {
    let Some(template) = candidates.iter().find(|p| p.is_file()) else {
        return;
    };
    match config::load(template) {
        Ok(t) => config::merge_repos_from_template(target, &t),
        Err(e) => log!("[Config] Failed to merge repos from template: {e}"),
    }
}

/// Loads the configuration as described in the module docs. Never fails: a config file that
/// cannot be read leaves the defaults in use (and the file untouched, so a hand edit gone
/// wrong can be fixed).
pub fn load_configuration(config_file: &Path, template_candidates: &[PathBuf]) -> AppConfiguration {
    let mut cfg;
    if config_file.is_file() {
        cfg = match config::load(config_file) {
            Ok(c) => c,
            Err(e) => {
                log!("[Config] Failed to load configuration, using defaults: {e}");
                return AppConfiguration::default();
            }
        };
        log!("[Config] Loaded from AppData: {}", config_file.display());
        // If core repos are empty (a config generated with blank defaults), or any single
        // repo is missing (a source added in a later version), merge them from the template.
        if config::misses_a_repository(&cfg) {
            merge_from_template(&mut cfg, template_candidates);
            if let Err(e) = config::save(config_file, &cfg) {
                log!("[Config] Failed to save normalized config: {e}");
            }
        }
    } else {
        cfg = AppConfiguration::default();
        merge_from_template(&mut cfg, template_candidates);
        if let Err(e) = config::save(config_file, &cfg) {
            log!("[Config] Failed to persist initial config: {e}");
        }
    }

    // The App repo is written to the user's config on first run and never refreshed from
    // the template, so a repository rename would leave every existing install querying a
    // name we no longer publish to.
    if AppRepository::retarget(&mut cfg.app) {
        match config::save(config_file, &cfg) {
            Ok(()) => log!(
                "[Config] Retargeted App update repo to {}/{}.",
                cfg.app.repo_owner,
                cfg.app.repo_name
            ),
            Err(e) => log!("[Config] Failed to persist App repo migration: {e}"),
        }
    }
    cfg
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{RepositoryConfig, ScanExclusion};

    /// The file form, since NaN window positions make `==` false.
    fn same(c: &AppConfiguration) -> String {
        crate::models::json::to_string(c).unwrap()
    }

    fn template() -> AppConfiguration {
        AppConfiguration {
            app: RepositoryConfig::new("solxii", "upscaler-manager"),
            opti_scaler: RepositoryConfig::new("optiscaler", "OptiScaler"),
            opti_scaler_betas: RepositoryConfig::new("Agustinm28", "OptiScaler-Betas"),
            opti_scaler_nightly: RepositoryConfig::new("optiscaler", "OptiScaler-nightly"),
            opti_scaler_extras: RepositoryConfig::new("Agustinm28", "OptiScaler-Extras"),
            fakenvapi: RepositoryConfig::new("optiscaler", "fakenvapi"),
            nukem_fg: RepositoryConfig::new("Nukem9", "dlssg-to-fsr3"),
            opti_patcher: RepositoryConfig::new("optiscaler", "OptiPatcher"),
            scan_exclusions: vec![ScanExclusion::default()],
            ..Default::default()
        }
    }

    #[test]
    fn a_first_run_is_seeded_from_the_template_and_saved() {
        let tmp = tempfile::tempdir().unwrap();
        let tpl = tmp.path().join("config.json");
        config::save(&tpl, &template()).unwrap();
        let file = tmp.path().join("data").join("config.json");

        let cfg = load_configuration(&file, &[tmp.path().join("missing.json"), tpl]);
        assert_eq!(
            cfg.opti_scaler,
            RepositoryConfig::new("optiscaler", "OptiScaler")
        );
        assert_eq!(cfg.scan_exclusions.len(), 1);
        assert_eq!(same(&config::load(&file).unwrap()), same(&cfg), "persisted");
    }

    #[test]
    fn the_users_file_wins_and_only_blank_sources_are_filled() {
        let tmp = tempfile::tempdir().unwrap();
        let tpl = tmp.path().join("tpl.json");
        config::save(&tpl, &template()).unwrap();
        let file = tmp.path().join("config.json");
        // A config from before the nightlies: no nightly source, a user-chosen language
        // and a user-chosen OptiScaler repository.
        let mut old = template();
        old.opti_scaler_nightly = RepositoryConfig::default();
        old.opti_scaler = RepositoryConfig::new("me", "my-fork");
        old.language = "es".into();
        old.scan_exclusions.clear();
        config::save(&file, &old).unwrap();

        let cfg = load_configuration(&file, &[tpl]);
        assert_eq!(cfg.language, "es");
        assert_eq!(
            cfg.opti_scaler_nightly,
            RepositoryConfig::new("optiscaler", "OptiScaler-nightly")
        );
        // The template's non-empty owner replaces the repo as the C# merge does.
        assert!(!config::misses_a_repository(&cfg));
        assert_eq!(
            config::load(&file).unwrap().opti_scaler_nightly,
            cfg.opti_scaler_nightly
        );
    }

    #[test]
    fn a_complete_file_is_not_rewritten() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("config.json");
        config::save(&file, &template()).unwrap();
        let before = std::fs::read(&file).unwrap();
        let cfg = load_configuration(&file, &[]);
        assert_eq!(cfg.opti_scaler.repo_name, "OptiScaler");
        assert_eq!(std::fs::read(&file).unwrap(), before);
    }

    #[test]
    fn a_superseded_app_repository_is_retargeted_and_saved() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("config.json");
        let mut old = template();
        old.app = RepositoryConfig::new("Agustinm28", "OptiScaler-Client");
        config::save(&file, &old).unwrap();
        let cfg = load_configuration(&file, &[]);
        assert_eq!(cfg.app, AppRepository::current());
        assert_eq!(config::load(&file).unwrap().app, AppRepository::current());
    }

    #[test]
    fn a_corrupt_file_gives_defaults_and_is_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("config.json");
        std::fs::write(&file, "{ not json").unwrap();
        let cfg = load_configuration(&file, &[]);
        assert_eq!(same(&cfg), same(&AppConfiguration::default()));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ not json");
    }
}
