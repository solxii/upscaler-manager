// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Which choices an install of a game uses, and which version it writes: the recipe, or what
//! was last installed in the game. No Slint types, so the window and the command line can
//! share the rules and they can be tested.

use upscaler_core::components::upscaler_choice;
use upscaler_core::models::version_order::{self, Version};
use upscaler_core::models::{AppConfiguration, InstallRecipe};
use upscaler_core::session::{BackendKind, InstallRequest};

use crate::page::{AdvKind, OMNI_KEY, Options, Page, SourceKind};

/// The newest version of each channel the release lists know.
#[derive(Debug, Clone, Copy, Default)]
pub struct Releases<'a> {
    pub stable: Option<&'a str>,
    pub beta: Option<&'a str>,
    pub nightly: Option<&'a str>,
}

/// A recipe's version choice; `None` follows the newest stable.
pub fn version_spec(spec: Option<&str>) -> Option<&str> {
    spec.filter(|v| !matches!(*v, "" | "auto" | "stable"))
}

/// The version a version choice means now; `None` for the newest stable.
fn follow<'a>(spec: Option<&'a str>, r: Releases<'a>) -> Option<&'a str> {
    match version_spec(spec) {
        None => None,
        Some("beta") => r.beta,
        Some("nightly") => r.nightly,
        Some(v) => Some(v),
    }
}

/// The version an update of a game would write, when one is on offer for these choices. A
/// kept version is only offered to a game older than it, never anything newer.
pub fn offered(installed: Option<&str>, spec: Option<&str>, r: Releases) -> Option<String> {
    let v = installed.filter(|v| version_order::base_version(Some(v)) > Version::new(0, 0))?;
    let older_than = |t: Option<&str>| version_order::is_newer(t, Some(v));
    let target = match version_spec(spec) {
        None => r.stable.filter(|t| older_than(Some(t))),
        // A channel is offered when the game is behind the newest stable, as before.
        Some("beta" | "nightly") => follow(spec, r).filter(|_| older_than(r.stable)),
        Some(pinned) => Some(pinned).filter(|t| older_than(Some(t))),
    };
    target
        .filter(|t| !t.eq_ignore_ascii_case(v))
        .map(str::to_string)
}

/// `opts` with a recipe's choices as its defaults.
pub fn resolve(recipe: &InstallRecipe, mut o: Options, r: Releases) -> Options {
    o.default_source = recipe
        .fsr4_source
        .as_deref()
        .and_then(|k| o.sources.iter().position(|s| s.kind.key() == k))
        .unwrap_or(o.auto_source);
    o.default_omni = o.omni_default(recipe.fsr4_source.as_deref(), recipe.fsr4_builds.as_deref());
    let spec = version_spec(recipe.opti_scaler_version.as_deref());
    o.default_spec = spec.map(str::to_string);
    o.default_version = follow(spec, r).map(str::to_string);
    o.default_profile = recipe
        .profile
        .as_deref()
        .and_then(|name| o.profiles.iter().position(|p| p == name))
        .map_or(0, |i| i + 1);
    o.default_upscaler = recipe
        .upscaler
        .as_deref()
        .and_then(|id| o.upscalers.iter().position(|c| c.id == id))
        .unwrap_or(0);
    o
}

/// What a recipe names that cannot be had here, in words. Without saying so, the
/// default would quietly be installed in its place.
pub fn missing(recipe: &InstallRecipe, o: &Options, r: Releases) -> Vec<String> {
    let mut out = Vec::new();
    match version_spec(recipe.opti_scaler_version.as_deref()) {
        Some("beta") if r.beta.is_none() => out.push("a beta release of OptiScaler".into()),
        Some("nightly") if r.nightly.is_none() => {
            out.push("a nightly release of OptiScaler".into())
        }
        _ => {}
    }
    match recipe.fsr4_source.as_deref() {
        None | Some("" | "optiscaler") => {}
        Some(OMNI_KEY) => {
            if !o.omni_available {
                out.push("several FSR 4 builds, switchable in-game".into());
            } else if let Some(ids) = recipe.fsr4_builds.as_deref()
                && o.multi_positions(ids).len() < ids.len()
            {
                out.push("some of its FSR 4 builds".into());
            }
        }
        Some(key) if !o.sources.iter().any(|s| s.kind.key() == key) => {
            out.push(match key {
                "custom" => source_words(key),
                _ => format!("the {}", source_words(key)),
            });
        }
        Some(_) => {}
    }
    if let Some(name) = recipe.profile.as_deref().filter(|n| !n.is_empty())
        && !o.profiles.iter().any(|p| p == name)
    {
        out.push(format!("the profile \"{name}\""));
    }
    if let Some(id) = recipe.upscaler.as_deref()
        && !o.upscalers.iter().any(|c| c.id == id)
    {
        let label = upscaler_choice::ALL
            .iter()
            .find(|c| c.id == id)
            .map_or(id, |c| c.label);
        out.push(format!("the upscaler {label}"));
    }
    out
}

/// An FSR 4 source in words, from its name in the settings, for one that is not on offer.
pub fn source_words(key: &str) -> String {
    match key.split_once(':') {
        Some(("driver", v)) => format!("AMD driver files {v}"),
        Some(("extras", v)) => format!("FSR 4 build {v}"),
        Some(("faster", _)) => "community FSR 4 build".into(),
        _ if key == "custom" => "your imported FSR 4 DLLs".into(),
        _ => format!("FSR 4 source \"{key}\""),
    }
}

/// The FSR 4 files `request` places, named as the settings name a source.
pub fn placed(request: &InstallRequest) -> Option<String> {
    let kind = match request.backend {
        BackendKind::Default => match request.driver_files.first() {
            Some(d) => SourceKind::Driver(d.version.clone()),
            None => SourceKind::OptiScaler,
        },
        BackendKind::Int8 => SourceKind::Extras(request.int8_version.clone()?),
        BackendKind::Faster => SourceKind::Faster(request.faster_kind),
        BackendKind::Custom => SourceKind::Custom,
        BackendKind::Omniloader => return Some(OMNI_KEY.into()),
    };
    Some(kind.key())
}

/// A page holding a recipe's choices.
pub fn recipe_page(game: usize, recipe: &InstallRecipe, opts: &Options, r: Releases) -> Page {
    let o = resolve(recipe, opts.clone(), r);
    let mut page = Page::new(game, &o);
    for (i, a) in o.adv.iter().enumerate() {
        if a.kind == AdvKind::Profile {
            continue;
        }
        if let Some(&v) = recipe.advanced.get(&format!("{:?}", a.kind)) {
            page.adv[i] = v.min(a.options.len().saturating_sub(1));
        }
    }
    page
}

/// The choices an update, a reinstall or a repair of game `id` keeps: what was last
/// installed there, else the game's recipe. A game without OptiScaler goes by its recipe.
pub fn effective(cfg: &AppConfiguration, id: &str, installed: bool) -> InstallRecipe {
    cfg.last_installs
        .get(id)
        .filter(|_| installed)
        .cloned()
        .unwrap_or_else(|| cfg.recipes_or_standard()[cfg.recipe_for_game(id)].clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: Releases = Releases {
        stable: Some("0.9.5"),
        beta: Some("0.9.6-pre1"),
        nightly: Some("nightly-20261218"),
    };

    #[test]
    fn an_update_is_offered_up_to_what_the_choices_follow() {
        let o = |v, spec| offered(Some(v), spec, R);
        assert_eq!(o("0.9.4", None).as_deref(), Some("0.9.5"));
        assert_eq!(o("0.9.4", Some("stable")).as_deref(), Some("0.9.5"));
        assert_eq!(o("0.9.5", None), None);
        assert_eq!(o("0.9.4", Some("beta")).as_deref(), Some("0.9.6-pre1"));
        assert_eq!(
            o("0.9.4", Some("nightly")).as_deref(),
            Some("nightly-20261218")
        );
        // A kept version: up to it, and never past it.
        assert_eq!(o("0.9.3", Some("0.9.4")).as_deref(), Some("0.9.4"));
        assert_eq!(o("0.9.4", Some("0.9.4")), None);
        assert_eq!(o("0.9.5", Some("0.9.4")), None);
        assert_eq!(offered(None, None, R), None);
        assert_eq!(offered(Some("?"), None, R), None);
        assert_eq!(offered(Some("0.9.4"), None, Releases::default()), None);
    }

    #[test]
    fn what_a_recipe_names_and_is_not_here_is_said() {
        let o = Options::basic(None);
        assert!(missing(&InstallRecipe::default(), &o, R).is_empty());
        let r = InstallRecipe {
            opti_scaler_version: Some("beta".into()),
            fsr4_source: Some("driver:2.4.0".into()),
            profile: Some("Mine".into()),
            upscaler: Some("nothing".into()),
            ..Default::default()
        };
        assert_eq!(
            missing(&r, &o, Releases::default()),
            [
                "a beta release of OptiScaler",
                "the AMD driver files 2.4.0",
                "the profile \"Mine\"",
                "the upscaler nothing"
            ]
        );
        // A kept version is asked for by name, listed or not.
        let kept = InstallRecipe {
            opti_scaler_version: Some("0.7.0".into()),
            ..Default::default()
        };
        assert!(missing(&kept, &o, Releases::default()).is_empty());
    }

    #[test]
    fn what_was_installed_beats_the_recipe_only_while_it_is_installed() {
        let mut cfg = AppConfiguration::default();
        let record = InstallRecipe {
            upscaler: Some("xess".into()),
            ..Default::default()
        };
        cfg.last_installs.insert("a".into(), record.clone());
        assert_eq!(effective(&cfg, "a", true), record);
        assert_eq!(effective(&cfg, "a", false).name, "Standard");
        assert_eq!(effective(&cfg, "b", true).name, "Standard");
    }
}
