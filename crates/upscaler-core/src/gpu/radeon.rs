// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Radeon generation lookup. Replaces Services/RadeonGeneration.cs.
//!
//! FSR 4 runs a different model on RDNA 4 than on everything older, and community builds
//! are cut per generation. The C# used regexes; the patterns are small and fixed, so they
//! are matched by hand here to keep the `regex` crate out of the dependency tree.

use super::{GpuInfo, GpuVendor};

/// Which Radeon generation a GPU belongs to, as far as FSR 4 cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RadeonGeneration {
    /// An AMD GPU this could not place. Nothing generation-specific is offered.
    Unknown,
    /// Not an AMD GPU at all.
    NotRadeon,
    /// RX 6000 desktop and laptop cards.
    Rdna2,
    /// RDNA 2 integrated graphics other than the Steam Deck (680M, Ryzen 7000 desktop).
    Rdna2Integrated,
    /// The Steam Deck, LCD and OLED.
    SteamDeck,
    /// RX 7000 desktop and laptop cards.
    Rdna3,
    /// RDNA 3 and 3.5 integrated graphics (780M, 890M, 8060S, the Z1 Extreme and Z2).
    Rdna3Integrated,
    /// RX 9000.
    Rdna4,
}

/// Places a GPU in a [`RadeonGeneration`], by PCI device ID first and its name second.
pub fn radeon_generation(gpu: Option<&GpuInfo>) -> RadeonGeneration {
    let Some(gpu) = gpu else {
        return RadeonGeneration::Unknown;
    };
    if gpu.vendor != GpuVendor::Amd {
        return RadeonGeneration::NotRadeon;
    }
    if let Some(id) = gpu.device_id {
        let by_id = from_device_id(id);
        if by_id != RadeonGeneration::Unknown {
            return by_id;
        }
    }
    from_name(&gpu.name)
}

/// The generation a PCI device ID belongs to. Discrete chips take whole ranges, which AMD
/// allocates per family; integrated parts are listed one by one, and only where the ID is
/// certain - anything else falls through to the name.
pub fn from_device_id(id: u32) -> RadeonGeneration {
    use RadeonGeneration::*;
    match id {
        0x163F | 0x1435 => SteamDeck,               // Van Gogh, Sephiroth
        0x7540..=0x75FF => Rdna4,                   // Navi 48, Navi 44
        0x7440..=0x749F => Rdna3,                   // Navi 31, 32, 33
        0x73A0..=0x73FF | 0x7420..=0x743F => Rdna2, // Navi 21, 22, 23, 24
        0x15BF | 0x15C8 | 0x150E | 0x1586 => Rdna3Integrated, // Phoenix, Strix, Strix Halo
        0x1681 | 0x164E | 0x1506 => Rdna2Integrated, // Rembrandt, Raphael, Mendocino
        _ => Unknown,
    }
}

/// The generation a GPU name points to. lspci names carry the chip's codename ("Navi 31
/// [Radeon RX 7900 XT/7900 XTX]"), Windows names the product ("AMD Radeon RX 7800 XT");
/// both are read.
pub fn from_name(name: &str) -> RadeonGeneration {
    use RadeonGeneration::*;
    if name.trim().is_empty() {
        return Unknown;
    }
    let lower: Vec<char> = name.to_lowercase().chars().collect();
    let text: String = lower.iter().collect();
    let has = |needles: &[&str]| needles.iter().any(|n| text.contains(n));

    if has(&[
        "vangogh",
        "van gogh",
        "sephiroth",
        "custom gpu 0405",
        "custom gpu 0932",
    ]) {
        return SteamDeck;
    }
    // \b(7[2-8]0M|8[4-9]0M|80[5-6]0S)\b
    if has(&["phoenix", "hawkpoint", "hawk point", "strix", "krackan"])
        || has_word(&lower, |w| {
            matches!(
                w,
                [b'7', b'2'..=b'8', b'0', b'm'] | [b'8', b'4'..=b'9', b'0', b'm']
            ) || matches!(w, [b'8', b'0', b'5' | b'6', b'0', b's'])
        })
    {
        return Rdna3Integrated;
    }
    // \b(6[6-8]0M)\b
    if has(&["rembrandt", "raphael", "mendocino"])
        || has_word(&lower, |w| matches!(w, [b'6', b'6'..=b'8', b'0', b'm']))
    {
        return Rdna2Integrated;
    }

    // Navi\s*(\d)\d
    let mut from = 0;
    while let Some(at) = find_from(&lower, "navi", from) {
        let mut i = at + 4;
        while lower.get(i).is_some_and(|c| c.is_whitespace()) {
            i += 1;
        }
        if let (Some(a), Some(b)) = (lower.get(i), lower.get(i + 1))
            && a.is_ascii_digit()
            && b.is_ascii_digit()
        {
            return match a {
                '2' => Rdna2,
                '3' => Rdna3,
                '4' => Rdna4,
                _ => Unknown,
            };
        }
        from = at + 1;
    }

    // \bRX\s*([679])\d{3}
    let mut from = 0;
    while let Some(at) = find_from(&lower, "rx", from) {
        let boundary = at == 0 || !is_word_char(lower[at - 1]);
        if boundary {
            let mut i = at + 2;
            while lower.get(i).is_some_and(|c| c.is_whitespace()) {
                i += 1;
            }
            let digits_ok = (1..=3).all(|k| lower.get(i + k).is_some_and(|c| c.is_ascii_digit()));
            if digits_ok {
                match lower.get(i) {
                    Some('6') => return Rdna2,
                    Some('7') => return Rdna3,
                    Some('9') => return Rdna4,
                    _ => {}
                }
            }
        }
        from = at + 1;
    }
    Unknown
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// True if any whole word (a maximal run of word characters) satisfies `pred`, given as ASCII bytes.
fn has_word(chars: &[char], pred: impl Fn(&[u8]) -> bool) -> bool {
    chars
        .split(|&c| !is_word_char(c))
        .filter(|w| !w.is_empty() && w.iter().all(char::is_ascii))
        .any(|w| {
            let bytes: Vec<u8> = w.iter().map(|&c| c as u8).collect();
            pred(&bytes)
        })
}

fn find_from(hay: &[char], needle: &str, from: usize) -> Option<usize> {
    let n: Vec<char> = needle.chars().collect();
    (from..hay.len().saturating_sub(n.len() - 1)).find(|&i| hay[i..i + n.len()] == n[..])
}

/// The generation in the words a player knows it by.
pub fn describe(generation: RadeonGeneration) -> &'static str {
    use RadeonGeneration::*;
    match generation {
        Rdna2 => "RX 6000 (RDNA 2)",
        Rdna2Integrated => "RDNA 2 integrated graphics",
        SteamDeck => "Steam Deck",
        Rdna3 => "RX 7000 (RDNA 3)",
        Rdna3Integrated => "RDNA 3 integrated graphics",
        Rdna4 => "RX 9000 (RDNA 4)",
        NotRadeon => "a non-AMD GPU",
        Unknown => "an AMD GPU whose generation could not be read",
    }
}

#[cfg(test)]
mod tests {
    use super::RadeonGeneration::*;
    use super::*;

    fn amd(name: &str, id: Option<u32>) -> GpuInfo {
        GpuInfo {
            vendor: GpuVendor::Amd,
            name: name.into(),
            device_id: id,
            ..Default::default()
        }
    }

    #[test]
    fn the_device_id_decides() {
        for (id, expected) in [
            (0x7550, Rdna4),
            (0x7590, Rdna4),
            (0x744C, Rdna3),
            (0x747E, Rdna3),
            (0x7480, Rdna3),
            (0x73BF, Rdna2),
            (0x73DF, Rdna2),
            (0x743F, Rdna2),
            (0x163F, SteamDeck),
            (0x1435, SteamDeck),
            (0x15BF, Rdna3Integrated),
            (0x1681, Rdna2Integrated),
        ] {
            assert_eq!(
                radeon_generation(Some(&amd("AMD Radeon Graphics", Some(id)))),
                expected,
                "id {id:#x}"
            );
        }
    }

    #[test]
    fn without_an_id_the_name_decides() {
        for (name, expected) in [
            (
                "Advanced Micro Devices, Inc. [AMD/ATI] Navi 48 [Radeon RX 9070/9070 XT]",
                Rdna4,
            ),
            (
                "Advanced Micro Devices, Inc. [AMD/ATI] Navi 31 [Radeon RX 7900 XT/7900 XTX]",
                Rdna3,
            ),
            (
                "Advanced Micro Devices, Inc. [AMD/ATI] Navi 22 [Radeon RX 6700/6700 XT/6750 XT]",
                Rdna2,
            ),
            ("AMD Radeon RX 9070 XT", Rdna4),
            ("AMD Radeon RX 7800 XT", Rdna3),
            ("AMD Radeon RX 6600", Rdna2),
            (
                "Advanced Micro Devices, Inc. [AMD/ATI] VanGogh [AMD Custom GPU 0405]",
                SteamDeck,
            ),
            (
                "Advanced Micro Devices, Inc. [AMD/ATI] Phoenix1",
                Rdna3Integrated,
            ),
            ("AMD Radeon 780M Graphics", Rdna3Integrated),
            ("AMD Radeon 890M", Rdna3Integrated),
            ("AMD Radeon(TM) Graphics", Unknown),
        ] {
            assert_eq!(
                radeon_generation(Some(&amd(name, None))),
                expected,
                "{name}"
            );
        }
    }

    #[test]
    fn name_edge_cases_match_the_regexes() {
        assert_eq!(from_name("AMD Radeon 8060S Graphics"), Rdna3Integrated);
        assert_eq!(from_name("AMD Radeon 680M"), Rdna2Integrated);
        assert_eq!(from_name("Radeon Hawk Point"), Rdna3Integrated);
        assert_eq!(from_name("AMD Radeon RX7900 XTX"), Rdna3);
        assert_eq!(from_name("AMD Radeon RX 5700 XT"), Unknown); // RX 5000 is not 6/7/9
        assert_eq!(from_name("NAVI  21"), Rdna2);
        assert_eq!(from_name("Navi 10"), Unknown);
        assert_eq!(from_name("AMD Radeon 7800M"), Unknown); // not a whole-word match list entry
        assert_eq!(from_name("xRX 7600"), Unknown); // no word boundary before RX
        assert_eq!(from_name(""), Unknown);
        assert_eq!(from_name("   "), Unknown);
    }

    #[test]
    fn an_id_outside_the_table_falls_back_to_the_name() {
        assert_eq!(
            radeon_generation(Some(&amd("AMD Radeon RX 7700 XT", Some(0x0001)))),
            Rdna3
        );
    }

    #[test]
    fn other_vendors_are_not_radeons() {
        let nv = GpuInfo {
            vendor: GpuVendor::Nvidia,
            name: "NVIDIA GeForce RTX 4070".into(),
            ..Default::default()
        };
        assert_eq!(radeon_generation(Some(&nv)), NotRadeon);
        assert_eq!(radeon_generation(None), Unknown);
    }

    #[test]
    fn describe_uses_player_words() {
        assert_eq!(describe(Rdna4), "RX 9000 (RDNA 4)");
        assert_eq!(describe(NotRadeon), "a non-AMD GPU");
        assert_eq!(
            describe(Unknown),
            "an AMD GPU whose generation could not be read"
        );
    }
}
