// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Components/OptiScalerChannels.cs: how OptiScaler's release channels name
//! their builds.

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// A version as a player reads it: a nightly tag (nightly-20261024) by its date, with the
/// tag after it so it can still be matched to OptiScaler's own naming; anything else as is.
pub fn describe(version: &str) -> String {
    let digits = version
        .get(..8)
        .filter(|p| p.eq_ignore_ascii_case("nightly-"))
        .and_then(|_| version.get(8..))
        .filter(|d| d.len() == 8 && d.bytes().all(|b| b.is_ascii_digit()));
    if let Some(d) = digits {
        let (year, month, day): (u32, u32, u32) = (
            d[..4].parse().unwrap_or(0),
            d[4..6].parse().unwrap_or(0),
            d[6..].parse().unwrap_or(0),
        );
        if year >= 1 && (1..=12).contains(&month) && (1..=days_in_month(year, month)).contains(&day)
        {
            return format!("{day} {} {year}  ({version})", MONTHS[(month - 1) as usize]);
        }
    }
    version.to_string()
}

#[cfg(test)]
mod tests {
    use super::describe;

    #[test]
    fn nightlies_read_as_their_date() {
        for (version, shown) in [
            ("nightly-20261024", "24 Oct 2026  (nightly-20261024)"),
            ("0.9.5", "0.9.5"),
            ("nightly-2026", "nightly-2026"),
            ("nightly-20261340", "nightly-20261340"),
        ] {
            assert_eq!(describe(version), shown);
        }
    }
}
