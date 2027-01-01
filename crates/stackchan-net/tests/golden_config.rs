//! Host-side integration tests for the RON config schema v1.
//!
//! Layout mirrors `stackchan-sim`'s `tests/` dir convention. Fixtures
//! under `tests/fixtures/` are `include_str!`'d so the binary owns
//! them — a missing file fails the build, not the test.

#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

use stackchan_net::{
    Config, ConfigError, HeadTrim, parse_ron, parse_ron_bare, parse_settings_json_with_current,
    render_ron, render_settings_json,
};

const MINIMAL_RON: &str = include_str!("fixtures/minimal.ron");
const FULL_RON: &str = include_str!("fixtures/full.ron");
const EMPTY_SSID_RON: &str = include_str!("fixtures/empty-ssid.ron");
const BAD_COUNTRY_RON: &str = include_str!("fixtures/bad-country.ron");
const BAD_HOSTNAME_RON: &str = include_str!("fixtures/bad-hostname.ron");
const NO_SNTP_SERVERS_RON: &str = include_str!("fixtures/no-sntp-servers.ron");
const EMPTY_SNTP_ENTRY_RON: &str = include_str!("fixtures/empty-sntp-entry.ron");
const LOWERCASE_COUNTRY_RON: &str = include_str!("fixtures/lowercase-country.ron");

#[test]
fn parses_minimal_fixture() {
    let cfg = parse_ron(MINIMAL_RON).unwrap();
    assert_eq!(cfg.wifi.ssid, "home");
    assert_eq!(cfg.wifi.psk, "redacted");
    assert_eq!(cfg.wifi.country, "US");
    assert_eq!(cfg.mdns.hostname, "stackchan");
    assert_eq!(cfg.time.tz, "UTC");
    assert_eq!(cfg.time.sntp_servers, vec!["pool.ntp.org".to_string()]);
}

#[test]
fn parses_full_fixture() {
    let cfg = parse_ron(FULL_RON).unwrap();
    assert_eq!(cfg.wifi.ssid, "andy-iot");
    assert_eq!(cfg.wifi.country, "JP");
    assert_eq!(cfg.mdns.hostname, "kai-stackchan-01");
    assert_eq!(cfg.time.tz, "America/Los_Angeles");
    // SNTP server ordering must be preserved end-to-end so the
    // firmware's "try in order" loop hits the user's preferred
    // servers first.
    assert_eq!(
        cfg.time.sntp_servers,
        vec![
            "time.nist.gov".to_string(),
            "time.cloudflare.com".to_string(),
            "pool.ntp.org".to_string(),
        ]
    );
    assert_eq!(
        cfg.head,
        HeadTrim {
            pan_trim_deg: -3.0,
            tilt_trim_deg: 47.5,
        }
    );
}

#[test]
fn roundtrip_preserves_values() {
    let original = parse_ron(FULL_RON).unwrap();
    let rendered = render_ron(&original).unwrap();
    let reparsed = parse_ron(&rendered).unwrap();
    assert_eq!(original, reparsed);
}

#[test]
fn default_config_roundtrips() {
    let default = Config::default();
    let rendered = render_ron(&default).unwrap();
    assert_eq!(parse_ron(&rendered).unwrap(), default);
}

#[test]
fn empty_ssid_keeps_the_other_settings() {
    for ssid in ["", "  "] {
        let mut config = parse_ron(FULL_RON).unwrap();
        config.wifi.ssid = ssid.to_string();
        config.auth.token = "control-token".to_string();
        config.behavior.agent_sidecar_url = "http://192.0.2.1:8080".to_string();

        let rendered = render_ron(&config).unwrap();
        assert_eq!(parse_ron(&rendered).unwrap(), config);
        assert_eq!(parse_ron_bare(&rendered).unwrap(), config);
    }
}

#[test]
fn empty_ssid_fixture_loads() {
    assert_eq!(parse_ron(EMPTY_SSID_RON).unwrap().wifi.ssid, "");
    assert_eq!(parse_ron_bare(EMPTY_SSID_RON).unwrap().wifi.ssid, "");
}

#[test]
fn empty_ssid_does_not_hide_a_different_wrong_value() {
    let ron = BAD_COUNTRY_RON.replace("ssid: \"home\"", "ssid: \"\"");
    assert!(ron.contains("ssid: \"\""), "{ron}");
    let err = parse_ron(&ron).unwrap_err();
    assert!(matches!(err, ConfigError::InvalidCountry(_)), "got {err:?}");
}

#[test]
fn settings_request_with_an_empty_ssid_is_rejected() {
    let current = parse_ron(FULL_RON).unwrap();
    for ssid in ["", "  "] {
        let mut config = current.clone();
        config.wifi.ssid = ssid.to_string();
        let body = render_settings_json(&config, false).unwrap();
        let err = parse_settings_json_with_current(&body, &current).unwrap_err();
        assert!(matches!(err, ConfigError::EmptySsid), "got {err:?}");
    }
}

#[test]
fn rejects_bad_country() {
    let err = parse_ron(BAD_COUNTRY_RON).unwrap_err();
    match err {
        ConfigError::InvalidCountry(c) => assert_eq!(c, "USA"),
        other => panic!("expected InvalidCountry, got {other:?}"),
    }
}

#[test]
fn rejects_bad_hostname() {
    let err = parse_ron(BAD_HOSTNAME_RON).unwrap_err();
    match err {
        ConfigError::InvalidHostname(h) => assert_eq!(h, "stack_chan"),
        other => panic!("expected InvalidHostname, got {other:?}"),
    }
}

#[test]
fn rejects_empty_sntp_servers() {
    let err = parse_ron(NO_SNTP_SERVERS_RON).unwrap_err();
    assert!(matches!(err, ConfigError::NoSntpServers), "got {err:?}");
}

#[test]
fn rejects_empty_sntp_entry() {
    let err = parse_ron(EMPTY_SNTP_ENTRY_RON).unwrap_err();
    match err {
        // Index 1 — first entry is "pool.ntp.org" (valid), second is
        // whitespace-only, so the validator fires on index 1.
        ConfigError::EmptySntpServer(idx) => assert_eq!(idx, 1),
        other => panic!("expected EmptySntpServer(1), got {other:?}"),
    }
}

#[test]
fn rejects_lowercase_country() {
    let err = parse_ron(LOWERCASE_COUNTRY_RON).unwrap_err();
    match err {
        ConfigError::InvalidCountry(c) => assert_eq!(c, "us"),
        other => panic!("expected InvalidCountry, got {other:?}"),
    }
}

#[test]
fn rejects_malformed_ron() {
    let err = parse_ron("not valid ron at all").unwrap_err();
    assert!(matches!(err, ConfigError::Parse(_)), "got {err:?}");
}

// ============================================================
// `validate_for_disk` reachability through the serde path.
// `parse_ron_bare` short-circuits some sentinel checks at parse
// time (notably `auth.token`); `parse_ron` does not, so the
// `validate_for_disk` gate is the only thing standing between a
// disk-loaded "***" and downstream consumers. Pin both sides.
// ============================================================

/// Build a complete RON document that pins one secret field to the
/// redaction sentinel. The serde derives demand every field of
/// `EspNowConfig` / `BehaviorConfig`, so round-tripping
/// `parse_ron` + `render_ron` against the full fixture is the
/// cleanest way to produce a valid document with only one field
/// mutated.
fn ron_with_sentinel(mutate: impl FnOnce(&mut Config)) -> String {
    let mut cfg = parse_ron(FULL_RON).unwrap();
    mutate(&mut cfg);
    render_ron(&cfg).unwrap()
}

#[test]
fn parse_ron_rejects_redacted_psk() {
    let ron = ron_with_sentinel(|c| c.wifi.psk = "***".to_string());
    let err = parse_ron(&ron).unwrap_err();
    match err {
        ConfigError::RedactionSentinelOnDisk(field) => assert_eq!(field, "wifi.psk"),
        other => panic!("expected RedactionSentinelOnDisk, got {other:?}"),
    }
}

#[test]
fn parse_ron_rejects_redacted_auth_token() {
    // Confirms the `auth.token` arm of `validate_for_disk` is
    // reachable. `parse_ron_bare` rejects this case earlier via
    // `BareParse`, so the serde path is the only one that
    // exercises this branch.
    let ron = ron_with_sentinel(|c| c.auth.token = "***".to_string());
    let err = parse_ron(&ron).unwrap_err();
    match err {
        ConfigError::RedactionSentinelOnDisk(field) => assert_eq!(field, "auth.token"),
        other => panic!("expected RedactionSentinelOnDisk, got {other:?}"),
    }
}

#[test]
fn parse_ron_rejects_redacted_esp_now_pmk_hex() {
    let ron = ron_with_sentinel(|c| c.esp_now.pmk_hex = "***".to_string());
    let err = parse_ron(&ron).unwrap_err();
    match err {
        ConfigError::RedactionSentinelOnDisk(field) => assert_eq!(field, "esp_now.pmk_hex"),
        other => panic!("expected RedactionSentinelOnDisk, got {other:?}"),
    }
}

#[test]
fn parse_ron_rejects_redacted_esp_now_lmk_hex() {
    let ron = ron_with_sentinel(|c| c.esp_now.lmk_hex = "***".to_string());
    let err = parse_ron(&ron).unwrap_err();
    match err {
        ConfigError::RedactionSentinelOnDisk(field) => assert_eq!(field, "esp_now.lmk_hex"),
        other => panic!("expected RedactionSentinelOnDisk, got {other:?}"),
    }
}

#[test]
fn parse_ron_rejects_redacted_agent_sidecar_token() {
    let ron = ron_with_sentinel(|c| c.behavior.agent_sidecar_token = "***".to_string());
    let err = parse_ron(&ron).unwrap_err();
    match err {
        ConfigError::RedactionSentinelOnDisk(field) => {
            assert_eq!(field, "behavior.agent_sidecar_token");
        }
        other => panic!("expected RedactionSentinelOnDisk, got {other:?}"),
    }
}
