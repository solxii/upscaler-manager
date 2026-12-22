// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! A .NET `DateTime` as System.Text.Json stores it (ISO 8601 text). Replaces the
//! `DateTime` properties of Models/AppConfiguration.cs and Models/OptiScalerProfile.cs.
//!
//! The original text is kept verbatim so a value written by the C# app is written back
//! unchanged. Parsing is on demand, for the few places that compare times.

use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct IsoDateTime(String);

impl IsoDateTime {
    /// `DateTime.MinValue`, the C# default for the cache timestamps.
    pub fn min_value() -> Self {
        Self("0001-01-01T00:00:00".to_string())
    }

    /// The current UTC time in the form `DateTime.UtcNow` serializes to.
    pub fn utc_now() -> Self {
        let d = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Self::from_unix(d.as_secs() as i64, d.subsec_nanos())
    }

    /// UTC time from unix seconds, written like `yyyy-MM-ddTHH:mm:ss.fffffffZ`.
    pub fn from_unix(secs: i64, nanos: u32) -> Self {
        let days = secs.div_euclid(86_400);
        let rem = secs.rem_euclid(86_400);
        let (y, m, d) = civil_from_days(days);
        Self(format!(
            "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:07}Z",
            rem / 3600,
            rem % 3600 / 60,
            rem % 60,
            nanos / 100
        ))
    }

    /// Keeps `text` as it is; see [`Self::unix_secs`] for whether it parses.
    pub fn from_text(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Unix seconds, or `None` when the text is not an ISO 8601 date-time. A value with
    /// no offset is read as UTC (these timestamps are always written as UTC).
    pub fn unix_secs(&self) -> Option<i64> {
        let b = self.0.as_bytes();
        let num = |from: usize, len: usize| -> Option<i64> {
            let s = self.0.get(from..from + len)?;
            if s.bytes().all(|c| c.is_ascii_digit()) {
                s.parse().ok()
            } else {
                None
            }
        };
        if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't' | b' ') {
            return None;
        }
        if b[13] != b':' || b[16] != b':' {
            return None;
        }
        let (y, mo, d) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
        let (h, mi, s) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
        if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 59 {
            return None;
        }
        let mut i = 19;
        if b.get(i) == Some(&b'.') {
            i += 1;
            let start = i;
            while b.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            if i == start {
                return None;
            }
        }
        let offset = match &self.0[i..] {
            "" | "Z" | "z" => 0,
            tz if tz.len() == 6 && (tz.starts_with('+') || tz.starts_with('-')) => {
                let hh: i64 = tz[1..3].parse().ok()?;
                let mm: i64 = tz[4..6].parse().ok()?;
                let total = hh * 3600 + mm * 60;
                if tz.starts_with('-') { -total } else { total }
            }
            _ => return None,
        };
        Some(days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + s - offset)
    }
}

impl Default for IsoDateTime {
    fn default() -> Self {
        Self::min_value()
    }
}

// Howard Hinnant's civil-date algorithms.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_dotnet_text_verbatim() {
        let t = IsoDateTime("2026-03-04T05:06:07.1234567Z".into());
        let json = serde_json::to_string(&t).unwrap();
        assert_eq!(json, "\"2026-03-04T05:06:07.1234567Z\"");
        assert_eq!(serde_json::from_str::<IsoDateTime>(&json).unwrap(), t);
    }

    #[test]
    fn parses_unix_seconds() {
        let t = |s: &str| IsoDateTime(s.into()).unix_secs();
        assert_eq!(t("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(t("2000-03-01T00:00:00"), Some(951_868_800));
        assert_eq!(t("2000-03-01T02:00:00+02:00"), Some(951_868_800));
        assert_eq!(t("2000-02-29T22:00:00.5-02:00"), Some(951_868_800));
        assert_eq!(t("garbage"), None);
        assert_eq!(IsoDateTime::min_value().unix_secs(), Some(-62_135_596_800));
    }

    #[test]
    fn now_is_parseable_and_formatted_like_dotnet() {
        let now = IsoDateTime::utc_now();
        assert!(now.unix_secs().is_some());
        assert!(now.as_str().ends_with('Z'));
        assert_eq!(
            IsoDateTime::from_unix(0, 0).as_str(),
            "1970-01-01T00:00:00.0000000Z"
        );
    }
}
