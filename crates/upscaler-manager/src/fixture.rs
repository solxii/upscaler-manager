// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! SCREENSHOT FIXTURE (developer tool, built only with `--features screenshots`).
//!
//! `--screenshots DIR` runs the app against a made-up home folder, never the real one: a
//! Steam library of fourteen fake games whose folders hold tiny fake PE files with real DLL
//! names and version resources (so the scanner really scans them), a few Steam cover
//! images, OptiScaler install logs in some of them, and a release list in the cache. The
//! numbers and games are invented for the pictures. Nothing here ships in a release build.

use std::fs;
use std::path::{Path, PathBuf};

use upscaler_core::gpu::{GpuInfo, GpuVendor};
use upscaler_core::models::{IsoDateTime, OptiScalerReleaseEntry, OptiScalerReleasesCache};
use upscaler_core::session::{GpuSource, Session, SessionOptions};

struct Fake {
    app_id: &'static str,
    name: &'static str,
    dir: &'static str,
    /// (file, file version)
    files: &'static [(&'static str, &'static str)],
    /// An OptiScaler version this app "installed" (a runtime log says so).
    installed: Option<&'static str>,
    anti_cheat: bool,
    cover: Option<(u8, u8, u8)>,
}

const DLSS: &str = "nvngx_dlss.dll";
const DLSSG: &str = "nvngx_dlssg.dll";
const XESS: &str = "libxess.dll";
const FSR: &str = "amd_fidelityfx_upscaler_dx12.dll";

const GAMES: &[Fake] = &[
    Fake {
        app_id: "1091500",
        name: "Cyberpunk 2077",
        dir: "Cyberpunk 2077",
        files: &[(DLSS, "310.2.1.0"), (DLSSG, "310.2.1.0"), (XESS, "1.3.1.0")],
        installed: Some("0.9.4"),
        anti_cheat: false,
        cover: Some((168, 92, 52)),
    },
    Fake {
        app_id: "3489700",
        name: "Stellar Blade",
        dir: "StellarBlade",
        files: &[(DLSS, "310.2.1.0"), (XESS, "1.3.1.0")],
        installed: Some("0.9.5"),
        anti_cheat: false,
        cover: Some((43, 58, 85)),
    },
    Fake {
        app_id: "990080",
        name: "Hogwarts Legacy",
        dir: "Hogwarts Legacy",
        files: &[(DLSS, "3.5.10.0"), (XESS, "1.3.0.0")],
        installed: None,
        anti_cheat: false,
        cover: Some((63, 74, 58)),
    },
    Fake {
        app_id: "1145350",
        name: "Hades II",
        dir: "Hades II",
        files: &[],
        installed: None,
        anti_cheat: false,
        cover: None,
    },
    Fake {
        app_id: "594650",
        name: "Hunt: Showdown 1896",
        dir: "Hunt Showdown",
        files: &[(DLSS, "3.7.10.0")],
        installed: None,
        anti_cheat: true,
        cover: None,
    },
    Fake {
        app_id: "2622380",
        name: "Elden Ring Nightreign",
        dir: "Nightreign",
        files: &[(DLSS, "310.4.0.0")],
        installed: Some("0.9.5"),
        anti_cheat: false,
        cover: Some((29, 34, 48)),
    },
    Fake {
        app_id: "1903340",
        name: "Clair Obscur: Expedition 33",
        dir: "Expedition 33",
        files: &[(DLSS, "310.1.0.0"), (FSR, "3.1.4.0")],
        installed: Some("0.9.4"),
        anti_cheat: false,
        cover: Some((45, 35, 56)),
    },
    Fake {
        app_id: "2358720",
        name: "Black Myth: Wukong",
        dir: "BlackMythWukong",
        files: &[(DLSS, "310.1.0.0"), (FSR, "3.1.2.0")],
        installed: None,
        anti_cheat: false,
        cover: Some((43, 32, 22)),
    },
    Fake {
        app_id: "108710",
        name: "Alan Wake 2",
        dir: "Alan Wake 2",
        files: &[(DLSS, "310.2.0.0"), (FSR, "3.1.1.0")],
        installed: None,
        anti_cheat: false,
        cover: None,
    },
    Fake {
        app_id: "292030",
        name: "The Witcher 3",
        dir: "The Witcher 3",
        files: &[(DLSS, "3.1.13.0"), (FSR, "2.2.1.0")],
        installed: None,
        anti_cheat: false,
        cover: None,
    },
    Fake {
        app_id: "1086940",
        name: "Baldur\u{2019}s Gate 3",
        dir: "Baldurs Gate 3",
        files: &[(DLSS, "3.7.10.0"), (FSR, "2.2.0.0")],
        installed: None,
        anti_cheat: false,
        cover: Some((42, 31, 51)),
    },
    Fake {
        app_id: "1716740",
        name: "Starfield",
        dir: "Starfield",
        files: &[(DLSS, "3.5.0.0"), (FSR, "3.0.2.0")],
        installed: Some("0.9.5"),
        anti_cheat: false,
        cover: None,
    },
    Fake {
        app_id: "2420110",
        name: "Horizon Forbidden West",
        dir: "Horizon Forbidden West",
        files: &[(DLSS, "310.1.0.0"), (XESS, "1.3.0.0")],
        installed: None,
        anti_cheat: false,
        cover: Some((58, 42, 34)),
    },
    Fake {
        app_id: "2322010",
        name: "God of War Ragnar\u{F6}k",
        dir: "God of War Ragnarok",
        files: &[(DLSS, "310.2.0.0"), (FSR, "3.1.0.0")],
        installed: None,
        anti_cheat: false,
        cover: None,
    },
];

/// A minimal PE file carrying a version resource (the same layout the core's tests build).
pub(crate) fn pe(version: &str) -> Vec<u8> {
    const RSRC_RVA: u32 = 0x1000;
    const RSRC_RAW: usize = 0x400;
    const RSRC_SIZE: u32 = 0x200;
    let mut b: Vec<u8> = Vec::new();
    let pad = |b: &mut Vec<u8>, to: usize| {
        if b.len() < to {
            b.resize(to, 0);
        }
    };
    let u16 = |b: &mut Vec<u8>, v: u16| b.extend_from_slice(&v.to_le_bytes());
    let u32 = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_le_bytes());
    b.extend_from_slice(b"MZ");
    pad(&mut b, 0x3C);
    u32(&mut b, 0x80);
    pad(&mut b, 0x80);
    u32(&mut b, 0x0000_4550);
    u16(&mut b, 0x8664);
    u16(&mut b, 1);
    u32(&mut b, 0);
    u32(&mut b, 0);
    u32(&mut b, 0);
    u16(&mut b, 240);
    u16(&mut b, 0x22);
    let opt = b.len();
    u16(&mut b, 0x20B);
    pad(&mut b, opt + 112 + 2 * 8);
    u32(&mut b, RSRC_RVA);
    u32(&mut b, RSRC_SIZE);
    pad(&mut b, opt + 112 + 4 * 8);
    u32(&mut b, 0x1000);
    u32(&mut b, 0x200);
    pad(&mut b, opt + 240);
    let parts: Vec<u32> = version.split('.').map(|p| p.parse().unwrap_or(0)).collect();
    let get = |i: usize| parts.get(i).copied().unwrap_or(0);
    let (ms, ls) = ((get(0) << 16) | get(1), (get(2) << 16) | get(3));
    b.extend_from_slice(b".rsrc\0\0\0");
    u32(&mut b, RSRC_SIZE);
    u32(&mut b, RSRC_RVA);
    u32(&mut b, RSRC_SIZE);
    u32(&mut b, RSRC_RAW as u32);
    u32(&mut b, 0);
    u32(&mut b, 0);
    u16(&mut b, 0);
    u16(&mut b, 0);
    u32(&mut b, 0x4000_0040);
    pad(&mut b, RSRC_RAW);
    for v in [0xFEEF_04BD, 0x0001_0000, ms, ls, ms, ls] {
        u32(&mut b, v);
    }
    pad(&mut b, RSRC_RAW + RSRC_SIZE as usize);
    b
}

/// A portrait cover: a vertical gradient in the game's colour with a lighter band, so a
/// picture is visibly different from the placeholder tile.
fn cover_png(rgb: (u8, u8, u8)) -> Vec<u8> {
    let (w, h) = (300usize, 450usize);
    let mut px = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            let t = y as f32 / h as f32;
            let band = (((x as f32 / 38.0) + (y as f32 / 90.0)).sin() * 0.5 + 0.5) * 0.18;
            let k = 0.55 + 0.7 * t + band;
            px.push((f32::from(rgb.0) * k).min(255.0) as u8);
            px.push((f32::from(rgb.1) * k).min(255.0) as u8);
            px.push((f32::from(rgb.2) * k).min(255.0) as u8);
        }
    }
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w as u32, h as u32);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        if let Ok(mut writer) = enc.write_header() {
            let _ = writer.write_image_data(&px);
        }
    }
    out
}

/// Builds the fake home under `home` and points the process at it.
/// `welcome`: leave the welcome screen to show, as on a first launch.
pub fn enter_fake_home(home: &Path, welcome: bool) -> std::io::Result<()> {
    // SAFETY: called first thing in main, before any thread exists.
    unsafe {
        std::env::set_var("HOME", home);
        for var in [
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_CACHE_HOME",
            "XDG_STATE_HOME",
        ] {
            std::env::remove_var(var);
        }
    }
    let steam = home.join(".local/share/Steam");
    let steamapps = steam.join("steamapps");
    fs::create_dir_all(&steamapps)?;
    fs::create_dir_all(steam.join("appcache/librarycache"))?;
    fs::write(
        steamapps.join("libraryfolders.vdf"),
        format!(
            "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n}}\n",
            steam.display()
        ),
    )?;
    for g in GAMES {
        let dir = steamapps.join("common").join(g.dir);
        fs::create_dir_all(&dir)?;
        fs::write(
            steamapps.join(format!("appmanifest_{}.acf", g.app_id)),
            format!(
                "\"AppState\"\n{{\n\t\"appid\"\t\t\"{}\"\n\t\"name\"\t\t\"{}\"\n\t\"installdir\"\t\t\"{}\"\n}}\n",
                g.app_id, g.name, g.dir
            ),
        )?;
        fs::write(dir.join("Game.exe"), pe("1.0.0.0"))?;
        for (file, version) in g.files {
            fs::write(dir.join(file), pe(version))?;
        }
        if g.anti_cheat {
            fs::write(dir.join("EasyAntiCheat_EOS_Setup.exe"), pe("1.0.0.0"))?;
        }
        if let Some(v) = g.installed {
            fs::write(
                dir.join("OptiScaler.log"),
                format!("[2026-12-01 20:00:00] [Init] OptiScaler v{v}\n"),
            )?;
        }
        if let Some(rgb) = g.cover {
            fs::write(
                steam
                    .join("appcache/librarycache")
                    .join(format!("{}_library_600x900.jpg", g.app_id)),
                cover_png(rgb),
            )?;
        }
    }
    seed_release_cache()?;
    seed_fsr4_sources()?;
    // Nothing in the pictures may depend on, or wait for, the network.
    fs::write(
        upscaler_core::paths::config_file(),
        format!(
            r#"{{"CheckAppUpdates":{},{}"CheckComponentReleases":false,"DownloadCoverArt":false,"SwapRepositoryDownloads":false,"SourceFsr4ShaderOverrides":true,"WelcomeShown":{}}}"#,
            // The made-up update (see `app_update`) never touches the network.
            app_update().is_some(),
            // A testing build is only offered on the Testing channel.
            if app_update().is_some_and(|u| u.latest_is_testing) {
                r#""UpdateChannel":"Testing","#
            } else {
                ""
            },
            !welcome
        ),
    )
}

/// The release list the app would have fetched, so statuses and the version picker have
/// something to show without the network.
fn seed_release_cache() -> std::io::Result<()> {
    let release = |version: &str, beta: bool, nightly: bool, latest: (bool, bool, bool)| {
        OptiScalerReleaseEntry {
            version: version.into(),
            is_beta: beta,
            is_nightly: nightly,
            is_latest_stable: latest.0,
            is_latest_beta: latest.1,
            is_latest_nightly: latest.2,
            ..Default::default()
        }
    };
    let cache = OptiScalerReleasesCache {
        last_updated: IsoDateTime::utc_now(),
        releases: vec![
            release("nightly-20261218", false, true, (false, false, true)),
            release("nightly-20261211", false, true, (false, false, false)),
            release("0.9.6-pre1", true, false, (false, true, false)),
            release("0.9.5", false, false, (true, false, false)),
            release("0.9.5-pre5", true, false, (false, false, false)),
            release("0.9.4", false, false, (false, false, false)),
            release("0.9.3", false, false, (false, false, false)),
            release("0.9.2a", false, false, (false, false, false)),
        ],
    };
    let root: PathBuf = upscaler_core::paths::root();
    fs::create_dir_all(&root)?;
    fs::write(
        root.join("optiscaler_releases_cache.json"),
        serde_json::to_vec_pretty(&cache).unwrap_or_default(),
    )
}

/// What the FSR 4 sources list, so the picker has builds to name without the network: the
/// Extras releases (tags as that repo publishes them), the shader overrides project's
/// release list, and one imported AMD driver file. The driver file is a made-up stand-in
/// carrying only a version table, never a real AMD binary.
fn seed_fsr4_sources() -> std::io::Result<()> {
    use upscaler_core::models::{ExtrasReleaseEntry, ExtrasReleasesCache};
    let root: PathBuf = upscaler_core::paths::root();
    let tags = [
        "FSR_4.1.2_RX7000_Exact",
        "FSR_4.1.2_Lite_RX7000_Lossy",
        "FSR_4.1.2_Lite_RX7000_Exact",
        "FSR_4.1.2_Full_RX7000_Lossy",
        "FSR_4.1.1b",
        "FSR_4.1.1_Lite_Lossy",
        "FSR_4.1.1_Lite_Exact",
        "FSR_4.1.1",
        "FSR_4.0.2d",
        "FSR_4.0.0",
    ];
    let cache = ExtrasReleasesCache {
        last_updated: IsoDateTime::utc_now(),
        releases: tags
            .iter()
            .enumerate()
            .map(|(i, t)| ExtrasReleaseEntry {
                version: (*t).into(),
                is_latest: i == 0,
                ..Default::default()
            })
            .collect(),
    };
    fs::write(
        root.join("extras_cache.json"),
        serde_json::to_vec_pretty(&cache).unwrap_or_default(),
    )?;
    fs::write(
        root.join("fsr4_overrides_releases.json"),
        r#"[{"tag_name":"dll-2026-11-22","draft":false,"assets":[
{"name":"fsr4.1.2-cyboman-rx7000-2026-11-22.7z","browser_download_url":"https://example.invalid/a.7z"},
{"name":"fsr4.1.2-cyboman-rx6000-2026-11-22.7z","browser_download_url":"https://example.invalid/b.7z"}]}]"#,
    )?;
    let dir = root.join("Cache/AmdDriverFiles/2.4.0.4370");
    fs::create_dir_all(&dir)?;
    let mut table = pe("2.4.0.4370");
    table.extend_from_slice(b"\0\x004.1.2\0\x004.0.2\0");
    fs::write(dir.join("amdxcffx64.dll"), table)
}

/// The session for the pictures: this machine's scanners, but a fixed GPU, since a build
/// machine rarely has the one the pictures should show.
pub fn session() -> Session {
    Session::with_options(SessionOptions {
        gpu: GpuSource::Fixed(Some(GpuInfo {
            name: "Navi 31 [Radeon RX 7900 XT/7900 XTX/7900 GRE/7900M]".into(),
            vendor: GpuVendor::Amd,
            driver_version: "25.9.1".into(),
            device_id: Some(0x744C),
            video_memory_bytes: 24 * 1024 * 1024 * 1024,
        })),
        ..Default::default()
    })
}

/// `--fixture-slow`: installs do not touch the network or the game; they play a download of
/// 18 MB that takes a few seconds, so the progress bar, its words and Cancel can be shown.
pub fn slow() -> bool {
    std::env::args().any(|a| a == "--fixture-slow")
}

/// The made-up download: `secs` seconds long, reporting bytes as it goes, stoppable.
pub fn slow_job(
    progress: &mut dyn FnMut(&upscaler_core::session::Progress),
    cancel: &upscaler_core::session::CancelToken,
    secs: u64,
) -> Result<(), upscaler_core::session::SessionError> {
    use upscaler_core::net::download::Transfer;
    use upscaler_core::session::{Progress, SessionError};
    const TOTAL: u64 = 18 * 1024 * 1024;
    let steps = secs * 10;
    progress(&Progress::step("Downloading OptiScaler 0.9.5..."));
    for i in 1..=steps {
        if cancel.is_cancelled() {
            return Err(SessionError::Cancelled);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        progress(&Progress::transfer(
            "Downloading OptiScaler 0.9.5...",
            Transfer {
                done: TOTAL * i / steps,
                total: TOTAL,
            },
        ));
    }
    // Then the files go in, one step at a time, as the engine reports them.
    const STEPS: [&str; 5] = [
        "Copying OptiScaler 0.9.5",
        "Applying your OptiScaler settings",
        "Adding fakenvapi",
        "Adding OptiPatcher",
        "Writing OptiScaler.ini",
    ];
    for (i, text) in STEPS.iter().enumerate() {
        progress(&Progress::numbered(*text, i as u32 + 1, STEPS.len() as u32));
        std::thread::sleep(std::time::Duration::from_millis(900));
    }
    Ok(())
}

/// `--fixture-update`: pretends a newer testing build exists (`--fixture-update-stable` a
/// newer release), so the top bar dot, its menu and the Settings text can be shown without
/// the network.
pub fn app_update() -> Option<upscaler_core::session::AppUpdateInfo> {
    let stable = std::env::args().any(|a| a == "--fixture-update-stable");
    if !stable && !std::env::args().any(|a| a == "--fixture-update") {
        return None;
    }
    Some(upscaler_core::session::AppUpdateInfo {
        current_version: crate::app::app_version().into(),
        latest_version: Some(if stable { "0.99.0" } else { "0.99.0-test.7" }.into()),
        update_available: true,
        latest_is_testing: !stable,
        releases_url: String::new(),
        in_place_update: true,
    })
}
