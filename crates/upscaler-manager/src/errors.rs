// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Plain sentences for the errors the core reports, each with a next step. The raw text stays
//! available under "Details" in the banner.

/// The words a person sees for the core's error text `raw`. A text with no entry here is
/// shown as it is: the core writes its own messages in plain words already.
pub fn explain_error(raw: &str) -> String {
    let raw = raw.trim();
    let lower = raw.to_lowercase();
    let has = |s: &str| lower.contains(s);

    if has("no downloadable asset found for the specified optiscaler version") {
        return match version_in(raw) {
            Some(v) => format!(
                "Couldn't find a download for OptiScaler {v}. Pick another version, or check your connection."
            ),
            None => "Couldn't find a download for that OptiScaler version. Pick another version, or check your connection.".into(),
        };
    }
    if has("github is unreachable and no cached url") {
        return match version_in(raw) {
            Some(v) => format!(
                "Couldn't reach GitHub, and OptiScaler {v} isn't saved on this computer. Check your connection and try again."
            ),
            None => "Couldn't reach GitHub, and that version isn't saved on this computer. Check your connection and try again.".into(),
        };
    }
    if has("no downloadable asset found for") {
        return "Couldn't find a download for one of the extra files. Try again later, or check your connection.".into();
    }
    if has("rate limit") || has("limiting requests") {
        return "GitHub is limiting requests right now. Try again in a few minutes.".into();
    }
    if has("could not reach the server") {
        return "Couldn't reach the server. Check your connection and try again.".into();
    }
    if has("the download stopped after") {
        return "The download was cut short, so nothing was changed. Try again.".into();
    }
    if has("no data arrived for") {
        return "The download stalled and was stopped. Check your connection and try again.".into();
    }
    if has("network access to this host is switched off") {
        return "Downloads from that site are switched off. Turn them on in Settings, Network, then try again.".into();
    }
    if has("the server answered http 404") {
        return "The server doesn't have that file any more. Pick another version.".into();
    }
    if let Some(code) = http_status(&lower) {
        return format!("The server answered with an error (HTTP {code}). Try again later.");
    }
    if has("access is denied") || has("permission denied") || has("read-only file system") {
        return "Couldn't write to the game's folder. Close the game and its launcher, then try again.".into();
    }
    if has("no space left") || has("not enough space") {
        return "There isn't enough free space to finish. Free some up and try again.".into();
    }
    raw.to_string()
}

/// True when the text says there is no download for the chosen OptiScaler version, so the
/// fix is another version, not trying again.
pub fn is_missing_version(raw: &str) -> bool {
    raw.to_lowercase()
        .contains("no downloadable asset found for the specified optiscaler version")
}

/// "Cannot install OptiScaler v0.9.5: ..." names the version.
fn version_in(raw: &str) -> Option<String> {
    let rest = raw.split("OptiScaler v").nth(1)?;
    let v: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    let v = v.trim_end_matches('.').to_string();
    (!v.is_empty()).then_some(v)
}

/// The number in "answered HTTP 503 for ...".
fn http_status(lower: &str) -> Option<u16> {
    let rest = lower.split("answered http ").nth(1)?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_download_names_the_version_and_says_what_to_do() {
        let raw = "Cannot install OptiScaler v0.9.5: No downloadable asset found for the specified OptiScaler version.";
        assert_eq!(
            explain_error(raw),
            "Couldn't find a download for OptiScaler 0.9.5. Pick another version, or check your connection."
        );
    }

    #[test]
    fn a_missing_version_is_told_apart() {
        assert!(is_missing_version(
            "Cannot install OptiScaler v0.9.5: No downloadable asset found for the specified OptiScaler version."
        ));
        assert!(!is_missing_version("Could not reach the server: dns error"));
    }

    #[test]
    fn an_unreachable_server_says_to_check_the_connection() {
        assert_eq!(
            explain_error("Could not reach the server: dns error"),
            "Couldn't reach the server. Check your connection and try again."
        );
        let raw = "Cannot install OptiScaler v0.9.4: GitHub is unreachable and no cached URL is available for this version.";
        assert!(explain_error(raw).starts_with("Couldn't reach GitHub, and OptiScaler 0.9.4"));
    }

    #[test]
    fn download_trouble_is_not_blamed_on_the_game() {
        assert!(
            explain_error("The download stopped after 10 of 20 bytes. Nothing was added.")
                .contains("cut short")
        );
        assert!(
            explain_error("No data arrived for 30 seconds. The download was given up on.")
                .contains("stalled")
        );
        assert!(
            explain_error("The server answered HTTP 503 for https://x.test/a.7z.")
                .contains("HTTP 503")
        );
        assert!(
            explain_error("The server answered HTTP 404 for https://x.test/a.7z.")
                .contains("doesn't have that file")
        );
    }

    #[test]
    fn switched_off_and_limited_have_a_next_step() {
        assert!(explain_error("Network access to this host is switched off.").contains("Settings"));
        assert!(
            explain_error("GitHub API rate limit exceeded (HTTP 403).").contains("few minutes")
        );
    }

    #[test]
    fn file_trouble_points_at_the_game_folder() {
        assert!(explain_error("Access is denied. (os error 5)").contains("Close the game"));
    }

    #[test]
    fn an_unknown_message_is_shown_as_it_is() {
        assert_eq!(
            explain_error("  Something the core said plainly.  "),
            "Something the core said plainly."
        );
    }
}
