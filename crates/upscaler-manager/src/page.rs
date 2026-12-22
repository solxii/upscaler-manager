// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The game page's choices and how they become an `InstallRequest`. No Slint types: the
//! rules live here so they can be tested; `app.rs` draws them.

use upscaler_core::components::upscaler_choice::{self, Choice};
use upscaler_core::gpu::{GpuInfo, GpuVendor};
use upscaler_core::models::InstallRecipe;
use upscaler_core::session::{
    AmdDriverInfo, BackendKind, Channel, DoctorReport, DriverRef, FasterKind, GameInfo,
    IMPORTED_DLLS, InstallPreviewReport, InstallRequest, ModelKind, OPTISCALER_OWN,
    OmniBuildOption, SpoofKind, VersionEntry,
};

/// Where FSR 4 comes from, one row of the "FSR 4 from" picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// The name the source publishes it under.
    pub label: String,
    /// What the source itself says about it, or empty.
    pub sub: String,
    /// The heading it is listed under: "OptiScaler's own", "Your AMD driver files",
    /// "Your imported DLLs", or a third-party source by name.
    pub group: String,
    pub kind: SourceKind,
}

impl Source {
    /// The one way a source is named outside the picker: in the recipe line, the list
    /// column and the grid pane.
    pub fn full(&self) -> String {
        match self.kind {
            SourceKind::OptiScaler => self.label.clone(),
            _ => format!("{} \u{B7} {}", self.label, self.group),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceKind {
    /// OptiScaler's own files.
    OptiScaler,
    Faster(FasterKind),
    /// A community INT8 build, by version.
    Extras(String),
    /// Every DLL the person imported.
    Custom,
    /// Imported AMD driver files, by driver version.
    Driver(String),
    /// One build of the omniloader's list, by build id (only in the several-builds list).
    Build(String),
}

impl SourceKind {
    /// The name kept in config.json for the default install.
    pub fn key(&self) -> String {
        match self {
            SourceKind::OptiScaler => "optiscaler".into(),
            SourceKind::Faster(FasterKind::Exact) => "faster:exact".into(),
            SourceKind::Faster(FasterKind::Lossy) => "faster:lossy".into(),
            SourceKind::Faster(FasterKind::LiteExact) => "faster:lite-exact".into(),
            SourceKind::Faster(FasterKind::LiteLossy) => "faster:lite-lossy".into(),
            SourceKind::Extras(v) => format!("extras:{v}"),
            SourceKind::Custom => "custom".into(),
            SourceKind::Driver(v) => format!("driver:{v}"),
            SourceKind::Build(id) => id.clone(),
        }
    }
}

/// The name `config.json` keeps for "several builds, switchable in-game".
pub const OMNI_KEY: &str = "omni";

/// The Advanced rows, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdvKind {
    Model,
    Force,
    Watermark,
    Fakenvapi,
    Nukem,
    Spoof,
    Profile,
}

#[derive(Debug, Clone)]
pub struct AdvDef {
    pub kind: AdvKind,
    pub group: &'static str,
    pub label: String,
    pub options: Vec<String>,
    /// Only matters when FSR runs.
    pub fsr_only: bool,
}

/// What the session offers on this machine, loaded once after the scan.
#[derive(Debug, Clone)]
pub struct Options {
    /// The single-choice list.
    pub sources: Vec<Source>,
    /// The several-builds list: every build the omniloader could load, each on its own.
    pub multi: Vec<Source>,
    /// The omniloader is in this build of the app and there is more than one build to load.
    pub omni_available: bool,
    /// What a quick install loads when it is several builds, as positions in `multi`.
    pub default_omni: Option<Vec<usize>>,
    /// What a quick install uses: the person's choice from Settings, else `auto_source`.
    pub default_source: usize,
    /// What the app would pick for this machine.
    pub auto_source: usize,
    /// The OptiScaler version a quick install writes; `None` is the newest stable.
    pub default_version: Option<String>,
    /// The choice behind it: "beta", "nightly", a kept version, or `None`.
    pub default_spec: Option<String>,
    /// The ini profile a quick install writes: 0 is OptiScaler's own, n is `profiles[n - 1]`.
    pub default_profile: usize,
    /// The upscaler a quick install picks, by position in `upscalers`.
    pub default_upscaler: usize,
    pub drivers: Vec<AmdDriverInfo>,
    pub adv: Vec<AdvDef>,
    /// Non-default OptiScaler.ini profiles, by name (`adv` option n + 1 is `profiles[n]`).
    pub profiles: Vec<String>,
    pub upscalers: Vec<&'static Choice>,
    /// Nukem's DLL is in the cache, so the add-on can be switched on.
    pub nukem_cached: bool,
    /// The build "FSR 4 without OptiScaler" sets up (the first the session offers).
    pub fsr4_build: Option<String>,
}

impl Options {
    /// What there is before the session has answered: OptiScaler's own files and every
    /// advanced switch at its default.
    pub fn basic(gpu: Option<&GpuInfo>) -> Self {
        let mut o = Options {
            sources: vec![optiscaler_own()],
            multi: Vec::new(),
            omni_available: false,
            default_omni: None,
            default_source: 0,
            auto_source: 0,
            default_version: None,
            default_spec: None,
            default_profile: 0,
            default_upscaler: 0,
            drivers: Vec::new(),
            adv: Vec::new(),
            profiles: Vec::new(),
            upscalers: upscaler_choice::available_for(vendor_name(gpu)),
            nukem_cached: false,
            fsr4_build: None,
        };
        o.adv = advanced_rows(&o.profiles);
        o
    }

    /// The pickers from the session's build options. Every name is the one the build's
    /// source gives it; the lists only group them.
    pub fn from_session(
        builds: &[OmniBuildOption],
        drivers: Vec<AmdDriverInfo>,
        profiles: Vec<String>,
        omni_available: bool,
        driver_files_needed: bool,
        gpu: Option<&GpuInfo>,
        nukem_cached: bool,
    ) -> Self {
        let mut sources: Vec<Source> = Vec::new();
        let mut multi: Vec<Source> = Vec::new();
        let mut customs: Vec<&str> = Vec::new();
        for b in builds {
            let (source, value) = b.id.split_once(':').unwrap_or((b.id.as_str(), ""));
            let kind = match source {
                "optiscaler" => SourceKind::OptiScaler,
                "faster" => SourceKind::Faster(FasterKind::from_id(value)),
                "extras" => SourceKind::Extras(value.to_string()),
                "custom" => SourceKind::Custom,
                "driver" => SourceKind::Driver(value.to_string()),
                _ => continue,
            };
            let sub = match kind {
                SourceKind::OptiScaler => "as it ships".to_string(),
                _ => b.note.clone().unwrap_or_default(),
            };
            let one = Source {
                label: b.label.clone(),
                sub,
                group: b.group.clone(),
                kind: kind.clone(),
            };
            multi.push(Source {
                kind: SourceKind::Build(b.id.clone()),
                ..one.clone()
            });
            if kind == SourceKind::Custom {
                customs.push(&b.label);
                continue;
            }
            sources.push(one);
        }
        // "Install" lays every imported DLL over the release, so they are one row.
        if !customs.is_empty() {
            let at = sources
                .iter()
                .position(|s| matches!(s.kind, SourceKind::Driver(_)))
                .unwrap_or(sources.len());
            sources.insert(
                at,
                Source {
                    label: customs.join(", "),
                    sub: String::new(),
                    group: IMPORTED_DLLS.into(),
                    kind: SourceKind::Custom,
                },
            );
        }
        // The lists have room for 38 rows; when there are more, the oldest extras builds
        // are the ones left off.
        for list in [&mut sources, &mut multi] {
            while list.len() > MAX_SOURCES {
                let extras = |s: &Source| match &s.kind {
                    SourceKind::Extras(_) => true,
                    SourceKind::Build(id) => id.starts_with("extras:"),
                    _ => false,
                };
                match list.iter().rposition(extras) {
                    Some(i) => list.remove(i),
                    None => break,
                };
            }
            list.truncate(MAX_SOURCES);
        }
        if sources.is_empty() {
            sources.push(optiscaler_own());
        }
        // Linux has no AMD driver store for OptiScaler to find its files in, so imported
        // driver files are the default there; otherwise OptiScaler's own.
        let default_source = if driver_files_needed {
            sources
                .iter()
                .position(|s| matches!(s.kind, SourceKind::Driver(_)))
        } else {
            None
        }
        .or_else(|| {
            sources
                .iter()
                .position(|s| s.kind == SourceKind::OptiScaler)
        })
        .unwrap_or(0);
        let adv = advanced_rows(&profiles);
        Options {
            omni_available: omni_available && multi.len() > 1,
            multi,
            default_omni: None,
            sources,
            default_source,
            auto_source: default_source,
            default_version: None,
            default_spec: None,
            default_profile: 0,
            default_upscaler: 0,
            drivers,
            adv,
            profiles,
            upscalers: upscaler_choice::available_for(vendor_name(gpu)),
            nukem_cached,
            fsr4_build: None,
        }
    }

    /// Positions in `multi` of the builds with these ids, those no longer on offer left out.
    pub fn multi_positions(&self, ids: &[String]) -> Vec<usize> {
        self.multi
            .iter()
            .enumerate()
            .filter(|(_, s)| matches!(&s.kind, SourceKind::Build(id) if ids.contains(id)))
            .map(|(i, _)| i)
            .collect()
    }

    /// The build ids of these positions in `multi`.
    pub fn multi_ids(&self, picks: &[usize]) -> Vec<String> {
        picks
            .iter()
            .filter_map(|&i| self.multi.get(i))
            .map(|s| s.kind.key())
            .collect()
    }

    /// The several-builds default a recipe asks for: its own builds, or, for an "omni"
    /// recipe from before the builds could be chosen, every build on offer. `None`: the
    /// recipe is not several builds, or none of its builds is on offer any more.
    pub fn omni_default(
        &self,
        source: Option<&str>,
        builds: Option<&[String]>,
    ) -> Option<Vec<usize>> {
        if source != Some(OMNI_KEY) || !self.omni_available {
            return None;
        }
        let picks = match builds {
            Some(ids) => self.multi_positions(ids),
            None => (0..self.multi.len()).collect(),
        };
        (!picks.is_empty()).then_some(picks)
    }

    /// Where one single choice sits in the several-builds list: the build itself, or, for
    /// the imported DLLs, each of them.
    pub fn picks_for(&self, source: Option<&Source>) -> Vec<usize> {
        let Some(source) = source else {
            return Vec::new();
        };
        let wanted = |id: &str| match &source.kind {
            SourceKind::Custom => id.starts_with("custom:"),
            kind => kind.key() == id,
        };
        self.multi
            .iter()
            .enumerate()
            .filter(|(_, s)| matches!(&s.kind, SourceKind::Build(id) if wanted(id)))
            .map(|(i, _)| i)
            .collect()
    }

    /// The several-builds row's summary: the names, in the order they load.
    pub fn picks_summary(&self, picks: &[usize]) -> String {
        let names: Vec<&str> = picks
            .iter()
            .filter_map(|&i| self.multi.get(i))
            .map(|s| s.label.as_str())
            .collect();
        format!("Several builds: {}", names.join(", "))
    }
}

/// OptiScaler's own files, the first choice of the list.
fn optiscaler_own() -> Source {
    Source {
        label: OPTISCALER_OWN.into(),
        sub: "as it ships".into(),
        group: OPTISCALER_OWN.into(),
        kind: SourceKind::OptiScaler,
    }
}

/// Rows a list holds (the focus ids for them are `ids::SOURCE` and the 40 after).
pub const MAX_SOURCES: usize = 38;
/// Focus ids reserved from `ids::SOURCE`.
pub const SOURCE_IDS: i32 = 40;

fn vendor_name(gpu: Option<&GpuInfo>) -> Option<&'static str> {
    match gpu.map(|g| g.vendor) {
        Some(GpuVendor::Nvidia) => Some("Nvidia"),
        Some(GpuVendor::Amd) => Some("AMD"),
        Some(GpuVendor::Intel) => Some("Intel"),
        _ => None,
    }
}

fn advanced_rows(profiles: &[String]) -> Vec<AdvDef> {
    let onoff = || vec!["Off".to_string(), "On".to_string()];
    let mut profile_options = vec!["Default".to_string()];
    profile_options.extend(profiles.iter().cloned());
    vec![
        AdvDef {
            kind: AdvKind::Model,
            group: "FSR 4",
            label: "Model".into(),
            options: ["Auto", "FP8", "INT8", "INT8 for RDNA 2", "INT8 Lite"]
                .map(String::from)
                .to_vec(),
            fsr_only: true,
        },
        AdvDef {
            kind: AdvKind::Force,
            group: "FSR 4",
            label: "Run FSR 4 where OptiScaler says this GPU can\u{2019}t".into(),
            options: onoff(),
            fsr_only: true,
        },
        AdvDef {
            kind: AdvKind::Watermark,
            group: "FSR 4",
            label: "Show the FSR 4 watermark".into(),
            options: onoff(),
            fsr_only: true,
        },
        AdvDef {
            kind: AdvKind::Fakenvapi,
            group: "Add-ons",
            label: "fakenvapi \u{B7} Reflex to Anti-Lag 2 or LatencyFlex".into(),
            options: onoff(),
            fsr_only: false,
        },
        AdvDef {
            kind: AdvKind::Nukem,
            group: "Add-ons",
            label: "Nukem DLSSG-to-FSR3 frame generation".into(),
            options: onoff(),
            fsr_only: false,
        },
        AdvDef {
            kind: AdvKind::Spoof,
            group: "Nvidia override",
            label: "Report an Nvidia GPU".into(),
            options: [
                "Off",
                "Always, ignoring game exceptions",
                "Automatic, decided per game",
                "OptiPatcher, patches the game",
            ]
            .map(String::from)
            .to_vec(),
            fsr_only: false,
        },
        AdvDef {
            kind: AdvKind::Profile,
            group: "OptiScaler.ini",
            label: "Profile".into(),
            options: profile_options,
            fsr_only: false,
        },
    ]
}

/// State of the game page (and of the recipe editor).
#[derive(Debug, Clone)]
pub struct Page {
    pub game: usize,
    pub ver_open: bool,
    pub chan: Option<Channel>,
    /// A version the person picked here; `None` goes by the page's own recipe.
    pub picked: Option<String>,
    /// What the page's recipe says about the version ("beta", "nightly", a kept version or
    /// `None` for the newest stable), and the version that means now.
    pub follow_spec: Option<String>,
    pub follow: Option<String>,
    pub up: usize,
    pub src_open: bool,
    pub src: usize,
    /// "Several builds, switchable in-game" is on: the choice is `picks` of `Options::multi`.
    pub omni: bool,
    /// Positions in `Options::multi`, in the order they load; never empty while `omni`.
    pub picks: Vec<usize>,
    pub adv_open: bool,
    pub adv: Vec<usize>,
    pub dirty: bool,
    pub info: Option<GameInfo>,
    /// The DLLs of the game for which a strictly newer build exists.
    pub newer: Vec<String>,
    pub doctor: Option<DoctorReport>,
    pub preview: Option<InstallPreviewReport>,
    /// Counts up with every change, so a late answer for an old choice is dropped.
    pub seq: u64,
}

pub const CHANNELS: [Option<Channel>; 4] = [
    None,
    Some(Channel::Stable),
    Some(Channel::Beta),
    Some(Channel::Nightly),
];

impl Page {
    pub fn new(game: usize, opts: &Options) -> Self {
        Page {
            game,
            ver_open: false,
            chan: None,
            picked: None,
            follow_spec: opts.default_spec.clone(),
            follow: opts.default_version.clone(),
            up: opts.default_upscaler,
            src_open: false,
            src: opts.default_source,
            omni: opts.default_omni.is_some(),
            picks: opts.default_omni.clone().unwrap_or_default(),
            adv_open: false,
            adv: opts
                .adv
                .iter()
                .map(|a| {
                    if a.kind == AdvKind::Profile {
                        opts.default_profile
                    } else {
                        0
                    }
                })
                .collect(),
            dirty: false,
            newer: Vec::new(),
            info: None,
            doctor: None,
            preview: None,
            seq: 0,
        }
    }

    /// The list the picker shows: every build with ticks, or the single choices.
    pub fn shown_sources<'a>(&self, opts: &'a Options) -> &'a [Source] {
        if self.omni {
            &opts.multi
        } else {
            &opts.sources
        }
    }

    /// The "FSR 4 from" row's value.
    pub fn source_name(&self, opts: &Options) -> String {
        if self.omni && !self.picks.is_empty() {
            opts.picks_summary(&self.picks)
        } else {
            opts.sources
                .get(self.src)
                .map(Source::full)
                .unwrap_or_default()
        }
    }

    /// The switch under the list. Turning it on starts from what was chosen; at least one
    /// build stays ticked.
    pub fn toggle_omni(&mut self, opts: &Options) {
        self.omni = !self.omni;
        if self.omni {
            self.picks = opts.picks_for(opts.sources.get(self.src));
            if self.picks.is_empty() {
                self.picks = vec![0];
            }
        }
    }

    /// Ticks or unticks row `i` of the several-builds list. False when nothing changed: no
    /// such row, or it is the last one ticked.
    pub fn toggle_pick(&mut self, i: usize, opts: &Options) -> bool {
        if i >= opts.multi.len() {
            return false;
        }
        match self.picks.iter().position(|&p| p == i) {
            Some(at) if self.picks.len() > 1 => {
                self.picks.remove(at);
            }
            Some(_) => return false,
            None => self.picks.push(i),
        }
        true
    }

    /// Escape or B with a picker open: closes one picker and says which row opened it, so
    /// the focus can go back there. The one that holds the focus goes first.
    pub fn close_picker(&mut self, focus: crate::nav::Id) -> Option<crate::nav::Id> {
        use crate::nav::ids;
        let (v, s, a) = (self.ver_open, self.src_open, self.adv_open);
        let in_ver = (ids::CHIP..ids::CHIP + 4).contains(&focus)
            || (ids::VERSION..ids::VERSION + 10).contains(&focus);
        let in_src =
            (ids::SOURCE..ids::SOURCE + SOURCE_IDS).contains(&focus) || focus == ids::OMNI_TOGGLE;
        let in_adv = (ids::ADV..ids::ADV + 16).contains(&focus);
        let pick = if v && in_ver {
            0
        } else if s && in_src {
            1
        } else if a && in_adv {
            2
        } else if v {
            0
        } else if s {
            1
        } else if a {
            2
        } else {
            return None;
        };
        Some(match pick {
            0 => {
                self.ver_open = false;
                ids::VER_ROW
            }
            1 => {
                self.src_open = false;
                ids::SRC_ROW
            }
            _ => {
                self.adv_open = false;
                ids::ADV_ROW
            }
        })
    }

    pub fn choice<'a>(&self, opts: &'a Options) -> &'a Choice {
        opts.upscalers
            .get(self.up)
            .copied()
            .unwrap_or_else(upscaler_choice::auto)
    }

    /// FSR runs when OptiScaler picks the upscaler or FidelityFX is chosen.
    pub fn show_fsr(&self, opts: &Options) -> bool {
        let id = self.choice(opts).id;
        id == upscaler_choice::AUTO_ID || id == upscaler_choice::FIDELITYFX_ID
    }

    /// Release rows shown in the picker: filtered by channel, at most seven.
    pub fn shown_versions(&self, versions: &[VersionEntry]) -> Vec<usize> {
        versions
            .iter()
            .enumerate()
            .filter(|(_, v)| self.chan.is_none_or(|c| c == v.channel))
            .map(|(i, _)| i)
            .take(7)
            .collect()
    }

    /// Advanced rows that apply right now (FSR 4 rows hide when FSR does not run).
    pub fn shown_adv(&self, opts: &Options) -> Vec<usize> {
        (0..opts.adv.len())
            .filter(|&i| self.show_fsr(opts) || !opts.adv[i].fsr_only)
            .collect()
    }

    fn adv_value(&self, opts: &Options, kind: AdvKind) -> usize {
        opts.adv
            .iter()
            .position(|a| a.kind == kind)
            .and_then(|i| self.adv.get(i).copied())
            .unwrap_or(0)
    }

    /// The version an install from this page writes: the one picked here, the update on
    /// offer, the one the recipe keeps to, or the one already in the game. `None` is the
    /// newest stable.
    pub fn version(&self, installed: Option<&str>, offer: Option<String>) -> Option<String> {
        self.picked
            .clone()
            .or(offer)
            .or_else(|| self.follow.clone())
            .or_else(|| installed.map(str::to_string))
    }

    /// The version a repair writes: what is in the game stays.
    pub fn repair_version(&self, installed: Option<&str>) -> Option<String> {
        self.picked
            .clone()
            .or_else(|| installed.map(str::to_string))
            .or_else(|| self.follow.clone())
    }

    /// These choices as they are remembered for a game or compared with a recipe. A version
    /// that is just the newest stable is left out, so the next update moves forward.
    pub fn choices(&self, opts: &Options, newest_stable: Option<&str>) -> InstallRecipe {
        let mut r = InstallRecipe {
            opti_scaler_version: match &self.picked {
                Some(v) if newest_stable == Some(v.as_str()) => None,
                Some(v) => Some(v.clone()),
                None => self.follow_spec.clone(),
            },
            ..Default::default()
        };
        if self.omni && opts.omni_available && !self.picks.is_empty() {
            r.fsr4_source = Some(OMNI_KEY.to_string());
            r.fsr4_builds = Some(opts.multi_ids(&self.picks));
        } else {
            r.fsr4_source = (self.src != opts.auto_source)
                .then(|| opts.sources.get(self.src).map(|s| s.kind.key()))
                .flatten();
        }
        r.upscaler = (self.up != 0)
            .then(|| opts.upscalers.get(self.up).map(|c| c.id.to_string()))
            .flatten();
        for (i, a) in opts.adv.iter().enumerate() {
            let v = self.adv.get(i).copied().unwrap_or(0);
            if a.kind == AdvKind::Profile {
                r.profile = v.checked_sub(1).and_then(|n| opts.profiles.get(n)).cloned();
            } else if v != 0 {
                r.advanced.insert(format!("{:?}", a.kind), v);
            }
        }
        r
    }

    /// The install this page would do, writing `version` (see [`Page::version`]).
    pub fn request(
        &self,
        game_id: &str,
        version: Option<String>,
        opts: &Options,
    ) -> InstallRequest {
        let mut r = InstallRequest {
            game: game_id.to_string(),
            version,
            upscaler: self.choice(opts).id.to_string(),
            ..Default::default()
        };
        if self.omni && opts.omni_available && !self.picks.is_empty() {
            r.backend = BackendKind::Omniloader;
            r.omni_builds = opts.multi_ids(&self.picks);
        } else {
            apply_source(&mut r, opts.sources.get(self.src), opts);
        }
        // FSR 4 rows that are hidden because FSR does not run are not sent.
        if self.show_fsr(opts) {
            r.fsr4_model = [
                ModelKind::Auto,
                ModelKind::Fp8,
                ModelKind::Int8,
                ModelKind::Int8Rdna2,
                ModelKind::Int8Lite,
            ][self.adv_value(opts, AdvKind::Model).min(4)];
            r.fsr4_force = self.adv_value(opts, AdvKind::Force) == 1;
            r.fsr4_watermark = self.adv_value(opts, AdvKind::Watermark) == 1;
        }
        r.add_fakenvapi = self.adv_value(opts, AdvKind::Fakenvapi) == 1;
        r.add_nukem_fg = self.adv_value(opts, AdvKind::Nukem) == 1;
        r.spoof = [
            SpoofKind::Off,
            SpoofKind::On,
            SpoofKind::Auto,
            SpoofKind::Optipatcher,
        ][self.adv_value(opts, AdvKind::Spoof).min(3)];
        let p = self.adv_value(opts, AdvKind::Profile);
        r.profile = p.checked_sub(1).and_then(|i| opts.profiles.get(i)).cloned();
        r
    }
}

fn apply_source(r: &mut InstallRequest, source: Option<&Source>, opts: &Options) {
    let Some(source) = source else { return };
    match &source.kind {
        SourceKind::OptiScaler => r.backend = BackendKind::Default,
        SourceKind::Faster(kind) => {
            r.backend = BackendKind::Faster;
            r.faster_kind = *kind;
        }
        SourceKind::Extras(v) => {
            r.backend = BackendKind::Int8;
            r.int8_version = Some(v.clone());
        }
        SourceKind::Custom => r.backend = BackendKind::Custom,
        SourceKind::Driver(version) => {
            r.backend = BackendKind::Default;
            r.driver_files = opts
                .drivers
                .iter()
                .filter(|d| &d.version == version)
                .map(|d| DriverRef {
                    file: d.file.clone(),
                    version: d.version.clone(),
                })
                .collect();
        }
        // Only in the several-builds list, which the request takes from the page.
        SourceKind::Build(_) => {}
    }
}

/// What a button on an "Upscaler files" row does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwapAction {
    Update(String),
    Undo(String),
    Fsr4Apply(String),
    Fsr4Undo,
}

/// One line of the "Upscaler files" card: a swappable DLL, or FSR 4 without OptiScaler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwapRow {
    pub title: String,
    pub detail: String,
    pub a: Option<(String, SwapAction)>,
    pub b: Option<(String, SwapAction)>,
}

/// The rows for a game: every swappable DLL, with Update where `newer` names it (a strictly
/// newer build exists) and Undo where this app made the swap, then FSR 4 without OptiScaler when the game has something it can replace.
pub fn swap_rows(info: &GameInfo, fsr4_build: Option<&str>, newer: &[String]) -> Vec<SwapRow> {
    let mut rows: Vec<SwapRow> = info
        .swap_slots
        .iter()
        .take(8)
        .map(|slot| {
            let mut detail = slot.version_text();
            if slot.copy_count() > 1 {
                detail.push_str(&format!(" \u{B7} {} copies", slot.copy_count()));
            }
            detail.push_str(if slot.is_ours() {
                " \u{B7} swapped by this app"
            } else {
                " \u{B7} the game\u{2019}s own"
            });
            SwapRow {
                title: slot.file_name.clone(),
                detail,
                a: (!slot.is_retired() && newer.contains(&slot.file_name)).then(|| {
                    (
                        "Update".to_string(),
                        SwapAction::Update(slot.file_name.clone()),
                    )
                }),
                b: slot
                    .is_ours()
                    .then(|| ("Undo".to_string(), SwapAction::Undo(slot.file_name.clone()))),
            }
        })
        .collect();
    let f = &info.fsr4;
    if let Some(build) = &f.active_build {
        rows.push(SwapRow {
            title: "FSR 4 without OptiScaler".into(),
            detail: format!("Set up: {build}"),
            a: None,
            b: Some(("Undo".into(), SwapAction::Fsr4Undo)),
        });
    } else if !f.game_files.is_empty() {
        let n = f.game_files.len();
        rows.push(SwapRow {
            title: "FSR 4 without OptiScaler".into(),
            detail: if f.offered {
                format!(
                    "Replaces this game\u{2019}s {n} FidelityFX file{} with FSR 4",
                    if n == 1 { "" } else { "s" }
                )
            } else {
                f.refusal
                    .clone()
                    .unwrap_or_else(|| "Not available for this game.".into())
            },
            a: (f.offered)
                .then(|| {
                    fsr4_build.map(|b| ("Set up".to_string(), SwapAction::Fsr4Apply(b.into())))
                })
                .flatten(),
            b: None,
        });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_closes_one_picker_at_a_time() {
        use crate::nav::ids;
        let mut p = Page::new(0, &Options::basic(None));
        assert_eq!(p.close_picker(ids::VER_ROW), None);
        p.ver_open = true;
        p.adv_open = true;
        assert_eq!(p.close_picker(ids::ADV), Some(ids::ADV_ROW));
        assert!(p.ver_open && !p.adv_open);
        assert_eq!(p.close_picker(ids::VER_ROW), Some(ids::VER_ROW));
        assert!(!p.ver_open);
        assert_eq!(p.close_picker(ids::VER_ROW), None);
    }

    fn build(id: &str, label: &str, group: &str, note: Option<&str>) -> OmniBuildOption {
        OmniBuildOption {
            id: id.into(),
            label: label.into(),
            group: group.into(),
            note: note.map(str::to_string),
        }
    }

    fn builds() -> Vec<OmniBuildOption> {
        vec![
            build(
                "optiscaler",
                "OptiScaler\u{2019}s own",
                "OptiScaler\u{2019}s own",
                None,
            ),
            build(
                "faster:exact",
                "4.1.2-exact",
                "fsr4-shader-performance-overrides",
                Some("fsr4.1.2-cyboman-rx7000-2026-11-22.7z"),
            ),
            build(
                "faster:lite-lossy",
                "4.1.2l-lossy",
                "fsr4-shader-performance-overrides",
                Some("fsr4.1.2-cyboman-rx7000-2026-11-22.7z"),
            ),
            build("extras:FSR_4.1.1b", "FSR_4.1.1b", "OptiScaler-Extras", None),
            build("custom:a.dll", "a.dll", "Your imported DLLs", None),
            build("custom:b.dll", "b.dll", "Your imported DLLs", None),
            build(
                "driver:25.9.1",
                "FSR 4.1.2 (25.9.1)",
                "Your AMD driver files",
                None,
            ),
        ]
    }

    fn drivers() -> Vec<AmdDriverInfo> {
        ["amdxcffx64.dll", "amdvkffx64.dll"]
            .iter()
            .map(|f| AmdDriverInfo {
                file: (*f).into(),
                version: "25.9.1".into(),
                fsr_versions: vec!["4.1.2".into()],
                signed: true,
                label: "x".into(),
            })
            .collect()
    }

    fn opts(linux: bool) -> Options {
        Options::from_session(
            &builds(),
            drivers(),
            vec!["Handheld".into()],
            true,
            linux,
            None,
            false,
        )
    }

    #[test]
    fn rows_carry_the_names_their_sources_publish_and_are_grouped_by_source() {
        let o = opts(true);
        let named: Vec<(&str, &str)> = o
            .sources
            .iter()
            .map(|s| (s.label.as_str(), s.group.as_str()))
            .collect();
        assert_eq!(
            named,
            [
                ("OptiScaler\u{2019}s own", "OptiScaler\u{2019}s own"),
                ("4.1.2-exact", "fsr4-shader-performance-overrides"),
                ("4.1.2l-lossy", "fsr4-shader-performance-overrides"),
                ("FSR_4.1.1b", "OptiScaler-Extras"),
                ("a.dll, b.dll", "Your imported DLLs"),
                ("FSR 4.1.2 (25.9.1)", "Your AMD driver files"),
            ]
        );
        // The source's own words, nothing of ours, except for OptiScaler's own files.
        assert_eq!(o.sources[1].sub, "fsr4.1.2-cyboman-rx7000-2026-11-22.7z");
        assert_eq!(o.sources[3].sub, "");
        assert_eq!(o.sources[3].full(), "FSR_4.1.1b \u{B7} OptiScaler-Extras");
        assert_eq!(o.sources[0].full(), "OptiScaler\u{2019}s own");
    }

    #[test]
    fn imported_dlls_are_one_row_alone_and_one_row_each_in_several_builds() {
        let o = opts(true);
        let kinds: Vec<_> = o.sources.iter().map(|s| s.kind.clone()).collect();
        assert_eq!(
            kinds.iter().filter(|k| **k == SourceKind::Custom).count(),
            1
        );
        assert_eq!(o.multi.len(), 7);
        assert!(o.omni_available);
        assert!(!opts_without_omni().omni_available);
    }

    fn opts_without_omni() -> Options {
        Options::from_session(&builds(), drivers(), vec![], false, false, None, false)
    }

    fn pick_ids(o: &Options, p: &Page) -> Vec<String> {
        o.multi_ids(&p.picks)
    }

    #[test]
    fn several_builds_are_chosen_from_the_list_and_install_exactly_those() {
        let o = opts(false);
        let mut p = Page::new(0, &o);
        assert!(!p.omni);
        assert_eq!(p.request("g", None, &o).backend, BackendKind::Default);
        // Turning it on starts from what was chosen (OptiScaler's own here).
        p.toggle_omni(&o);
        assert_eq!(pick_ids(&o, &p), ["optiscaler"]);
        // The last tick cannot be removed.
        assert!(!p.toggle_pick(0, &o));
        assert!(p.toggle_pick(3, &o));
        assert!(p.toggle_pick(2, &o));
        assert_eq!(
            pick_ids(&o, &p),
            ["optiscaler", "extras:FSR_4.1.1b", "faster:lite-lossy"]
        );
        let r = p.request("g", None, &o);
        assert_eq!(r.backend, BackendKind::Omniloader);
        assert_eq!(r.omni_builds, pick_ids(&o, &p));
        assert!(p.toggle_pick(0, &o));
        assert_eq!(
            p.request("g", None, &o).omni_builds,
            ["extras:FSR_4.1.1b", "faster:lite-lossy"]
        );
        assert!(!p.toggle_pick(99, &o));
        // The summary names them as their sources do.
        assert_eq!(
            p.source_name(&o),
            "Several builds: FSR_4.1.1b, 4.1.2l-lossy"
        );
        // Off again: the single choice is back.
        p.toggle_omni(&o);
        assert_eq!(p.request("g", None, &o).backend, BackendKind::Default);
    }

    #[test]
    fn imported_dlls_tick_one_by_one_in_several_builds() {
        let o = opts(false);
        let mut p = Page::new(0, &o);
        p.src = o
            .sources
            .iter()
            .position(|s| s.kind == SourceKind::Custom)
            .unwrap();
        p.toggle_omni(&o);
        assert_eq!(pick_ids(&o, &p), ["custom:a.dll", "custom:b.dll"]);
    }

    #[test]
    fn a_recipe_brings_its_builds_and_an_older_one_brings_all() {
        let o = opts(false);
        let ids = vec!["faster:exact".to_string(), "driver:25.9.1".to_string()];
        let picks = o.omni_default(Some("omni"), Some(&ids)).unwrap();
        assert_eq!(o.multi_ids(&picks), ids);
        // Written before the builds could be chosen: all of them, as it then meant.
        let all = o.omni_default(Some("omni"), None).unwrap();
        assert_eq!(all.len(), o.multi.len());
        // Builds that are gone are dropped; none left means not several builds.
        let gone = vec!["extras:FSR_9".to_string()];
        assert_eq!(o.omni_default(Some("omni"), Some(&gone)), None);
        assert_eq!(o.omni_default(Some("optiscaler"), Some(&ids)), None);
        assert_eq!(o.omni_default(None, None), None);
        assert_eq!(opts_without_omni().omni_default(Some("omni"), None), None);
        // A page opened with it on starts with those ticked.
        let mut o2 = o.clone();
        o2.default_omni = Some(picks);
        let p = Page::new(0, &o2);
        assert!(p.omni);
        assert_eq!(p.request("g", None, &o2).omni_builds, ids);
    }

    #[test]
    fn every_extras_release_gets_a_row() {
        use upscaler_core::components::extras_builds;
        let tags: Vec<String> = [
            "FSR_4.1.2_RX7000_Exact",
            "FSR_4.1.2_RX6000_Exact",
            "FSR_4.1.2_Lite_RX7000_Lossy",
            "FSR_4.1.2_Lite_RX7000_Exact",
            "FSR_4.1.2_Lite_RX6000_Lossy",
            "FSR_4.1.2_Lite_RX6000_Exact",
            "FSR_4.1.2_Full_RX7000_Lossy",
            "FSR_4.1.2_Full_RX6000_Lossy",
            "FSR_4.1.1b",
            "FSR_4.1.1_Lite_Lossy",
            "FSR_4.1.1_Lite_Exact",
            "FSR_4.1.1",
            "FSR_4.0.2d",
            "FSR_4.0.2c",
            "FSR_4.0.2b",
            "FSR_4.0.0",
        ]
        .map(String::from)
        .to_vec();
        let mut b = vec![build("optiscaler", "x", "x", None)];
        for t in extras_builds::offered(&tags, upscaler_core::gpu::RadeonGeneration::Unknown, false)
        {
            b.push(build(
                &format!("extras:{t}"),
                &t,
                "OptiScaler-Extras",
                Some("n"),
            ));
        }
        b.push(build("driver:25.9.1", "d", "Your AMD driver files", None));
        let o = Options::from_session(&b, drivers(), vec![], true, true, None, false);
        let extras = o
            .sources
            .iter()
            .filter(|s| matches!(s.kind, SourceKind::Extras(_)))
            .count();
        assert_eq!(extras, 16);
        // Each one is named by its tag, as published.
        assert!(
            o.sources
                .iter()
                .any(|s| s.label == "FSR_4.1.2_Lite_RX7000_Lossy")
        );
        assert!(
            o.sources
                .iter()
                .any(|s| matches!(s.kind, SourceKind::Driver(_)))
        );
        assert!(o.sources.len() <= MAX_SOURCES);
        assert_eq!(o.multi.len(), 18);
    }

    #[test]
    fn imported_driver_files_are_the_default_on_linux_only() {
        let o = opts(true);
        assert!(matches!(
            o.sources[o.default_source].kind,
            SourceKind::Driver(_)
        ));
        let r = Page::new(0, &o).request("steam:1", None, &o);
        assert_eq!(r.backend, BackendKind::Default);
        assert_eq!(r.driver_files.len(), 2);
        assert_eq!(r.version, None);
        let o = opts(false);
        assert_eq!(o.sources[o.default_source].kind, SourceKind::OptiScaler);
        assert!(
            Page::new(0, &o)
                .request("steam:1", None, &o)
                .driver_files
                .is_empty()
        );
    }

    #[test]
    fn the_page_maps_to_the_request() {
        let o = opts(true);
        let mut p = Page::new(0, &o);
        p.picked = Some("0.9.4".into());
        p.src = o
            .sources
            .iter()
            .position(|s| matches!(s.kind, SourceKind::Extras(_)))
            .unwrap();
        p.adv[0] = 4; // Model: INT8 Lite
        p.adv[3] = 1; // fakenvapi
        p.adv[5] = 3; // OptiPatcher
        p.adv[6] = 1; // Handheld
        let r = p.request("steam:1", p.version(Some("0.9.5"), None), &o);
        assert_eq!(r.version.as_deref(), Some("0.9.4"));
        assert_eq!(r.backend, BackendKind::Int8);
        assert_eq!(r.int8_version.as_deref(), Some("FSR_4.1.1b"));
        assert_eq!(r.fsr4_model, ModelKind::Int8Lite);
        assert!(r.add_fakenvapi && !r.add_nukem_fg);
        assert_eq!(r.spoof, SpoofKind::Optipatcher);
        assert_eq!(r.profile.as_deref(), Some("Handheld"));
        // Nothing picked keeps what is installed.
        p.picked = None;
        assert_eq!(p.version(Some("0.9.5"), None).as_deref(), Some("0.9.5"));
        // An update on offer is what gets written; a repair keeps the game's version.
        assert_eq!(
            p.version(Some("0.9.4"), Some("0.9.5".into())).as_deref(),
            Some("0.9.5")
        );
        assert_eq!(p.repair_version(Some("0.9.4")).as_deref(), Some("0.9.4"));
    }

    #[test]
    fn fsr_rows_hide_and_stay_off_when_fsr_does_not_run() {
        let o = Options::basic(None);
        let mut p = Page::new(0, &o);
        assert!(p.show_fsr(&o));
        let all = p.shown_adv(&o).len();
        p.up = o
            .upscalers
            .iter()
            .position(|c| c.id == "xess")
            .expect("xess is offered");
        assert!(!p.show_fsr(&o));
        assert_eq!(p.shown_adv(&o).len(), all - 3);
        p.adv[1] = 1;
        assert!(!p.request("x", None, &o).fsr4_force);
        p.up = 0;
        assert!(p.request("x", None, &o).fsr4_force);
    }

    #[test]
    fn versions_filter_by_channel() {
        let v = |version: &str, channel| VersionEntry {
            version: version.into(),
            channel,
            latest: false,
            downloaded: false,
            label: version.into(),
        };
        let list = vec![
            v("0.9.5", Channel::Stable),
            v("0.9.6-pre1", Channel::Beta),
            v("n1", Channel::Nightly),
        ];
        let o = Options::basic(None);
        let mut p = Page::new(0, &o);
        assert_eq!(p.shown_versions(&list), vec![0, 1, 2]);
        p.chan = Some(Channel::Beta);
        assert_eq!(p.shown_versions(&list), vec![1]);
    }
}
