// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces the pure parts of Components/Fsr4Swap.cs: the plan for putting FSR 4 into a game
//! that uses AMD's FidelityFX runtime, with nothing hooked and no OptiScaler.
//!
//! why: the two generations need different things. A game on SDK 2 has its own upscaler
//! module, and a new build goes over it under the game's own name. A game on SDK 1 has one
//! file holding every effect; AMD documents the SDK 2 loader as compatible with that file's
//! name, so the loader goes in under it with the modules beside it. Without a loader the
//! upscaler can stand in for the old file - it exports the same API - but it carries no
//! frame generation. See docs/fidelityfx.md.

use super::fidelityfx_layout::{self as layout, FidelityFxRole};
use std::path::{Path, PathBuf};

/// A FidelityFX DLL on disk, and what it is - by its contents, not only its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FidelityFxFile {
    /// Where it sits.
    pub full_path: PathBuf,
    /// What it is in AMD's runtime.
    pub role: FidelityFxRole,
    /// Its file version.
    pub version: Option<String>,
    /// The FSR version in its provider table, when it was read.
    pub fsr_version: Option<String>,
}

impl FidelityFxFile {
    pub fn directory(&self) -> PathBuf {
        self.full_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default()
    }

    pub fn file_name(&self) -> String {
        self.full_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// The version as a player should read it, labelled by what the file is.
    pub fn version_text(&self) -> String {
        layout::describe_role(
            self.role,
            self.version.as_deref(),
            self.fsr_version.as_deref(),
        )
    }
}

/// What one written file is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fsr4StepKind {
    /// A game's SDK 2 upscaler module, replaced by the FSR 4 build.
    ReplaceUpscaler,
    /// A game's SDK 1 runtime, replaced by the SDK 2 loader under the same name.
    ReplaceRuntimeWithLoader,
    /// A game's SDK 1 runtime, replaced by the FSR 4 upscaler itself (no loader was available).
    ReplaceRuntimeWithUpscaler,
    /// The FSR 4 upscaler, added beside a loader that took an SDK 1 runtime's place.
    AddUpscaler,
    /// The SDK 2 frame generation module, added beside that loader.
    AddFrameGeneration,
}

/// One file the FSR 4 route will write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fsr4Step {
    pub kind: Fsr4StepKind,
    /// Where it goes.
    pub directory: PathBuf,
    /// The name it is written under, which is the name the game loads.
    pub file_name: String,
    /// The file copied there; empty while the build is not downloaded yet.
    pub source_path: PathBuf,
    /// What it is, for the preview.
    pub source_text: String,
    /// What it replaces, or `None` for a new file.
    pub replaces_text: Option<String>,
}

/// Where the files for the FSR 4 route come from.
#[derive(Debug, Clone)]
pub struct Fsr4Sources {
    /// The FSR 4 upscaler; empty while it is not downloaded yet.
    pub upscaler_path: PathBuf,
    /// The build as the user picked it.
    pub label: String,
    /// Its file version, when it is on disk to read.
    pub upscaler_version: Option<String>,
    /// An SDK 2 loader, for a game that ships the SDK 1 runtime; `None` when none was found.
    pub loader: Option<FidelityFxFile>,
    /// An SDK 2 frame generation module to go beside that loader.
    pub frame_generation: Option<FidelityFxFile>,
}

/// What the FSR 4 route would do to one game, file by file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fsr4Plan {
    /// Every file written, modules before the loader that finds them.
    pub steps: Vec<Fsr4Step>,
    /// What the route does, one sentence for each kind of file the game has.
    pub summary: Vec<String>,
    /// What the player loses, said before they confirm.
    pub warnings: Vec<String>,
    /// True when the game's own frame generation is left with no module to run on.
    pub loses_frame_generation: bool,
    /// Why nothing can be done, or `None`.
    pub refusal: Option<String>,
}

impl Fsr4Plan {
    pub fn refused(reason: &str) -> Self {
        Self {
            refusal: Some(reason.to_string()),
            ..Default::default()
        }
    }

    /// One line of the preview for a step, with the path relative to the game.
    pub fn describe(step: &Fsr4Step, game_root: &Path) -> String {
        let full = step.directory.join(&step.file_name);
        let relative = full
            .strip_prefix(game_root)
            .map(Path::to_path_buf)
            .unwrap_or_else(|_| PathBuf::from(&step.file_name));
        format!(
            "{}  \u{2190}  {}  {}",
            relative.to_string_lossy().replace('\\', "/"),
            step.source_text,
            match &step.replaces_text {
                Some(replaced) => format!("(replaces {replaced})"),
                None => "(new file)".to_string(),
            }
        )
    }
}

const NOTHING_TO_REPLACE: &str =
    "This game ships no FidelityFX upscaler, so there is nothing to replace.";

/// The files in a game that this route could replace: its upscaler modules and its SDK 1
/// runtimes.
pub fn targets(game_files: &[FidelityFxFile]) -> Vec<&FidelityFxFile> {
    game_files
        .iter()
        .filter(|f| matches!(f.role, FidelityFxRole::Upscaler | FidelityFxRole::Monolith))
        .collect()
}

/// The steps for a game, given what it ships and where the FSR 4 files come from.
pub fn plan(game_files: &[FidelityFxFile], sources: &Fsr4Sources) -> Fsr4Plan {
    if targets(game_files).is_empty() {
        return Fsr4Plan::refused(NOTHING_TO_REPLACE);
    }

    let mut steps: Vec<Fsr4Step> = Vec::new();
    let mut summary: Vec<String> = Vec::new();
    let mut loses_frame_generation = false;
    let upscaler_text = text("FSR 4 upscaler", sources.upscaler_version.as_deref());

    // Group by directory, ordered by name regardless of case; files keep their order.
    let mut directories: Vec<(String, Vec<&FidelityFxFile>)> = Vec::new();
    for file in game_files {
        let dir = file.directory();
        let key = dir.to_string_lossy().into_owned();
        match directories
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case(&key))
        {
            Some((_, list)) => list.push(file),
            None => directories.push((key, vec![file])),
        }
    }
    directories.sort_by_key(|(k, _)| k.to_uppercase());

    for (_, directory) in &directories {
        let upscalers: Vec<&&FidelityFxFile> = directory
            .iter()
            .filter(|f| f.role == FidelityFxRole::Upscaler)
            .collect();
        let runtimes: Vec<&&FidelityFxFile> = directory
            .iter()
            .filter(|f| f.role == FidelityFxRole::Monolith)
            .collect();

        if !upscalers.is_empty() {
            for file in upscalers {
                steps.push(Fsr4Step {
                    kind: Fsr4StepKind::ReplaceUpscaler,
                    directory: file.directory(),
                    file_name: file.file_name(),
                    source_path: sources.upscaler_path.clone(),
                    source_text: upscaler_text.clone(),
                    replaces_text: Some(file.version_text()),
                });
            }
            once(
                &mut summary,
                "Replaces the game's FSR upscaler with the FSR 4 build, under the same name.",
            );
            continue;
        }

        let Some(first) = runtimes.first() else {
            continue;
        };
        let home = first.directory();

        if let Some(loader) = &sources.loader {
            // Modules first: a game interrupted halfway then still has a runtime it can load.
            steps.push(Fsr4Step {
                kind: Fsr4StepKind::AddUpscaler,
                directory: home.clone(),
                file_name: canonical(FidelityFxRole::Upscaler),
                source_path: sources.upscaler_path.clone(),
                source_text: upscaler_text.clone(),
                replaces_text: None,
            });

            if let Some(frames) = &sources.frame_generation {
                let existing = directory
                    .iter()
                    .find(|f| f.role == FidelityFxRole::FrameGeneration);
                steps.push(Fsr4Step {
                    kind: Fsr4StepKind::AddFrameGeneration,
                    directory: home.clone(),
                    file_name: existing
                        .map(|e| e.file_name())
                        .unwrap_or_else(|| canonical(FidelityFxRole::FrameGeneration)),
                    source_path: frames.full_path.clone(),
                    source_text: text("SDK 2 frame generation", frames.version.as_deref()),
                    replaces_text: existing.map(|e| e.version_text()),
                });
            } else {
                loses_frame_generation = true;
            }

            for file in &runtimes {
                steps.push(Fsr4Step {
                    kind: Fsr4StepKind::ReplaceRuntimeWithLoader,
                    directory: file.directory(),
                    file_name: file.file_name(),
                    source_path: loader.full_path.clone(),
                    source_text: text("SDK 2 loader", loader.version.as_deref()),
                    replaces_text: Some(file.version_text()),
                });
            }

            once(
                &mut summary,
                "This game ships AMD's older all-in-one FidelityFX file. The SDK 2 loader takes \
                 that file's name, with the FSR 4 upscaler beside it.",
            );
        } else {
            for file in &runtimes {
                steps.push(Fsr4Step {
                    kind: Fsr4StepKind::ReplaceRuntimeWithUpscaler,
                    directory: file.directory(),
                    file_name: file.file_name(),
                    source_path: sources.upscaler_path.clone(),
                    source_text: upscaler_text.clone(),
                    replaces_text: Some(file.version_text()),
                });
            }
            loses_frame_generation = true;

            once(
                &mut summary,
                "This game ships AMD's older all-in-one FidelityFX file. The FSR 4 upscaler \
                 takes its place under the same name.",
            );
        }
    }

    if steps.is_empty() {
        return Fsr4Plan::refused(NOTHING_TO_REPLACE);
    }

    let mut warnings = Vec::new();
    if loses_frame_generation {
        warnings.push(
            if sources.loader.is_none() {
                "No SDK 2 loader was found, so the upscaler stands in for the old file on its own. FSR 4 \
                 works, but the game's own frame generation will not, because the upscaler carries none. Undo puts \
                 the original file back."
            } else {
                "No SDK 2 frame generation module was found to go with the loader, so the game's own frame \
                 generation will not work. Undo puts the original file back."
            }
            .to_string(),
        );
    }

    Fsr4Plan {
        steps,
        summary,
        warnings,
        loses_frame_generation,
        refusal: None,
    }
}

fn canonical(role: FidelityFxRole) -> String {
    layout::canonical_name(role).unwrap_or_default().to_string()
}

fn once(lines: &mut Vec<String>, line: &str) {
    if !lines.iter().any(|l| l == line) {
        lines.push(line.to_string());
    }
}

fn text(what: &str, version: Option<&str>) -> String {
    match version.filter(|v| !v.is_empty()) {
        Some(v) => format!("{what} {}", short(v)),
        None => what.to_string(),
    }
}

/// Drops the SDK build number every module of one release shares.
fn short(version: &str) -> String {
    let parts: Vec<&str> = version.split('.').collect();
    if parts.len() == 4 {
        parts[..3].join(".")
    } else {
        version.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use FidelityFxRole::*;

    fn file(dir: &str, name: &str, role: FidelityFxRole, version: &str) -> FidelityFxFile {
        FidelityFxFile {
            full_path: PathBuf::from(dir).join(name),
            role,
            version: Some(version.into()),
            fsr_version: None,
        }
    }

    fn sources(loader: bool, frames: bool) -> Fsr4Sources {
        Fsr4Sources {
            upscaler_path: PathBuf::from("/src/amd_fidelityfx_upscaler_dx12.dll"),
            label: "Test build".into(),
            upscaler_version: Some("4.1.1.2740".into()),
            loader: loader.then(|| {
                file(
                    "/src",
                    "amd_fidelityfx_loader_dx12.dll",
                    Loader,
                    "2.3.0.2740",
                )
            }),
            frame_generation: frames.then(|| {
                file(
                    "/src",
                    "amd_fidelityfx_framegeneration_dx12.dll",
                    FrameGeneration,
                    "4.0.1.2740",
                )
            }),
        }
    }

    const EXE: &str = "/game/bin/x64";

    fn monolith() -> FidelityFxFile {
        file(EXE, "amd_fidelityfx_dx12.dll", Monolith, "1.0.1.41314")
    }

    #[test]
    fn a_game_with_no_fidelityfx_is_not_offered() {
        let p = plan(&[], &sources(true, true));
        assert!(p.refusal.is_some());
        assert!(p.steps.is_empty());
    }

    #[test]
    fn a_loader_alone_is_not_where_fsr4_goes_in() {
        let files = [file(
            EXE,
            "amd_fidelityfx_loader_dx12.dll",
            Loader,
            "2.3.0.2740",
        )];
        assert!(targets(&files).is_empty());
        assert!(plan(&files, &sources(true, true)).refusal.is_some());
    }

    #[test]
    fn a_split_sdk2_game_gets_the_upscaler_over_its_own_and_nothing_else_changes() {
        let files = [
            file(EXE, "amd_fidelityfx_loader_dx12.dll", Loader, "2.1.0.604"),
            file(
                EXE,
                "amd_fidelityfx_upscaler_dx12.dll",
                Upscaler,
                "4.0.3.604",
            ),
            file(
                EXE,
                "amd_fidelityfx_framegeneration_dx12.dll",
                FrameGeneration,
                "3.1.6.604",
            ),
        ];
        let p = plan(&files, &sources(true, true));
        assert_eq!(p.steps.len(), 1);
        assert_eq!(p.steps[0].kind, Fsr4StepKind::ReplaceUpscaler);
        assert_eq!(p.steps[0].file_name, "amd_fidelityfx_upscaler_dx12.dll");
        assert_eq!(p.steps[0].directory, Path::new(EXE));
        assert!(p.warnings.is_empty());
        assert!(!p.loses_frame_generation);
    }

    #[test]
    fn a_renamed_upscaler_is_replaced_under_the_name_the_game_uses() {
        let files = [file(EXE, "fsr_upscale.dll", Upscaler, "4.0.3.604")];
        let p = plan(&files, &sources(true, true));
        assert_eq!(p.steps.len(), 1);
        assert_eq!(p.steps[0].kind, Fsr4StepKind::ReplaceUpscaler);
        assert_eq!(p.steps[0].file_name, "fsr_upscale.dll");
    }

    #[test]
    fn an_sdk1_game_gets_the_loader_under_the_old_name_with_the_modules_beside_it() {
        let p = plan(&[monolith()], &sources(true, true));
        let got: Vec<_> = p
            .steps
            .iter()
            .map(|s| (s.kind, s.file_name.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (
                    Fsr4StepKind::AddUpscaler,
                    "amd_fidelityfx_upscaler_dx12.dll"
                ),
                (
                    Fsr4StepKind::AddFrameGeneration,
                    "amd_fidelityfx_framegeneration_dx12.dll"
                ),
                (
                    Fsr4StepKind::ReplaceRuntimeWithLoader,
                    "amd_fidelityfx_dx12.dll"
                ),
            ]
        );
        assert!(p.steps.iter().all(|s| s.directory == Path::new(EXE)));
        assert!(p.warnings.is_empty());
        assert!(!p.loses_frame_generation);
    }

    #[test]
    fn an_sdk1_game_with_a_loader_but_no_frame_generation_module_is_told_so() {
        let p = plan(&[monolith()], &sources(true, false));
        assert_eq!(p.steps.len(), 2);
        assert!(p.loses_frame_generation);
        assert_eq!(p.warnings.len(), 1);
        assert!(p.warnings[0].contains("frame generation"));
    }

    #[test]
    fn without_a_loader_the_upscaler_stands_in_and_the_loss_is_said() {
        let p = plan(&[monolith()], &sources(false, false));
        assert_eq!(p.steps.len(), 1);
        assert_eq!(p.steps[0].kind, Fsr4StepKind::ReplaceRuntimeWithUpscaler);
        assert_eq!(p.steps[0].file_name, "amd_fidelityfx_dx12.dll");
        assert!(p.loses_frame_generation);
        assert!(p.warnings[0].contains("frame generation will not"));
    }

    #[test]
    fn a_renamed_sdk1_runtime_keeps_its_name_whatever_route_placed() {
        let files = [file(EXE, "gfx_amd.dll", Monolith, "1.0.1.41314")];
        let p = plan(&files, &sources(true, true));
        assert!(
            p.steps
                .iter()
                .any(|s| s.kind == Fsr4StepKind::ReplaceRuntimeWithLoader
                    && s.file_name == "gfx_amd.dll")
        );
        assert!(p.steps.iter().any(|s| s.kind == Fsr4StepKind::AddUpscaler
            && s.file_name == "amd_fidelityfx_upscaler_dx12.dll"));
    }

    #[test]
    fn every_copy_of_the_runtime_gets_its_own_set() {
        let other = file(
            "/game/Engine/ThirdParty",
            "amd_fidelityfx_dx12.dll",
            Monolith,
            "1.0.1.41314",
        );
        let p = plan(&[monolith(), other], &sources(true, true));
        assert_eq!(p.steps.len(), 6);
        let dirs: std::collections::HashSet<_> =
            p.steps.iter().map(|s| s.directory.clone()).collect();
        assert_eq!(dirs.len(), 2);
        assert_eq!(p.summary.len(), 1);
    }

    #[test]
    fn the_preview_names_each_file_and_what_it_replaces() {
        let p = plan(&[monolith()], &sources(true, true));
        let lines: Vec<String> = p
            .steps
            .iter()
            .map(|s| Fsr4Plan::describe(s, Path::new("/game")))
            .collect();
        assert_eq!(
            lines[0],
            "bin/x64/amd_fidelityfx_upscaler_dx12.dll  \u{2190}  FSR 4 upscaler 4.1.1  (new file)"
        );
        assert_eq!(
            lines[2],
            "bin/x64/amd_fidelityfx_dx12.dll  \u{2190}  SDK 2 loader 2.3.0  (replaces 1.0.1.41314)"
        );
    }

    #[test]
    fn file_text_is_labelled_by_what_the_file_is() {
        let f = FidelityFxFile {
            fsr_version: Some("3.1.2".into()),
            ..monolith()
        };
        assert_eq!(f.version_text(), "FSR 3.1.2  (1.0.1.41314)");
        assert_eq!(f.file_name(), "amd_fidelityfx_dx12.dll");
        assert_eq!(f.directory(), Path::new(EXE));
    }
}
