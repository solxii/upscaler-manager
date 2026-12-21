// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The game page's choices and how they become an `InstallRequest`. No Slint types: the
//! rules live here so they can be tested; `app.rs` draws them.

use upscaler_core::components::upscaler_choice::{self, Choice};
use upscaler_core::gpu::{GpuInfo, GpuVendor};
use upscaler_core::session::{
    AmdDriverInfo, BackendKind, Channel, DoctorReport, DriverRef, FasterKind, GameInfo,
    InstallPreviewReport, InstallRequest, ModelKind, OmniBuildOption, SpoofKind, VersionEntry,
};

/// Where FSR 4 comes from, one row of the "FSR 4 from" picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub label: String,
    pub sub: String,
    pub kind: SourceKind,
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
    /// Several builds behind the omniloader.
    Omni,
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
            SourceKind::Omni => "omni".into(),
        }
    }
}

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
    pub sources: Vec<Source>,
    /// What a quick install uses: the person's choice from Settings, else `auto_source`.
    pub default_source: usize,
    /// What the app would pick for this machine.
    pub auto_source: usize,
    /// The OptiScaler version a quick install writes; `None` is the newest stable.
    pub default_version: Option<String>,
    /// The ini profile a quick install writes: 0 is OptiScaler's own, n is `profiles[n - 1]`.
    pub default_profile: usize,
    /// The upscaler a quick install picks, by position in `upscalers`.
    pub default_upscaler: usize,
    pub drivers: Vec<AmdDriverInfo>,
    /// Every build the omniloader could load, by id.
    pub omni_ids: Vec<String>,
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
            sources: vec![Source {
                label: "OptiScaler\u{2019}s own".into(),
                sub: "as it ships".into(),
                kind: SourceKind::OptiScaler,
            }],
            default_source: 0,
            auto_source: 0,
            default_version: None,
            default_profile: 0,
            default_upscaler: 0,
            drivers: Vec::new(),
            omni_ids: Vec::new(),
            adv: Vec::new(),
            profiles: Vec::new(),
            upscalers: upscaler_choice::available_for(vendor_name(gpu)),
            nukem_cached: false,
            fsr4_build: None,
        };
        o.adv = advanced_rows(&o.profiles);
        o
    }

    /// The pickers from the session's build options.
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
        let mut seen_custom = false;
        for b in builds {
            let (kind, label, sub) = match b.id.split_once(':').unwrap_or((b.id.as_str(), "")) {
                ("optiscaler", _) => (
                    SourceKind::OptiScaler,
                    "OptiScaler\u{2019}s own".to_string(),
                    "as it ships".to_string(),
                ),
                ("faster", "lossy") => (
                    SourceKind::Faster(FasterKind::Lossy),
                    "Community FSR 4, lossy".to_string(),
                    "faster again, a slightly different picture".to_string(),
                ),
                ("faster", "lite-exact") => (
                    SourceKind::Faster(FasterKind::LiteExact),
                    "Community FSR 4 Lite".to_string(),
                    "for slower GPUs, AMD\u{2019}s Lite picture".to_string(),
                ),
                ("faster", "lite-lossy") => (
                    SourceKind::Faster(FasterKind::LiteLossy),
                    "Community FSR 4 Lite, lossy".to_string(),
                    "for slower GPUs, the most speed".to_string(),
                ),
                ("faster", _) => (
                    SourceKind::Faster(FasterKind::Exact),
                    "Community FSR 4".to_string(),
                    "AMD\u{2019}s picture, faster than AMD\u{2019}s file".to_string(),
                ),
                ("extras", v) => (
                    SourceKind::Extras(v.to_string()),
                    b.label.clone(),
                    b.note
                        .clone()
                        .unwrap_or_else(|| "community build".to_string()),
                ),
                ("custom", _) => {
                    if seen_custom {
                        continue;
                    }
                    seen_custom = true;
                    (
                        SourceKind::Custom,
                        "Your custom DLLs".to_string(),
                        "imported".to_string(),
                    )
                }
                ("driver", v) => (
                    SourceKind::Driver(v.to_string()),
                    "AMD driver files".to_string(),
                    drivers
                        .iter()
                        .find(|d| d.version == v)
                        .and_then(|d| {
                            d.fsr_versions
                                .first()
                                .map(|f| format!("FSR {f} \u{B7} {v}"))
                        })
                        .unwrap_or_else(|| v.to_string()),
                ),
                _ => continue,
            };
            sources.push(Source { label, sub, kind });
        }
        // The list has room for nineteen rows, the last for "Several builds"; when there
        // are more, the oldest extras builds are the ones left off.
        while sources.len() > 18 {
            match sources
                .iter()
                .rposition(|s| matches!(s.kind, SourceKind::Extras(_)))
            {
                Some(i) => sources.remove(i),
                None => break,
            };
        }
        sources.truncate(18);
        if omni_available && sources.len() > 1 {
            sources.push(Source {
                label: "Several builds, switchable in-game".into(),
                sub: "experimental".into(),
                kind: SourceKind::Omni,
            });
        }
        if sources.is_empty() {
            sources.push(Source {
                label: "OptiScaler\u{2019}s own".into(),
                sub: "as it ships".into(),
                kind: SourceKind::OptiScaler,
            });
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
            sources,
            default_source,
            auto_source: default_source,
            default_version: None,
            default_profile: 0,
            default_upscaler: 0,
            drivers,
            omni_ids: builds.iter().map(|b| b.id.clone()).collect(),
            adv,
            profiles,
            upscalers: upscaler_choice::available_for(vendor_name(gpu)),
            nukem_cached,
            fsr4_build: None,
        }
    }
}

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
            label: "Report an Nvidia GPU to the game".into(),
            options: ["Off", "Always", "Automatic", "OptiPatcher"]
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
    /// A version the person picked; `None` keeps what is installed, or the newest stable.
    pub picked: Option<String>,
    pub up: usize,
    pub src_open: bool,
    pub src: usize,
    pub adv_open: bool,
    pub adv: Vec<usize>,
    pub dirty: bool,
    pub info: Option<GameInfo>,
    pub doctor: Option<DoctorReport>,
    pub preview: Option<InstallPreviewReport>,
    /// What the last action did: (0 working, 1 done, 2 problem, text).
    pub notice: Option<(i32, String)>,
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
            up: opts.default_upscaler,
            src_open: false,
            src: opts.default_source,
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
            info: None,
            doctor: None,
            preview: None,
            notice: None,
            seq: 0,
        }
    }

    /// Escape or B with a picker open: closes one picker and says which row opened it, so
    /// the focus can go back there. The one that holds the focus goes first.
    pub fn close_picker(&mut self, focus: crate::nav::Id) -> Option<crate::nav::Id> {
        use crate::nav::ids;
        let (v, s, a) = (self.ver_open, self.src_open, self.adv_open);
        let in_ver = (ids::CHIP..ids::CHIP + 4).contains(&focus)
            || (ids::VERSION..ids::VERSION + 10).contains(&focus);
        let in_src = (ids::SOURCE..ids::SOURCE + 16).contains(&focus);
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

    /// The install this page would do. `installed` is the version in the game now.
    pub fn request(
        &self,
        game_id: &str,
        installed: Option<&str>,
        opts: &Options,
    ) -> InstallRequest {
        let mut r = InstallRequest {
            game: game_id.to_string(),
            version: self
                .picked
                .clone()
                .or_else(|| installed.map(str::to_string))
                .or_else(|| opts.default_version.clone()),
            upscaler: self.choice(opts).id.to_string(),
            ..Default::default()
        };
        apply_source(&mut r, opts.sources.get(self.src), opts);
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
        SourceKind::Omni => {
            r.backend = BackendKind::Omniloader;
            r.omni_builds = opts.omni_ids.clone();
        }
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

/// The rows for a game: every swappable DLL with Update (and Undo where this app made the
/// swap), then FSR 4 without OptiScaler when the game has something it can replace.
pub fn swap_rows(info: &GameInfo, fsr4_build: Option<&str>) -> Vec<SwapRow> {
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
                a: (!slot.is_retired()).then(|| {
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

    fn builds() -> Vec<OmniBuildOption> {
        let b = |id: &str| OmniBuildOption {
            id: id.into(),
            label: id.into(),
            note: None,
        };
        vec![
            b("optiscaler"),
            b("faster:exact"),
            b("extras:4.1.2"),
            b("custom:a.dll"),
            b("custom:b.dll"),
            b("driver:25.9.1"),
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
    fn customs_are_one_row_and_omni_comes_last() {
        let o = opts(true);
        let kinds: Vec<_> = o.sources.iter().map(|s| s.kind.clone()).collect();
        assert_eq!(
            kinds.iter().filter(|k| **k == SourceKind::Custom).count(),
            1
        );
        assert_eq!(kinds.last(), Some(&SourceKind::Omni));
        assert_eq!(o.omni_ids.len(), 6);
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
        let mut b = vec![OmniBuildOption {
            id: "optiscaler".into(),
            label: "x".into(),
            note: None,
        }];
        for t in extras_builds::offered(&tags, upscaler_core::gpu::RadeonGeneration::Unknown, false)
        {
            b.push(OmniBuildOption {
                id: format!("extras:{t}"),
                label: extras_builds::describe(&t).label,
                note: Some("n".into()),
            });
        }
        b.push(OmniBuildOption {
            id: "driver:25.9.1".into(),
            label: "d".into(),
            note: None,
        });
        let o = Options::from_session(&b, drivers(), vec![], true, true, None, false);
        let extras = o
            .sources
            .iter()
            .filter(|s| matches!(s.kind, SourceKind::Extras(_)))
            .count();
        assert_eq!(extras, 16);
        assert!(
            o.sources
                .iter()
                .any(|s| matches!(s.kind, SourceKind::Driver(_)))
        );
        assert_eq!(
            o.sources.last().map(|s| s.kind.clone()),
            Some(SourceKind::Omni)
        );
        assert!(o.sources.len() <= 19);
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
        let r = p.request("steam:1", Some("0.9.5"), &o);
        assert_eq!(r.version.as_deref(), Some("0.9.4"));
        assert_eq!(r.backend, BackendKind::Int8);
        assert_eq!(r.int8_version.as_deref(), Some("4.1.2"));
        assert_eq!(r.fsr4_model, ModelKind::Int8Lite);
        assert!(r.add_fakenvapi && !r.add_nukem_fg);
        assert_eq!(r.spoof, SpoofKind::Optipatcher);
        assert_eq!(r.profile.as_deref(), Some("Handheld"));
        // Nothing picked keeps what is installed.
        p.picked = None;
        assert_eq!(
            p.request("steam:1", Some("0.9.5"), &o).version.as_deref(),
            Some("0.9.5")
        );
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
