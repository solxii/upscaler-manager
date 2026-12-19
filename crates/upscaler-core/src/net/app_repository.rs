// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Services/AppRepository.cs: where this app's own releases come from.
//!
//! The repository is copied into the user's config on first run and never refreshed from
//! the shipped template, so a move would leave every existing install checking a place
//! we no longer publish to - silently, since a failed update check just reports "no
//! update". Superseded names and owners are listed here so the stored value is corrected
//! the next time the app starts.

use crate::models::RepositoryConfig;

pub const CURRENT_OWNER: &str = "solxii";
pub const CURRENT_NAME: &str = "upscaler-manager";

/// Repository names this app has published under before.
const SUPERSEDED_NAMES: &[&str] = &[
    "Optiscaler-Client", // configs inherited from the project this was forked from
];

/// Owners the app has published under, and the repository names it used there. Moving
/// away from an owner only retargets those names: another repository under the same
/// owner (a fork, say) is a deliberate choice.
const SUPERSEDED_OWNERS: &[(&str, &[&str])] =
    &[("filobus97", &["upscaler-manager", "optiscaler-manager"])];

/// The file the support page points at.
pub const SUPPORT_PAGE_FILE: &str = "DONATE.md";

pub struct AppRepository;

impl AppRepository {
    pub fn current() -> RepositoryConfig {
        RepositoryConfig::new(CURRENT_OWNER, CURRENT_NAME)
    }

    pub fn repository_url() -> String {
        format!("https://github.com/{CURRENT_OWNER}/{CURRENT_NAME}")
    }

    /// A page in the repository rather than a donation platform link baked into the
    /// build: platforms come and go and a shipped binary cannot be corrected. `blob/HEAD`
    /// so the link survives the default branch being renamed.
    pub fn support_page_url() -> String {
        format!("{}/blob/HEAD/{SUPPORT_PAGE_FILE}", Self::repository_url())
    }

    /// True when a stored config points somewhere we no longer publish: nowhere at all,
    /// a name we have moved away from, or the previous owner's copy of this app. A
    /// repository the user set deliberately is left alone.
    pub fn needs_retargeting(stored: Option<&RepositoryConfig>) -> bool {
        let Some(stored) = stored else {
            return true;
        };
        if stored.repo_owner.trim().is_empty() || stored.repo_name.trim().is_empty() {
            return true;
        }
        if SUPERSEDED_NAMES
            .iter()
            .any(|n| n.eq_ignore_ascii_case(&stored.repo_name))
        {
            return true;
        }
        SUPERSEDED_OWNERS.iter().any(|(owner, names)| {
            owner.eq_ignore_ascii_case(&stored.repo_owner)
                && names
                    .iter()
                    .any(|n| n.eq_ignore_ascii_case(&stored.repo_name))
        })
    }

    /// Points `stored` at the current repository when it needs it. Returns whether it
    /// changed anything, so the caller knows to save the config.
    pub fn retarget(stored: &mut RepositoryConfig) -> bool {
        if Self::needs_retargeting(Some(stored)) {
            *stored = Self::current();
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(o: &str, n: &str) -> RepositoryConfig {
        RepositoryConfig::new(o, n)
    }

    #[test]
    fn the_app_publishes_under_solxii() {
        assert_eq!(AppRepository::current(), repo("solxii", "upscaler-manager"));
        assert_eq!(
            AppRepository::repository_url(),
            "https://github.com/solxii/upscaler-manager"
        );
    }

    #[test]
    fn a_config_already_pointing_at_the_current_repo_is_left_alone() {
        assert!(!AppRepository::needs_retargeting(Some(
            &AppRepository::current()
        )));
    }

    #[test]
    fn the_previous_owners_copy_is_retargeted_to_solxii() {
        for name in ["upscaler-manager", "optiscaler-manager", "Upscaler-Manager"] {
            let mut stored = repo("filobus97", name);
            assert!(AppRepository::needs_retargeting(Some(&stored)), "{name}");
            assert!(AppRepository::retarget(&mut stored));
            assert_eq!(stored, repo("solxii", "upscaler-manager"));
        }
    }

    #[test]
    fn another_repository_of_the_old_owner_is_a_deliberate_choice() {
        assert!(!AppRepository::needs_retargeting(Some(&repo(
            "filobus97",
            "their-own-fork"
        ))));
    }

    #[test]
    fn a_repo_the_project_has_moved_away_from_is_retargeted() {
        assert!(AppRepository::needs_retargeting(Some(&repo(
            "filobus97",
            "Optiscaler-Client"
        ))));
        assert!(AppRepository::needs_retargeting(Some(&repo(
            "Agustinm28",
            "optiscaler-client"
        ))));
    }

    #[test]
    fn an_incomplete_config_is_retargeted() {
        for (o, n) in [
            ("", ""),
            ("filobus97", ""),
            ("", "optiscaler-manager"),
            ("   ", "   "),
        ] {
            assert!(
                AppRepository::needs_retargeting(Some(&repo(o, n))),
                "{o:?}/{n:?}"
            );
        }
    }

    #[test]
    fn a_missing_config_is_retargeted() {
        assert!(AppRepository::needs_retargeting(None));
    }

    #[test]
    fn a_repository_the_user_chose_is_not_overridden() {
        let mut stored = repo("someone", "their-own-fork");
        assert!(!AppRepository::retarget(&mut stored));
        assert_eq!(stored, repo("someone", "their-own-fork"));
    }

    #[test]
    fn the_support_page_is_built_from_the_repository_rather_than_hardcoded() {
        assert_eq!(
            AppRepository::support_page_url(),
            format!("https://github.com/{CURRENT_OWNER}/{CURRENT_NAME}/blob/HEAD/DONATE.md")
        );
    }

    #[test]
    fn the_support_page_uses_head_so_a_default_branch_rename_does_not_break_it() {
        let url = AppRepository::support_page_url();
        assert!(url.contains("/blob/HEAD/") && !url.contains("/blob/main/"));
    }

    #[test]
    fn the_support_page_file_actually_exists_in_the_repository() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert!(
            root.join(SUPPORT_PAGE_FILE).is_file(),
            "the Support button would open a 404"
        );
    }
}
