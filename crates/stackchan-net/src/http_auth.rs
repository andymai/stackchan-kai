//! The token rule of each route on the HTTP control plane.
//!
//! Lives here for host-side test coverage, for the same reason as
//! [`crate::http_parse`].

use crate::http_parse::ct_eq;

/// When a route needs the bearer token from `auth.token`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenRule {
    /// Never.
    Open,
    /// When `auth.token` is set.
    WhenSet,
    /// Always. The route refuses each request while `auth.token` is
    /// empty.
    Always,
}

impl TokenRule {
    /// The rule for one route.
    ///
    /// `POST /firmware/update` is not in this table. Its body streams
    /// past the request buffer, so its handler has its own gate.
    #[must_use]
    pub fn for_route(method: &str, path: &str) -> Self {
        match (method, path) {
            ("GET", "/settings/backup")
            | ("PUT", "/settings")
            | ("POST", "/restart" | "/factory-reset") => Self::Always,
            ("PUT" | "POST", _) => Self::WhenSet,
            _ => Self::Open,
        }
    }

    /// Whether a request passes this rule.
    ///
    /// `configured` is `auth.token`, or the empty string while no
    /// config is loaded. `provided` is the token of the request.
    #[must_use]
    pub fn permits(self, configured: &str, provided: Option<&str>) -> bool {
        let token_matches = !configured.is_empty()
            && provided.is_some_and(|t| ct_eq(t.as_bytes(), configured.as_bytes()));
        match self {
            Self::Open => true,
            Self::WhenSet => configured.is_empty() || token_matches,
            Self::Always => token_matches,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "s3cret";

    fn permits(method: &str, path: &str, configured: &str, provided: Option<&str>) -> bool {
        TokenRule::for_route(method, path).permits(configured, provided)
    }

    #[test]
    fn settings_backup_needs_a_configured_token() {
        for provided in [None, Some(""), Some(TOKEN)] {
            assert!(!permits("GET", "/settings/backup", "", provided));
        }
        assert!(permits("GET", "/settings/backup", TOKEN, Some(TOKEN)));
    }

    #[test]
    fn settings_write_needs_a_configured_token() {
        for provided in [None, Some(""), Some(TOKEN)] {
            assert!(!permits("PUT", "/settings", "", provided));
        }
        assert!(permits("PUT", "/settings", TOKEN, Some(TOKEN)));
    }

    #[test]
    fn restart_and_factory_reset_need_a_configured_token() {
        for path in ["/restart", "/factory-reset"] {
            assert!(!permits("POST", path, "", None));
            assert!(!permits("POST", path, "", Some(TOKEN)));
            assert!(permits("POST", path, TOKEN, Some(TOKEN)));
        }
    }

    #[test]
    fn other_write_routes_need_the_token_when_one_is_set() {
        for path in ["/emotion", "/volume", "/behavior", "/listen", "/mcp"] {
            assert!(permits("POST", path, "", None));
            assert!(!permits("POST", path, TOKEN, None));
            assert!(permits("POST", path, TOKEN, Some(TOKEN)));
        }
    }

    #[test]
    fn reads_need_no_token() {
        for path in ["/", "/state", "/state/stream", "/settings", "/health"] {
            assert_eq!(TokenRule::for_route("GET", path), TokenRule::Open);
            assert!(permits("GET", path, TOKEN, None));
        }
    }

    #[test]
    fn wrong_token_gets_no_access_to_a_gated_route() {
        for (method, path) in [
            ("GET", "/settings/backup"),
            ("PUT", "/settings"),
            ("POST", "/restart"),
            ("POST", "/emotion"),
        ] {
            for provided in [
                None,
                Some(""),
                Some("s3cre"),
                Some("s3cret2"),
                Some("S3CRET"),
            ] {
                assert!(!permits(method, path, TOKEN, provided));
            }
        }
    }
}
