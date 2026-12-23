// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The welcome: a short setup of four steps that can be skipped at any of them. A choice is
//! saved as it is made; what is not chosen is left as it is.

use super::*;
use crate::Setup;
use upscaler_core::components::upscaler_choice::{Choice, FIDELITYFX_ID};

const HELLO: usize = 0;
const PLAY: usize = 1;
const RECIPE: usize = 2;
const READY: usize = 3;

/// The upscalers the first recipe offers; the older FSR versions are fallbacks for a game
/// that misbehaves, so they are left to Recipes.
const FIRST_UPSCALERS: [&str; 4] = ["auto", "ffx", "dlss", "xess"];

/// One choice of OptiScaler version: what the button says and what the recipe keeps.
#[derive(Debug, Clone, PartialEq)]
struct VersionPick {
    label: String,
    spec: Option<String>,
}

impl App {
    pub(super) fn open_welcome(&mut self) {
        self.welcome = true;
        self.welcome_return = self.focus;
        // Only a first run whose recipe nobody has changed gets a suggestion.
        self.suggest_fsr = !self.cfg.welcome_shown && self.recipe_untouched();
        self.set_welcome_step(HELLO);
    }

    pub(super) fn close_welcome(&mut self) {
        self.welcome = false;
        self.key_capture = false;
        self.focus = self.welcome_return;
        if !self.cfg.welcome_shown {
            self.change(Change::WelcomeShown);
        }
        self.flush_update_toast();
        // What was focused may be gone: with no games the scan leaves no cover to return to.
        self.sync_focus_after_change();
    }

    /// Each step starts on the button that goes on, so A alone walks through, taking what
    /// is shown.
    fn set_welcome_step(&mut self, step: usize) {
        self.welcome_step = step;
        self.welcome_note.clear();
        self.key_capture = false;
        self.focus = ids::WELCOME_GO;
    }

    /// B and Esc: one step back; on the first, the setup is skipped.
    pub(super) fn welcome_back(&mut self) {
        if self.welcome_step == HELLO {
            return self.close_welcome();
        }
        self.set_welcome_step(self.welcome_step - 1);
        self.sync();
    }

    /// What a message about the menu key says: in the setup it is a line on the step, as a
    /// toast would be behind it.
    pub(super) fn menu_key_said(&mut self, kind: i32, text: impl Into<String>) {
        if self.welcome {
            self.welcome_note = text.into();
        } else {
            self.toast(kind, text);
        }
    }

    pub(super) fn welcome_layout(&self) -> Vec<Vec<Id>> {
        let ids_from = |base: Id, n: usize| (0..n).map(move |i| base + i as Id);
        let in_rows = |base: Id, n: usize, per: usize| -> Vec<Vec<Id>> {
            let all: Vec<Id> = ids_from(base, n).collect();
            all.chunks(per).map(<[Id]>::to_vec).collect()
        };
        let buttons = vec![ids::WELCOME_BACK, ids::WELCOME_SKIP, ids::WELCOME_GO];
        match self.welcome_step {
            HELLO => vec![vec![ids::WELCOME_SKIP, ids::WELCOME_GO]],
            PLAY => {
                let mut rows = vec![vec![ids::WELCOME_PAD]];
                rows.extend(in_rows(ids::WELCOME_SIZE, TEXT_SIZES.len(), 3));
                rows.extend(in_rows(ids::WELCOME_KEY, OTHER_KEY + 1, 3));
                rows.push(buttons);
                rows
            }
            RECIPE => {
                let mut rows = in_rows(ids::WELCOME_VERSION, self.version_picks().len(), 2);
                rows.extend(in_rows(
                    ids::WELCOME_UPSCALER,
                    self.upscaler_picks().len(),
                    2,
                ));
                rows.push(buttons);
                rows
            }
            _ => vec![vec![ids::WELCOME_BACK, ids::WELCOME_GO]],
        }
    }

    /// Down into the buttons lands on the one that goes on, not on Back.
    pub(super) fn welcome_move(&self, dir: Dir) -> Id {
        let l = self.layout();
        let next = l.step(self.focus, dir);
        let buttons = self.welcome_layout().pop().unwrap_or_default();
        if dir == Dir::Down && buttons.contains(&next) && !buttons.contains(&self.focus) {
            ids::WELCOME_GO
        } else {
            next
        }
    }

    pub(super) fn activate_welcome(&mut self, id: Id) {
        // Anything else pressed gives up waiting for a key.
        if id != ids::WELCOME_KEY + OTHER_KEY as Id {
            self.key_capture = false;
            self.welcome_note.clear();
        }
        let pick = |base: Id, n: usize| {
            (base..base + n as Id)
                .contains(&id)
                .then(|| (id - base) as usize)
        };
        match id {
            ids::WELCOME_PAD => self.change(Change::Pad(!self.cfg.gamepad_navigation)),
            ids::WELCOME_BACK => return self.welcome_back(),
            ids::WELCOME_SKIP => return self.close_welcome(),
            ids::WELCOME_GO if self.welcome_step == READY => return self.close_welcome(),
            ids::WELCOME_GO => {
                // Going on from the recipe step takes what it shows; skipping does not.
                if self.welcome_step == RECIPE && self.fsr_suggested() {
                    self.edit_default_recipe(|r| r.upscaler = Some(FIDELITYFX_ID.into()));
                }
                self.set_welcome_step(self.welcome_step + 1);
            }
            _ => {
                if let Some(i) = pick(ids::WELCOME_SIZE, TEXT_SIZES.len()) {
                    self.change(Change::TextSize(TEXT_SIZES[i].1));
                    self.apply_look();
                } else if pick(ids::WELCOME_KEY, OVERLAY_KEYS.len() + 1) == Some(OTHER_KEY) {
                    self.key_capture = true;
                    self.welcome_note = "Press the key for the menu. Esc cancels.".into();
                } else if let Some(i) = pick(ids::WELCOME_KEY, OVERLAY_KEYS.len()) {
                    self.change(Change::OverlayKey(OVERLAY_KEYS[i].1.map(str::to_string)));
                } else if let Some(i) = pick(ids::WELCOME_VERSION, self.version_picks().len()) {
                    self.pick_first_version(i);
                } else if let Some(i) = pick(ids::WELCOME_UPSCALER, self.upscaler_picks().len()) {
                    self.pick_first_upscaler(i);
                }
            }
        }
        self.sync();
    }

    // ----- the first recipe ----------------------------------------------------------

    fn first_recipe(&self) -> InstallRecipe {
        self.recipes().swap_remove(self.default_recipe())
    }

    /// The default recipe is the standard one, as it comes.
    fn recipe_untouched(&self) -> bool {
        let standard = InstallRecipe {
            name: "Standard".into(),
            ..Default::default()
        };
        self.recipes() == [standard]
    }

    /// FSR 4 runs on this AMD card, by itself or with the community builds. False until
    /// the card is read.
    fn fsr4_works(&self) -> bool {
        use upscaler_core::gpu::RadeonGeneration as G;
        self.device_known
            && match self.device.generation {
                None | Some(G::NotRadeon) => false,
                Some(G::Rdna4) => true,
                Some(_) => self.faster_refusal.is_none(),
            }
    }

    /// The recipe step shows FSR as chosen: left to itself OptiScaler runs XeSS on some
    /// of the cards FSR 4 works on.
    fn fsr_suggested(&self) -> bool {
        self.suggest_fsr
            && self.fsr4_works()
            && matches!(
                self.first_recipe().upscaler.as_deref(),
                None | Some(FIDELITYFX_ID)
            )
    }

    /// Changes one field of the default recipe and leaves the rest of it as it was.
    fn edit_default_recipe(&mut self, f: impl FnOnce(&mut InstallRecipe)) {
        let mut list = self.recipes();
        let d = self.default_recipe();
        f(&mut list[d]);
        self.change(Change::Recipes(list, d));
        self.apply_defaults();
    }

    /// Newest stable and newest nightly, and what the recipe says now if it is neither.
    fn version_picks(&self) -> Vec<VersionPick> {
        let pick = |label: String, spec: Option<&str>| VersionPick {
            label,
            spec: spec.map(str::to_string),
        };
        let mut picks = vec![
            pick("Newest stable".into(), None),
            pick("Newest nightly".into(), Some("nightly")),
        ];
        let now = self.first_recipe().opti_scaler_version;
        match plan::version_spec(now.as_deref()) {
            None | Some("nightly") => {}
            Some("beta") => picks.push(pick("Newest beta".into(), Some("beta"))),
            Some(kept) => picks.push(pick(format!("Keep {kept}"), Some(kept))),
        }
        picks
    }

    fn version_on(&self, picks: &[VersionPick]) -> usize {
        let now = self.first_recipe().opti_scaler_version;
        let now = plan::version_spec(now.as_deref());
        picks
            .iter()
            .position(|p| p.spec.as_deref() == now)
            .unwrap_or(0)
    }

    fn pick_first_version(&mut self, i: usize) {
        let picks = self.version_picks();
        if i != self.version_on(&picks) {
            let spec = picks[i].spec.clone();
            self.edit_default_recipe(|r| r.opti_scaler_version = spec);
        }
    }

    /// What the version buttons mean today, or empty while no list has been read.
    fn versions_note(&self) -> String {
        let known: Vec<String> = [("stable", &self.target), ("nightly", &self.latest_nightly)]
            .into_iter()
            .filter_map(|(name, v)| v.as_ref().map(|v| format!("the newest {name} is {v}")))
            .collect();
        if known.is_empty() {
            String::new()
        } else {
            format!("Today {}.", known.join(" and "))
        }
    }

    /// The upscalers offered: those this graphics card can use. Until the card is read,
    /// only those every card can; the recipe's own is always shown then.
    fn upscaler_picks(&self) -> Vec<&'static Choice> {
        let now = self.first_recipe().upscaler;
        let own = |c: &Choice| now.as_deref() == Some(c.id);
        self.opts
            .upscalers
            .iter()
            .copied()
            .filter(|c| FIRST_UPSCALERS.contains(&c.id) || own(c))
            .filter(|c| self.device_known || c.requires_gpu_vendor.is_none() || own(c))
            .collect()
    }

    /// An upscaler this card cannot use installs as "whatever OptiScaler picks", the first.
    fn upscaler_on(&self, picks: &[&Choice]) -> usize {
        let now = if self.welcome_step == RECIPE && self.fsr_suggested() {
            Some(FIDELITYFX_ID.to_string())
        } else {
            self.first_recipe().upscaler
        };
        picks
            .iter()
            .position(|c| now.as_deref() == Some(c.id))
            .unwrap_or(0)
    }

    fn pick_first_upscaler(&mut self, i: usize) {
        let picks = self.upscaler_picks();
        let shown = self.upscaler_on(&picks);
        // Pressing any of them is the person's choice: nothing is suggested after it.
        let suggested = std::mem::take(&mut self.suggest_fsr);
        let id = (i != 0).then(|| picks[i].id.to_string());
        // A suggestion is only on screen, so pressing it still has to be saved.
        if i != shown || (suggested && id != self.first_recipe().upscaler) {
            self.edit_default_recipe(|r| r.upscaler = id);
        }
    }

    // ----- what is drawn --------------------------------------------------------------

    fn welcome_summary(&self) -> Vec<LabelValue> {
        let versions = self.version_picks();
        let version = &versions[self.version_on(&versions)];
        let upscalers = self.upscaler_picks();
        let upscaler = upscalers
            .get(self.upscaler_on(&upscalers))
            .map_or("", |c| c.label);
        let (keys, key_on) = self.menu_keys();
        let pad = if self.cfg.gamepad_navigation {
            "On"
        } else {
            "Off"
        };
        [
            ("Controller navigation", pad.to_string()),
            (
                "Text size",
                TEXT_SIZES[self.text_size_index()].0.to_string(),
            ),
            ("OptiScaler menu key", keys[key_on].clone()),
            ("OptiScaler", version.label.clone()),
            ("Upscaler", upscaler.to_string()),
        ]
        .into_iter()
        .map(|(label, value)| LabelValue {
            label: label.into(),
            value: value.into(),
        })
        .collect()
    }

    pub(super) fn sync_welcome(&self, ui: &AppWindow) {
        let setup = ui.global::<Setup>();
        setup.set_step(self.welcome_step as i32);
        setup.set_note(self.welcome_note.as_str().into());
        setup.set_versions_note(self.versions_note().into());
        setup.set_upscaler_note(
            if self.fsr_suggested() {
                "FSR is suggested: FSR 4 works on this card, and OptiScaler's own pick can be XeSS."
            } else {
                ""
            }
            .into(),
        );
        // Rows are updated where they are, so a press does not make the buttons anew.
        macro_rules! rows {
            ($get:ident, $set:ident, $new:expr) => {
                if let Some(m) = fill_model(&setup.$get(), $new) {
                    setup.$set(m);
                }
            };
        }
        let sizes = TEXT_SIZES.map(|t| t.0);
        rows!(
            get_sizes,
            set_sizes,
            choices(ids::WELCOME_SIZE, &sizes, self.text_size_index())
        );
        let (keys, on) = self.menu_keys();
        let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
        rows!(get_keys, set_keys, choices(ids::WELCOME_KEY, &keys, on));
        let picks = self.version_picks();
        let labels: Vec<&str> = picks.iter().map(|p| p.label.as_str()).collect();
        rows!(
            get_versions,
            set_versions,
            choices(ids::WELCOME_VERSION, &labels, self.version_on(&picks))
        );
        let picks = self.upscaler_picks();
        let labels: Vec<&str> = picks.iter().map(|c| c.label).collect();
        rows!(
            get_upscalers,
            set_upscalers,
            choices(ids::WELCOME_UPSCALER, &labels, self.upscaler_on(&picks))
        );
        rows!(get_summary, set_summary, self.welcome_summary());
    }
}
