use super::{
    plex::Plex,
    scanner::{changes::Source, Scanner},
    tautulli,
};
use crate::Settings;

impl Settings {
    pub(crate) fn from_env(http: &reqwest::Client, scanner: &Scanner) -> Self {
        let plex_configured = Plex::configured(http).is_ok();
        let ttl = std::env::var("RECOMMENDATION_TTL_SECONDS").unwrap_or_default();
        let (home_ttl_seconds, tag_ttl_seconds) = cache_times(&ttl);
        Self {
            plex_configured,
            sonarr_enabled: Source::Sonarr.configured(scanner).is_some(),
            rescan_enabled: Source::Rescan.configured(scanner).is_some(),
            webhook_enabled: (plex_configured || scanner.receives_notifications())
                && tautulli::token().is_some(),
            home_ttl_seconds,
            tag_ttl_seconds,
        }
    }
}

fn cache_times(value: &str) -> (u64, u64) {
    match value.trim().parse::<u64>() {
        Ok(seconds @ 60..=86400) => (seconds, seconds),
        _ => {
            if !value.trim().is_empty() {
                eprintln!("RECOMMENDATION_TTL_SECONDS must be 60–86400. Using defaults.");
            }
            (600, 3600)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_override_is_bounded_and_optional() {
        for value in [
            "",
            "   ",
            "0",
            "59",
            "-1",
            "86401",
            "oops",
            "18446744073709551615",
        ] {
            assert_eq!(cache_times(value), (600, 3600));
        }
        assert_eq!(cache_times(" 60 "), (60, 60));
        assert_eq!(cache_times("86400"), (86400, 86400));
    }
}
