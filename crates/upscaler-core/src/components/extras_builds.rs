// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Names and orders the FSR 4 INT8 builds from the OptiScaler-Extras releases. Their tags
//! read `FSR_4.1.2_Lite_RX7000_Lossy`, `FSR_4.1.1b`, `FSR_4.0.0`: the tag says which
//! version, which variant and which GPU family a build is for, so the list is labelled,
//! filtered and sorted from it. Pure; nothing here reads the network.

use crate::gpu::RadeonGeneration;

/// The Radeon family a build is cut for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RxFamily {
    Rx7000,
    Rx6000,
}

impl RxFamily {
    /// The family a GPU gets, or `None` when it has none (RX 9000, not a Radeon, unknown).
    pub fn of(generation: RadeonGeneration) -> Option<Self> {
        match generation {
            RadeonGeneration::Rdna3 | RadeonGeneration::Rdna3Integrated => Some(Self::Rx7000),
            RadeonGeneration::Rdna2
            | RadeonGeneration::Rdna2Integrated
            | RadeonGeneration::SteamDeck => Some(Self::Rx6000),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Rx7000 => "RX 7000",
            Self::Rx6000 => "RX 6000",
        }
    }
}

/// What a release tag says about its build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtrasBuild {
    /// "FSR 4.1.2 Lite, lossy (RX 7000)": read from the tag.
    pub label: String,
    pub family: Option<RxFamily>,
    /// True for the version the community source also carries.
    pub in_community_source: bool,
    sort: (Vec<u32>, String, bool, bool, bool),
}

fn parse_nums(digits: &str) -> Vec<u32> {
    digits
        .split('.')
        .map_while(|n| n.parse::<u32>().ok())
        .collect()
}

/// Reads a tag. A tag that is not in the `FSR_x.y.z[_...]` form still gets a plain label.
pub fn describe(tag: &str) -> ExtrasBuild {
    let rest = tag
        .strip_prefix("FSR_")
        .or_else(|| tag.strip_prefix("fsr_"))
        .unwrap_or(tag);
    let mut parts = rest.split('_');
    let version = parts.next().unwrap_or(rest);
    let (digits, suffix) = match version.find(|c: char| c.is_ascii_alphabetic()) {
        Some(i) => version.split_at(i),
        None => (version, ""),
    };
    let nums = parse_nums(digits);
    let (mut lite, mut lossy, mut exact, mut family) = (false, false, false, None);
    for p in parts {
        match p.to_ascii_lowercase().as_str() {
            "lite" => lite = true,
            "lossy" => lossy = true,
            "exact" => exact = true,
            "rx7000" => family = Some(RxFamily::Rx7000),
            "rx6000" => family = Some(RxFamily::Rx6000),
            _ => {}
        }
    }
    let mut label = format!("FSR {version}");
    if lite {
        label.push_str(" Lite");
    }
    if lossy {
        label.push_str(", lossy");
    } else if exact {
        label.push_str(", exact");
    }
    if let Some(f) = family {
        label.push_str(&format!(" ({})", f.name()));
    }
    let in_community_source =
        nums.starts_with(&parse_nums(super::fsr4_shader_overrides::COMMUNITY_VERSION));
    ExtrasBuild {
        label,
        family,
        in_community_source,
        sort: (
            nums,
            suffix.to_ascii_lowercase(),
            lite,
            lossy,
            family == Some(RxFamily::Rx6000),
        ),
    }
}

/// The tags to offer, newest first: builds for another GPU family are left out when the
/// GPU's family is known, and the 4.1.2 builds when `hide_4_1_2` (the community source
/// already lists the same files).
pub fn offered(tags: &[String], generation: RadeonGeneration, hide_4_1_2: bool) -> Vec<String> {
    let mine = RxFamily::of(generation);
    let mut list: Vec<(ExtrasBuild, &String)> = tags
        .iter()
        .map(|t| (describe(t), t))
        .filter(|(b, _)| !(hide_4_1_2 && b.in_community_source))
        .filter(|(b, _)| match (mine, b.family) {
            (Some(m), Some(f)) => m == f,
            _ => true,
        })
        .collect();
    // Newest version first; at one version the plain build, then the full ones, then Lite,
    // exact before lossy, RX 7000 before RX 6000.
    list.sort_by(|(a, _), (b, _)| {
        let (an, asuf, al, alossy, a6) = &a.sort;
        let (bn, bsuf, bl, blossy, b6) = &b.sort;
        bn.cmp(an)
            .then_with(|| bsuf.cmp(asuf))
            .then_with(|| al.cmp(bl))
            .then_with(|| alossy.cmp(blossy))
            .then_with(|| a6.cmp(b6))
    });
    list.into_iter().map(|(_, t)| t.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sixteen releases of the Extras repo.
    pub(crate) const TAGS: [&str; 16] = [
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
    ];

    fn tags() -> Vec<String> {
        TAGS.iter().map(|t| t.to_string()).collect()
    }

    #[test]
    fn labels_read_from_the_tag() {
        for (tag, label) in [
            (
                "FSR_4.1.2_Lite_RX7000_Lossy",
                "FSR 4.1.2 Lite, lossy (RX 7000)",
            ),
            ("FSR_4.1.2_RX6000_Exact", "FSR 4.1.2, exact (RX 6000)"),
            ("FSR_4.1.1_Lite_Exact", "FSR 4.1.1 Lite, exact"),
            ("FSR_4.1.1", "FSR 4.1.1"),
            ("FSR_4.1.1b", "FSR 4.1.1b"),
            ("FSR_4.0.0", "FSR 4.0.0"),
        ] {
            assert_eq!(describe(tag).label, label, "{tag}");
        }
    }

    #[test]
    fn every_release_is_offered_when_nothing_narrows_it() {
        for g in [RadeonGeneration::Unknown, RadeonGeneration::NotRadeon] {
            let all = offered(&tags(), g, false);
            assert_eq!(all.len(), 16);
            for t in TAGS {
                assert!(all.iter().any(|a| a == t), "{t} is missing");
            }
        }
    }

    #[test]
    fn newest_first() {
        let all = offered(&tags(), RadeonGeneration::Unknown, false);
        assert!(all[..8].iter().all(|t| t.starts_with("FSR_4.1.2")));
        assert_eq!(
            all[8..],
            [
                "FSR_4.1.1b",
                "FSR_4.1.1",
                "FSR_4.1.1_Lite_Exact",
                "FSR_4.1.1_Lite_Lossy",
                "FSR_4.0.2d",
                "FSR_4.0.2c",
                "FSR_4.0.2b",
                "FSR_4.0.0",
            ]
        );
    }

    #[test]
    fn only_the_gpus_family_is_offered() {
        let r7 = offered(&tags(), RadeonGeneration::Rdna3, false);
        assert_eq!(r7.len(), 12);
        assert!(r7.iter().all(|t| !t.contains("RX6000")));
        let r6 = offered(&tags(), RadeonGeneration::Rdna2, false);
        assert_eq!(r6.len(), 12);
        assert!(r6.iter().all(|t| !t.contains("RX7000")));
        // RX 9000 has no family: everything.
        assert_eq!(offered(&tags(), RadeonGeneration::Rdna4, false).len(), 16);
    }

    #[test]
    fn the_community_source_hides_the_4_1_2_builds() {
        let list = offered(&tags(), RadeonGeneration::Rdna3, true);
        assert_eq!(list.len(), 8);
        assert!(list.iter().all(|t| !t.starts_with("FSR_4.1.2")));
    }
}
