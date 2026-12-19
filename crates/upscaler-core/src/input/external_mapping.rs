// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Detects Steam Input (or similar) already mapping the pad to the keyboard. Replaces the
//! duplicate-press logic in App/Services/GamepadNavigator.cs, minus the UI.

use std::time::{Duration, Instant};

/// How close two presses of the same key have to be to be the same press arriving twice.
const DUPLICATE_WINDOW: Duration = Duration::from_millis(250);
const DUPLICATES_BEFORE_BACKING_OFF: u32 = 3;

/// Steam Input maps the pad to the keyboard while we read the same pad directly, so every
/// press arrives twice. The UI layer feeds this the keys it synthesizes
/// ([`note_sent`](Self::note_sent)) and the real keys it sees from the input pipeline
/// ([`note_external`](Self::note_external)). Detection is deliberately narrow: the *same
/// key* within a few hundred milliseconds, several times over, so a layout that emits
/// something else never makes us back off when we are the only thing driving the UI.
#[derive(Debug)]
pub struct ExternalMappingDetector<K: Copy + PartialEq> {
    last_sent: Option<(K, Instant)>,
    last_external: Option<(K, Instant)>,
    duplicates: u32,
    deferring: bool,
}

impl<K: Copy + PartialEq> Default for ExternalMappingDetector<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Copy + PartialEq> ExternalMappingDetector<K> {
    pub fn new() -> Self {
        Self {
            last_sent: None,
            last_external: None,
            duplicates: 0,
            deferring: false,
        }
    }

    /// True when something else is already turning this controller into key presses,
    /// so the caller should stop synthesizing keys as well.
    pub fn is_deferring(&self) -> bool {
        self.deferring
    }

    /// A real key press that did not come from us. Returns true if this tipped the
    /// detector into deferring.
    pub fn note_external(&mut self, key: K, now: Instant) -> bool {
        if self.deferring {
            return false;
        }
        self.last_external = Some((key, now));
        match self.last_sent {
            Some((k, at)) if k == key && now.duration_since(at) <= DUPLICATE_WINDOW => {
                self.count_duplicate()
            }
            _ => false,
        }
    }

    /// A key press we are about to synthesize. The external mapping may land either side
    /// of ours, so this checks the other order too. Returns true if this tipped the
    /// detector into deferring (the caller should then skip sending it).
    pub fn note_sent(&mut self, key: K, now: Instant) -> bool {
        if self.deferring {
            return false;
        }
        let tipped = match self.last_external {
            Some((k, at)) if k == key && now.duration_since(at) <= DUPLICATE_WINDOW => {
                self.count_duplicate()
            }
            _ => false,
        };
        self.last_sent = Some((key, now));
        tipped
    }

    fn count_duplicate(&mut self) -> bool {
        self.duplicates += 1;
        if self.duplicates < DUPLICATES_BEFORE_BACKING_OFF {
            return false;
        }
        self.deferring = true;
        crate::log!(
            "[Gamepad] Every press is arriving twice - something else (Steam Input?) is \
             already mapping this controller to the keyboard. Leaving navigation to it; \
             the scroll stick keeps working."
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backs_off_after_three_same_key_duplicates() {
        let t0 = Instant::now();
        let mut d = ExternalMappingDetector::new();
        for i in 0..3u64 {
            let t = t0 + Duration::from_secs(i);
            assert!(!d.is_deferring());
            d.note_sent('d', t);
            d.note_external('d', t + Duration::from_millis(20));
        }
        assert!(d.is_deferring());
    }

    #[test]
    fn external_landing_first_is_detected_too() {
        let t0 = Instant::now();
        let mut d = ExternalMappingDetector::new();
        for i in 0..3u64 {
            let t = t0 + Duration::from_secs(i);
            d.note_external('d', t);
            d.note_sent('d', t + Duration::from_millis(20));
        }
        assert!(d.is_deferring());
    }

    #[test]
    fn different_keys_or_late_presses_never_count() {
        let t0 = Instant::now();
        let mut d = ExternalMappingDetector::new();
        for i in 0..10u64 {
            let t = t0 + Duration::from_secs(i * 2);
            d.note_sent('d', t);
            d.note_external('x', t + Duration::from_millis(20)); // other key
            d.note_external('d', t + Duration::from_millis(600)); // too late
        }
        assert!(!d.is_deferring());
    }
}
