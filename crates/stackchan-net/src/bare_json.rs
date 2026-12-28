//! Hand-rolled JSON parser + renderer for [`crate::Config`].
//!
//! Symmetric with [`crate::bare::parse_ron_bare`] /
//! [`crate::bare::render_ron_bare`] but for the wire format the
//! firmware HTTP control plane uses on `GET /settings` and
//! `PUT /settings`. SD persistence stays RON; HTTP stays JSON.
//!
//! Keeping the parser hand-rolled (no `serde`, no `serde_json`)
//! mirrors the RON approach: the firmware crate disables
//! [`stackchan-net`'s default `parse` feature](crate) to avoid
//! pulling `serde/std` onto `xtensa-esp32s3-none-elf`. See
//! [`crate::bare`] for the full rationale.
//!
//! Schema is fixed to v1: top-level object, three nested objects,
//! string fields, one `Vec<String>`. Anything outside that surface
//! returns [`ConfigError::BareParse`].

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt::Write as _;

use crate::config::{
    AppearanceConfig, AudioConfig, AuthConfig, BehaviorConfig, Config, EspNowConfig, HeadTrim,
    MdnsConfig, TimeConfig, TrackerSettings, WifiConfig, validate,
};
use crate::error::ConfigError;

/// Sentinel emitted by [`render_settings_json`] when `redact_secrets = true`.
///
/// Doubles as a "preserve current value" marker on the input side:
/// a `PUT /settings` body that echoes `"***"` back for the PSK
/// keeps whatever's currently persisted instead of overwriting with
/// the placeholder. Callers merge via [`merge_settings_with_current`]
/// before writing back to disk.
pub const PSK_REDACTED: &str = "***";

/// Sentinel emitted in place of a non-empty `auth.token` on render.
///
/// Same `"preserve current value"` semantics on the input side as
/// [`PSK_REDACTED`] — see [`merge_settings_with_current`].
pub const TOKEN_REDACTED: &str = "***";

/// Sentinel emitted in place of a non-empty `behavior.agent_sidecar_token` on render.
///
/// Same redaction + preserve-on-echo discipline as [`PSK_REDACTED`]
/// and [`TOKEN_REDACTED`] — the sidecar bearer secret is just as
/// sensitive as the AP PSK or the device auth token.
pub const SIDECAR_TOKEN_REDACTED: &str = "***";

/// Sentinel emitted in place of a non-empty `esp_now.pmk_hex` /
/// `esp_now.lmk_hex` on render.
///
/// Same `"preserve current value"` semantics on the input side as
/// [`PSK_REDACTED`] — see [`merge_settings_with_current`].
pub const ESP_NOW_KEY_REDACTED: &str = "***";

/// Parse a schema-v1 JSON object into a [`Config`].
///
/// Whitespace tolerant. Unknown keys are rejected (typo guard).
/// String escapes: `\\`, `\"`, `\n`, `\t`, `\r`. Numbers, booleans,
/// nulls, and `\u{...}` escapes are not supported — the schema
/// doesn't need them.
///
/// # Errors
///
/// Returns [`ConfigError::BareParse`] on any structural mismatch
/// (missing field, unknown key, bad string escape, runaway
/// literal), then runs the shared [`validate`] gate so out-of-range
/// values surface the same `Invalid*` variants as
/// [`crate::parse_ron`]. A [`PSK_REDACTED`] sentinel is *not* an
/// error — it parses through for [`merge_settings_with_current`] to
/// substitute downstream.
pub fn parse_settings_json(input: &str) -> Result<Config, ConfigError> {
    parse_settings_json_with_current(input, &Config::default())
}

/// Like [`parse_settings_json`], but optional blocks absent from the
/// body keep their values from `current` instead of resetting to
/// struct defaults.
///
/// This is the `PUT /settings` entry point: a hand-trimmed body that
/// omits `tracker` or `esp_now` must not silently erase dialled-in
/// calibration or pairing keys on a 200 response. Blocks present in
/// the body still replace wholesale; [`merge_settings_with_current`]
/// remains the separate, field-level sentinel pass for redacted
/// secrets.
///
/// # Errors
///
/// Same surface as [`parse_settings_json`]; [`validate`] runs on the
/// merged result so a body that only validates together with the
/// preserved blocks still gets the full gate.
pub fn parse_settings_json_with_current(
    input: &str,
    current: &Config,
) -> Result<Config, ConfigError> {
    let mut p = Parser::new(input);
    let config = p.parse_config(current)?;
    p.skip_ws();
    if !p.input.is_empty() {
        return Err(bare_err("trailing data after object", ""));
    }
    validate(&config)?;
    Ok(config)
}

/// Substitute the redacted PSK / token sentinels in a parsed body
/// with the values from `current`.
///
/// `PUT /settings` bodies may echo `"***"` back for [`PSK_REDACTED`]
/// or [`TOKEN_REDACTED`]; this helper means "keep current value"
/// rather than "overwrite with literal `***`."
///
/// Without this step, an operator who edits the hostname in the
/// dashboard form (or via curl with the JSON returned by
/// `GET /settings`) would unintentionally clobber the real PSK or
/// token with the placeholder string. Anything other than the
/// sentinel is taken at face value: an empty PSK clears the key
/// (open-AP), an empty token disables auth, an explicit value
/// overwrites.
///
/// Fields the wire format doesn't redact (`ssid`, `country`,
/// `mdns.hostname`, `time.*`, `audio.*`, `tracker.*`, `head.*`) pass
/// through from `new` unchanged.
#[must_use]
pub fn merge_settings_with_current(new: Config, current: &Config) -> Config {
    Config {
        wifi: WifiConfig {
            ssid: new.wifi.ssid,
            psk: if new.wifi.psk == PSK_REDACTED {
                current.wifi.psk.clone()
            } else {
                new.wifi.psk
            },
            country: new.wifi.country,
        },
        mdns: new.mdns,
        time: new.time,
        auth: AuthConfig {
            token: if new.auth.token == TOKEN_REDACTED {
                current.auth.token.clone()
            } else {
                new.auth.token
            },
        },
        audio: new.audio,
        tracker: new.tracker,
        esp_now: EspNowConfig {
            enabled: new.esp_now.enabled,
            // Same redaction discipline as `wifi.psk`: the placeholder
            // sentinel preserves the persisted secret while a non-empty
            // explicit value overwrites and an empty string clears.
            pmk_hex: if new.esp_now.pmk_hex == ESP_NOW_KEY_REDACTED {
                current.esp_now.pmk_hex.clone()
            } else {
                new.esp_now.pmk_hex
            },
            peer_mac: new.esp_now.peer_mac,
            lmk_hex: if new.esp_now.lmk_hex == ESP_NOW_KEY_REDACTED {
                current.esp_now.lmk_hex.clone()
            } else {
                new.esp_now.lmk_hex
            },
            channel: new.esp_now.channel,
            tx_rate_hz: new.esp_now.tx_rate_hz,
        },
        behavior: BehaviorConfig {
            agent_sidecar_token: if new.behavior.agent_sidecar_token == SIDECAR_TOKEN_REDACTED {
                current.behavior.agent_sidecar_token.clone()
            } else {
                new.behavior.agent_sidecar_token
            },
            ..new.behavior
        },
        head: new.head,
        appearance: new.appearance,
    }
}

/// Render a [`Config`] to a compact JSON string.
///
/// `redact_secrets = true` replaces `wifi.psk` and any non-empty
/// `auth.token` with `"***"` so the output is safe to expose to
/// unauthed callers (HTTP `GET /settings` passes `true`). An empty
/// token renders as `""` regardless — there's nothing to redact and
/// the empty string is its own meaningful value (= auth disabled).
/// `redact_secrets = false` round-trips losslessly with
/// [`parse_settings_json`].
///
/// # Errors
///
/// Currently infallible — kept as `Result` for symmetry with
/// [`crate::render_ron`].
#[allow(
    clippy::too_many_lines,
    reason = "single linear render: emitting one schema-v1 JSON document end to end. \
              Splitting per nested object fragments the layout review and would force \
              callers through a builder API for no readability gain."
)]
pub fn render_settings_json(config: &Config, redact_secrets: bool) -> Result<String, ConfigError> {
    let mut out = String::new();
    out.push('{');
    out.push_str("\"wifi\":{");
    push_string_field(&mut out, "ssid", &config.wifi.ssid);
    out.push(',');
    let psk_view: &str = if redact_secrets && !config.wifi.psk.is_empty() {
        PSK_REDACTED
    } else {
        &config.wifi.psk
    };
    push_string_field(&mut out, "psk", psk_view);
    out.push(',');
    push_string_field(&mut out, "country", &config.wifi.country);
    out.push_str("},\"mdns\":{");
    push_string_field(&mut out, "hostname", &config.mdns.hostname);
    out.push_str("},\"time\":{");
    push_string_field(&mut out, "tz", &config.time.tz);
    out.push_str(",\"sntp_servers\":[");
    for (idx, s) in config.time.sntp_servers.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        push_string_literal(&mut out, s);
    }
    out.push_str("]},\"auth\":{");
    let token_view: &str = if redact_secrets && !config.auth.token.is_empty() {
        TOKEN_REDACTED
    } else {
        &config.auth.token
    };
    push_string_field(&mut out, "token", token_view);
    out.push_str("},\"audio\":{");
    let _ = write!(
        out,
        "\"volume_pct\":{},\"muted\":{}",
        config.audio.volume_pct, config.audio.muted
    );
    out.push_str("},\"tracker\":{");
    let _ = write!(
        out,
        "\"fov_h_deg\":{fov_h:?},\"fov_v_deg\":{fov_v:?},\
         \"target_smoothing_alpha\":{alpha:?},\
         \"flip_x\":{flip_x},\"flip_y\":{flip_y}",
        fov_h = config.tracker.fov_h_deg,
        fov_v = config.tracker.fov_v_deg,
        alpha = config.tracker.target_smoothing_alpha,
        flip_x = config.tracker.flip_x,
        flip_y = config.tracker.flip_y,
    );
    out.push_str("},\"esp_now\":{");
    let _ = write!(out, "\"enabled\":{}", config.esp_now.enabled);
    out.push(',');
    push_string_field(
        &mut out,
        "pmk_hex",
        if redact_secrets && !config.esp_now.pmk_hex.is_empty() {
            ESP_NOW_KEY_REDACTED
        } else {
            &config.esp_now.pmk_hex
        },
    );
    out.push(',');
    push_string_field(&mut out, "peer_mac", &config.esp_now.peer_mac);
    out.push(',');
    push_string_field(
        &mut out,
        "lmk_hex",
        if redact_secrets && !config.esp_now.lmk_hex.is_empty() {
            ESP_NOW_KEY_REDACTED
        } else {
            &config.esp_now.lmk_hex
        },
    );
    out.push_str(",\"channel\":");
    match config.esp_now.channel {
        Some(ch) => {
            let _ = write!(out, "{ch}");
        }
        None => out.push_str("null"),
    }
    let _ = write!(out, ",\"tx_rate_hz\":{}", config.esp_now.tx_rate_hz);
    out.push_str("},\"behavior\":{");
    let _ = write!(
        out,
        "\"soliloquy_enabled\":{},\"hourly_chime_enabled\":{},\"battery_icon_enabled\":{},\"toast_overlay_enabled\":{},\"auto_torque_release_ms\":{},",
        config.behavior.soliloquy_enabled,
        config.behavior.hourly_chime_enabled,
        config.behavior.battery_icon_enabled,
        config.behavior.toast_overlay_enabled,
        config.behavior.auto_torque_release_ms,
    );
    push_string_field(
        &mut out,
        "audio_debug_udp_target",
        &config.behavior.audio_debug_udp_target,
    );
    out.push(',');
    push_string_field(
        &mut out,
        "agent_sidecar_url",
        &config.behavior.agent_sidecar_url,
    );
    out.push(',');
    push_string_field(
        &mut out,
        "agent_sidecar_token",
        if redact_secrets && !config.behavior.agent_sidecar_token.is_empty() {
            SIDECAR_TOKEN_REDACTED
        } else {
            &config.behavior.agent_sidecar_token
        },
    );
    out.push(',');
    push_string_field(
        &mut out,
        "follower_leader_hostname",
        &config.behavior.follower_leader_hostname,
    );
    let _ = write!(
        out,
        ",\"wake_word_enabled\":{}",
        config.behavior.wake_word_enabled
    );
    let _ = write!(
        out,
        ",\"wake_word_threshold\":{}",
        config.behavior.wake_word_threshold
    );
    let _ = write!(
        out,
        ",\"wake_word_arena_kib\":{}",
        config.behavior.wake_word_arena_kib
    );
    out.push(',');
    push_string_field(&mut out, "persona_name", &config.behavior.persona_name);
    out.push(',');
    push_string_field(&mut out, "voicevox_url", &config.behavior.voicevox_url);
    let _ = write!(
        out,
        ",\"voicevox_speaker_id\":{}",
        config.behavior.voicevox_speaker_id
    );
    out.push_str("},\"head\":{");
    let _ = write!(
        out,
        "\"pan_trim_deg\":{pan:?},\"tilt_trim_deg\":{tilt:?}",
        pan = config.head.pan_trim_deg,
        tilt = config.head.tilt_trim_deg,
    );
    out.push_str("},\"appearance\":{");
    push_string_field(&mut out, "palette", &config.appearance.palette);
    out.push(',');
    push_string_field(&mut out, "face_geometry", &config.appearance.face_geometry);
    out.push_str("}}");
    Ok(out)
}

/// Helper: emit `"name":"value"` (no leading comma — the caller
/// places commas between fields).
fn push_string_field(out: &mut String, name: &str, value: &str) {
    out.push('"');
    out.push_str(name);
    out.push_str("\":");
    push_string_literal(out, value);
}

/// Helper: emit a quoted JSON string with `\\`, `\"`, `\n`, `\t`,
/// `\r` escapes. Other control characters pass through unescaped —
/// this is firmware-emitted output bound for a trusted client, not
/// arbitrary user data.
fn push_string_literal(out: &mut String, value: &str) {
    out.push('"');
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out.push('"');
}

/// Recursive-descent parser over a `&str` cursor. Mirrors the
/// shape of [`crate::bare::Parser`] but for JSON delimiters.
struct Parser<'a> {
    /// Remaining input. `advance` slides the start pointer; nothing
    /// is allocated for tokens.
    input: &'a str,
}

impl<'a> Parser<'a> {
    /// Construct a fresh parser over `input`.
    const fn new(input: &'a str) -> Self {
        Self { input }
    }

    /// Top-level grammar: parse the schema-v1 outer object.
    #[allow(
        clippy::too_many_lines,
        reason = "single linear dispatch: one match arm per schema-v1 top-level field. \
                  Splitting per field would scatter the duplicate/missing-field bookkeeping \
                  for no readability gain."
    )]
    fn parse_config(&mut self, current: &Config) -> Result<Config, ConfigError> {
        self.skip_ws();
        self.expect_char('{')?;
        let mut wifi: Option<WifiConfig> = None;
        let mut mdns: Option<MdnsConfig> = None;
        let mut time: Option<TimeConfig> = None;
        let mut auth: Option<AuthConfig> = None;
        let mut audio: Option<AudioConfig> = None;
        let mut tracker: Option<TrackerSettings> = None;
        let mut esp_now: Option<EspNowConfig> = None;
        let mut behavior: Option<BehaviorConfig> = None;
        let mut head: Option<HeadTrim> = None;
        let mut appearance: Option<AppearanceConfig> = None;
        loop {
            self.skip_ws();
            if self.try_consume_char('}') {
                break;
            }
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect_char(':')?;
            self.skip_ws();
            match key.as_str() {
                "wifi" => {
                    if wifi.is_some() {
                        return Err(bare_err("duplicate top-level field", "wifi"));
                    }
                    wifi = Some(self.parse_wifi()?);
                }
                "mdns" => {
                    if mdns.is_some() {
                        return Err(bare_err("duplicate top-level field", "mdns"));
                    }
                    mdns = Some(self.parse_mdns()?);
                }
                "time" => {
                    if time.is_some() {
                        return Err(bare_err("duplicate top-level field", "time"));
                    }
                    time = Some(self.parse_time()?);
                }
                "auth" => {
                    if auth.is_some() {
                        return Err(bare_err("duplicate top-level field", "auth"));
                    }
                    auth = Some(self.parse_auth()?);
                }
                "audio" => {
                    if audio.is_some() {
                        return Err(bare_err("duplicate top-level field", "audio"));
                    }
                    audio = Some(self.parse_audio()?);
                }
                "tracker" => {
                    if tracker.is_some() {
                        return Err(bare_err("duplicate top-level field", "tracker"));
                    }
                    tracker = Some(self.parse_tracker()?);
                }
                "esp_now" => {
                    if esp_now.is_some() {
                        return Err(bare_err("duplicate top-level field", "esp_now"));
                    }
                    esp_now = Some(self.parse_esp_now()?);
                }
                "behavior" => {
                    if behavior.is_some() {
                        return Err(bare_err("duplicate top-level field", "behavior"));
                    }
                    behavior = Some(self.parse_behavior()?);
                }
                "head" => {
                    if head.is_some() {
                        return Err(bare_err("duplicate top-level field", "head"));
                    }
                    head = Some(self.parse_head()?);
                }
                "appearance" => {
                    if appearance.is_some() {
                        return Err(bare_err("duplicate top-level field", "appearance"));
                    }
                    appearance = Some(self.parse_appearance()?);
                }
                other => return Err(bare_err("unknown top-level field", other)),
            }
            self.skip_ws();
            if !self.try_consume_char(',') && !self.peek_eq('}') {
                return Err(bare_err("expected ',' or '}'", ""));
            }
        }
        Ok(Config {
            wifi: wifi.ok_or_else(|| bare_err("missing field 'wifi'", ""))?,
            mdns: mdns.ok_or_else(|| bare_err("missing field 'mdns'", ""))?,
            time: time.ok_or_else(|| bare_err("missing field 'time'", ""))?,
            // The remaining blocks are optional for migration (bodies
            // emitted before each block landed don't have them) and
            // fall back to `current`: struct defaults via
            // `parse_settings_json`, the live snapshot via
            // `parse_settings_json_with_current` so an omitted block
            // never wipes persisted state.
            auth: auth.unwrap_or_else(|| current.auth.clone()),
            audio: audio.unwrap_or(current.audio),
            tracker: tracker.unwrap_or(current.tracker),
            esp_now: esp_now.unwrap_or_else(|| current.esp_now.clone()),
            behavior: behavior.unwrap_or_else(|| current.behavior.clone()),
            head: head.unwrap_or(current.head),
            appearance: appearance.unwrap_or_else(|| current.appearance.clone()),
        })
    }

    /// Parse the `"wifi": { "ssid": ..., "psk": ..., "country": ... }` block.
    fn parse_wifi(&mut self) -> Result<WifiConfig, ConfigError> {
        self.expect_char('{')?;
        let mut ssid: Option<String> = None;
        let mut psk: Option<String> = None;
        let mut country: Option<String> = None;
        loop {
            self.skip_ws();
            if self.try_consume_char('}') {
                break;
            }
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect_char(':')?;
            self.skip_ws();
            let value = self.parse_string()?;
            match key.as_str() {
                "ssid" => {
                    if ssid.is_some() {
                        return Err(bare_err("duplicate wifi field", "ssid"));
                    }
                    ssid = Some(value);
                }
                "psk" => {
                    if psk.is_some() {
                        return Err(bare_err("duplicate wifi field", "psk"));
                    }
                    psk = Some(value);
                }
                "country" => {
                    if country.is_some() {
                        return Err(bare_err("duplicate wifi field", "country"));
                    }
                    country = Some(value);
                }
                other => return Err(bare_err("unknown wifi field", other)),
            }
            self.skip_ws();
            if !self.try_consume_char(',') && !self.peek_eq('}') {
                return Err(bare_err("expected ',' or '}' in wifi", ""));
            }
        }
        let psk = psk.ok_or_else(|| bare_err("missing wifi.psk", ""))?;
        // Note: a literal `"***"` here is *not* an error — it's the
        // "preserve current PSK" sentinel. The HTTP handler merges
        // it against the current snapshot via
        // [`merge_settings_with_current`] before writing back.
        Ok(WifiConfig {
            ssid: ssid.ok_or_else(|| bare_err("missing wifi.ssid", ""))?,
            psk,
            country: country.ok_or_else(|| bare_err("missing wifi.country", ""))?,
        })
    }

    /// Parse the `"mdns": { "hostname": ... }` block.
    fn parse_mdns(&mut self) -> Result<MdnsConfig, ConfigError> {
        self.expect_char('{')?;
        let mut hostname: Option<String> = None;
        loop {
            self.skip_ws();
            if self.try_consume_char('}') {
                break;
            }
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect_char(':')?;
            self.skip_ws();
            let value = self.parse_string()?;
            match key.as_str() {
                "hostname" => {
                    if hostname.is_some() {
                        return Err(bare_err("duplicate mdns field", "hostname"));
                    }
                    hostname = Some(value);
                }
                other => return Err(bare_err("unknown mdns field", other)),
            }
            self.skip_ws();
            if !self.try_consume_char(',') && !self.peek_eq('}') {
                return Err(bare_err("expected ',' or '}' in mdns", ""));
            }
        }
        Ok(MdnsConfig {
            hostname: hostname.ok_or_else(|| bare_err("missing mdns.hostname", ""))?,
        })
    }

    /// Parse the `"time": { "tz": ..., "sntp_servers": [...] }` block.
    fn parse_time(&mut self) -> Result<TimeConfig, ConfigError> {
        self.expect_char('{')?;
        let mut tz: Option<String> = None;
        let mut sntp_servers: Option<Vec<String>> = None;
        loop {
            self.skip_ws();
            if self.try_consume_char('}') {
                break;
            }
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect_char(':')?;
            self.skip_ws();
            match key.as_str() {
                "tz" => {
                    if tz.is_some() {
                        return Err(bare_err("duplicate time field", "tz"));
                    }
                    tz = Some(self.parse_string()?);
                }
                "sntp_servers" => {
                    if sntp_servers.is_some() {
                        return Err(bare_err("duplicate time field", "sntp_servers"));
                    }
                    sntp_servers = Some(self.parse_string_list()?);
                }
                other => return Err(bare_err("unknown time field", other)),
            }
            self.skip_ws();
            if !self.try_consume_char(',') && !self.peek_eq('}') {
                return Err(bare_err("expected ',' or '}' in time", ""));
            }
        }
        Ok(TimeConfig {
            tz: tz.ok_or_else(|| bare_err("missing time.tz", ""))?,
            sntp_servers: sntp_servers.ok_or_else(|| bare_err("missing time.sntp_servers", ""))?,
        })
    }

    /// Parse the `"auth": { "token": ... }` block.
    fn parse_auth(&mut self) -> Result<AuthConfig, ConfigError> {
        self.expect_char('{')?;
        let mut token: Option<String> = None;
        loop {
            self.skip_ws();
            if self.try_consume_char('}') {
                break;
            }
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect_char(':')?;
            self.skip_ws();
            let value = self.parse_string()?;
            match key.as_str() {
                "token" => {
                    if token.is_some() {
                        return Err(bare_err("duplicate auth field", "token"));
                    }
                    token = Some(value);
                }
                other => return Err(bare_err("unknown auth field", other)),
            }
            self.skip_ws();
            if !self.try_consume_char(',') && !self.peek_eq('}') {
                return Err(bare_err("expected ',' or '}' in auth", ""));
            }
        }
        let token = token.unwrap_or_default();
        // `"***"` is the "preserve current token" sentinel; the
        // HTTP handler merges via [`merge_settings_with_current`]
        // before persisting.
        Ok(AuthConfig { token })
    }

    /// Parse the `"audio": { "volume_pct": <int>, "muted": <bool> }` block.
    /// Both fields are optional on the wire for forward-compat — a
    /// body that omits one keeps the default. The validator catches
    /// out-of-range `volume_pct` after parse with
    /// `ConfigError::InvalidVolumePct`.
    fn parse_audio(&mut self) -> Result<AudioConfig, ConfigError> {
        self.expect_char('{')?;
        let mut volume_pct: Option<u8> = None;
        let mut muted: Option<bool> = None;
        loop {
            self.skip_ws();
            if self.try_consume_char('}') {
                break;
            }
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect_char(':')?;
            self.skip_ws();
            match key.as_str() {
                "volume_pct" => {
                    if volume_pct.is_some() {
                        return Err(bare_err("duplicate audio field", "volume_pct"));
                    }
                    volume_pct = Some(self.parse_u8()?);
                }
                "muted" => {
                    if muted.is_some() {
                        return Err(bare_err("duplicate audio field", "muted"));
                    }
                    muted = Some(self.parse_bool()?);
                }
                other => return Err(bare_err("unknown audio field", other)),
            }
            self.skip_ws();
            if !self.try_consume_char(',') && !self.peek_eq('}') {
                return Err(bare_err("expected ',' or '}' in audio", ""));
            }
        }
        let defaults = AudioConfig::default();
        Ok(AudioConfig {
            volume_pct: volume_pct.unwrap_or(defaults.volume_pct),
            muted: muted.unwrap_or(defaults.muted),
        })
    }

    /// Parse the `"tracker": { ... }` block. All five fields are
    /// optional on the wire; missing fields fall back to
    /// [`TrackerSettings::DEFAULT`]. Range validation lives in the
    /// `validate` pass after parse so out-of-range values surface
    /// with the exact offending number via `ConfigError::Invalid…`.
    fn parse_tracker(&mut self) -> Result<TrackerSettings, ConfigError> {
        self.expect_char('{')?;
        // See `bare::parse_tracker` for the local-naming rationale.
        let mut pan_fov: Option<f32> = None;
        let mut tilt_fov: Option<f32> = None;
        let mut alpha: Option<f32> = None;
        let mut flip_x: Option<bool> = None;
        let mut flip_y: Option<bool> = None;
        loop {
            self.skip_ws();
            if self.try_consume_char('}') {
                break;
            }
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect_char(':')?;
            self.skip_ws();
            match key.as_str() {
                "fov_h_deg" => {
                    if pan_fov.is_some() {
                        return Err(bare_err("duplicate tracker field", "fov_h_deg"));
                    }
                    pan_fov = Some(self.parse_f32()?);
                }
                "fov_v_deg" => {
                    if tilt_fov.is_some() {
                        return Err(bare_err("duplicate tracker field", "fov_v_deg"));
                    }
                    tilt_fov = Some(self.parse_f32()?);
                }
                "target_smoothing_alpha" => {
                    if alpha.is_some() {
                        return Err(bare_err(
                            "duplicate tracker field",
                            "target_smoothing_alpha",
                        ));
                    }
                    alpha = Some(self.parse_f32()?);
                }
                "flip_x" => {
                    if flip_x.is_some() {
                        return Err(bare_err("duplicate tracker field", "flip_x"));
                    }
                    flip_x = Some(self.parse_bool()?);
                }
                "flip_y" => {
                    if flip_y.is_some() {
                        return Err(bare_err("duplicate tracker field", "flip_y"));
                    }
                    flip_y = Some(self.parse_bool()?);
                }
                other => return Err(bare_err("unknown tracker field", other)),
            }
            self.skip_ws();
            if !self.try_consume_char(',') && !self.peek_eq('}') {
                return Err(bare_err("expected ',' or '}' in tracker", ""));
            }
        }
        let defaults = TrackerSettings::DEFAULT;
        Ok(TrackerSettings {
            fov_h_deg: pan_fov.unwrap_or(defaults.fov_h_deg),
            fov_v_deg: tilt_fov.unwrap_or(defaults.fov_v_deg),
            target_smoothing_alpha: alpha.unwrap_or(defaults.target_smoothing_alpha),
            flip_x: flip_x.unwrap_or(defaults.flip_x),
            flip_y: flip_y.unwrap_or(defaults.flip_y),
        })
    }

    /// Parse the `"head": { ... }` block. Both fields are optional on
    /// the wire; missing fields fall back to [`HeadTrim::DEFAULT`].
    /// Range validation lives in the `validate` pass after parse.
    fn parse_head(&mut self) -> Result<HeadTrim, ConfigError> {
        self.expect_char('{')?;
        let mut pan_trim: Option<f32> = None;
        let mut tilt_trim: Option<f32> = None;
        loop {
            self.skip_ws();
            if self.try_consume_char('}') {
                break;
            }
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect_char(':')?;
            self.skip_ws();
            match key.as_str() {
                "pan_trim_deg" => {
                    if pan_trim.is_some() {
                        return Err(bare_err("duplicate head field", "pan_trim_deg"));
                    }
                    pan_trim = Some(self.parse_f32()?);
                }
                "tilt_trim_deg" => {
                    if tilt_trim.is_some() {
                        return Err(bare_err("duplicate head field", "tilt_trim_deg"));
                    }
                    tilt_trim = Some(self.parse_f32()?);
                }
                other => return Err(bare_err("unknown head field", other)),
            }
            self.skip_ws();
            if !self.try_consume_char(',') && !self.peek_eq('}') {
                return Err(bare_err("expected ',' or '}' in head", ""));
            }
        }
        let defaults = HeadTrim::DEFAULT;
        Ok(HeadTrim {
            pan_trim_deg: pan_trim.unwrap_or(defaults.pan_trim_deg),
            tilt_trim_deg: tilt_trim.unwrap_or(defaults.tilt_trim_deg),
        })
    }

    /// Parse the optional `"esp_now": { ... }` block.
    fn parse_esp_now(&mut self) -> Result<EspNowConfig, ConfigError> {
        self.expect_char('{')?;
        let mut enabled: Option<bool> = None;
        let mut pmk_hex: Option<String> = None;
        let mut peer_mac: Option<String> = None;
        let mut lmk_hex: Option<String> = None;
        let mut channel: Option<Option<u8>> = None;
        let mut tx_rate_hz: Option<u8> = None;
        loop {
            self.skip_ws();
            if self.try_consume_char('}') {
                break;
            }
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect_char(':')?;
            self.skip_ws();
            match key.as_str() {
                "enabled" => {
                    if enabled.is_some() {
                        return Err(bare_err("duplicate esp_now field", "enabled"));
                    }
                    enabled = Some(self.parse_bool()?);
                }
                "pmk_hex" => {
                    if pmk_hex.is_some() {
                        return Err(bare_err("duplicate esp_now field", "pmk_hex"));
                    }
                    pmk_hex = Some(self.parse_string()?);
                }
                "peer_mac" => {
                    if peer_mac.is_some() {
                        return Err(bare_err("duplicate esp_now field", "peer_mac"));
                    }
                    peer_mac = Some(self.parse_string()?);
                }
                "lmk_hex" => {
                    if lmk_hex.is_some() {
                        return Err(bare_err("duplicate esp_now field", "lmk_hex"));
                    }
                    lmk_hex = Some(self.parse_string()?);
                }
                "channel" => {
                    if channel.is_some() {
                        return Err(bare_err("duplicate esp_now field", "channel"));
                    }
                    channel = Some(self.parse_optional_u8()?);
                }
                "tx_rate_hz" => {
                    if tx_rate_hz.is_some() {
                        return Err(bare_err("duplicate esp_now field", "tx_rate_hz"));
                    }
                    tx_rate_hz = Some(self.parse_u8()?);
                }
                other => return Err(bare_err("unknown esp_now field", other)),
            }
            self.skip_ws();
            if !self.try_consume_char(',') && !self.peek_eq('}') {
                return Err(bare_err("expected ',' or '}' in esp_now", ""));
            }
        }
        let defaults = EspNowConfig::DEFAULT;
        Ok(EspNowConfig {
            enabled: enabled.unwrap_or(defaults.enabled),
            pmk_hex: pmk_hex.unwrap_or(defaults.pmk_hex),
            peer_mac: peer_mac.unwrap_or(defaults.peer_mac),
            lmk_hex: lmk_hex.unwrap_or(defaults.lmk_hex),
            channel: channel.unwrap_or(defaults.channel),
            tx_rate_hz: tx_rate_hz.unwrap_or(defaults.tx_rate_hz),
        })
    }

    /// Parse the optional `"behavior"` object. All fields default
    /// to `false` if absent so a JSON body that pre-dates a flag's
    /// introduction round-trips cleanly.
    #[allow(clippy::too_many_lines)] // one match arm per flag; splitting helpers wouldn't read clearer
    fn parse_behavior(&mut self) -> Result<BehaviorConfig, ConfigError> {
        self.expect_char('{')?;
        let mut soliloquy_enabled: Option<bool> = None;
        let mut hourly_chime_enabled: Option<bool> = None;
        let mut battery_icon_enabled: Option<bool> = None;
        let mut toast_overlay_enabled: Option<bool> = None;
        let mut auto_torque_release_ms: Option<u32> = None;
        let mut audio_debug_udp_target: Option<String> = None;
        let mut agent_sidecar_url: Option<String> = None;
        let mut agent_sidecar_token: Option<String> = None;
        let mut follower_leader_hostname: Option<String> = None;
        let mut wake_word_enabled: Option<bool> = None;
        let mut wake_word_threshold: Option<i8> = None;
        let mut wake_word_arena_kib: Option<u32> = None;
        let mut persona_name: Option<String> = None;
        let mut voicevox_url: Option<String> = None;
        let mut voicevox_speaker_id: Option<u16> = None;
        loop {
            self.skip_ws();
            if self.try_consume_char('}') {
                break;
            }
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect_char(':')?;
            self.skip_ws();
            match key.as_str() {
                "soliloquy_enabled" => {
                    if soliloquy_enabled.is_some() {
                        return Err(bare_err("duplicate behavior field", "soliloquy_enabled"));
                    }
                    soliloquy_enabled = Some(self.parse_bool()?);
                }
                "hourly_chime_enabled" => {
                    if hourly_chime_enabled.is_some() {
                        return Err(bare_err("duplicate behavior field", "hourly_chime_enabled"));
                    }
                    hourly_chime_enabled = Some(self.parse_bool()?);
                }
                "battery_icon_enabled" => {
                    if battery_icon_enabled.is_some() {
                        return Err(bare_err("duplicate behavior field", "battery_icon_enabled"));
                    }
                    battery_icon_enabled = Some(self.parse_bool()?);
                }
                "toast_overlay_enabled" => {
                    if toast_overlay_enabled.is_some() {
                        return Err(bare_err(
                            "duplicate behavior field",
                            "toast_overlay_enabled",
                        ));
                    }
                    toast_overlay_enabled = Some(self.parse_bool()?);
                }
                "auto_torque_release_ms" => {
                    if auto_torque_release_ms.is_some() {
                        return Err(bare_err(
                            "duplicate behavior field",
                            "auto_torque_release_ms",
                        ));
                    }
                    auto_torque_release_ms = Some(self.parse_u32()?);
                }
                "audio_debug_udp_target" => {
                    if audio_debug_udp_target.is_some() {
                        return Err(bare_err(
                            "duplicate behavior field",
                            "audio_debug_udp_target",
                        ));
                    }
                    audio_debug_udp_target = Some(self.parse_string()?);
                }
                "agent_sidecar_url" => {
                    if agent_sidecar_url.is_some() {
                        return Err(bare_err("duplicate behavior field", "agent_sidecar_url"));
                    }
                    agent_sidecar_url = Some(self.parse_string()?);
                }
                "agent_sidecar_token" => {
                    if agent_sidecar_token.is_some() {
                        return Err(bare_err("duplicate behavior field", "agent_sidecar_token"));
                    }
                    agent_sidecar_token = Some(self.parse_string()?);
                }
                "follower_leader_hostname" => {
                    if follower_leader_hostname.is_some() {
                        return Err(bare_err(
                            "duplicate behavior field",
                            "follower_leader_hostname",
                        ));
                    }
                    follower_leader_hostname = Some(self.parse_string()?);
                }
                "wake_word_enabled" => {
                    if wake_word_enabled.is_some() {
                        return Err(bare_err("duplicate behavior field", "wake_word_enabled"));
                    }
                    wake_word_enabled = Some(self.parse_bool()?);
                }
                "wake_word_threshold" => {
                    if wake_word_threshold.is_some() {
                        return Err(bare_err("duplicate behavior field", "wake_word_threshold"));
                    }
                    wake_word_threshold = Some(self.parse_i8()?);
                }
                "wake_word_arena_kib" => {
                    if wake_word_arena_kib.is_some() {
                        return Err(bare_err("duplicate behavior field", "wake_word_arena_kib"));
                    }
                    wake_word_arena_kib = Some(self.parse_u32()?);
                }
                "persona_name" => {
                    if persona_name.is_some() {
                        return Err(bare_err("duplicate behavior field", "persona_name"));
                    }
                    persona_name = Some(self.parse_string()?);
                }
                "voicevox_url" => {
                    if voicevox_url.is_some() {
                        return Err(bare_err("duplicate behavior field", "voicevox_url"));
                    }
                    voicevox_url = Some(self.parse_string()?);
                }
                "voicevox_speaker_id" => {
                    if voicevox_speaker_id.is_some() {
                        return Err(bare_err("duplicate behavior field", "voicevox_speaker_id"));
                    }
                    voicevox_speaker_id = Some(self.parse_u16()?);
                }
                other => return Err(bare_err("unknown behavior field", other)),
            }
            self.skip_ws();
            if !self.try_consume_char(',') && !self.peek_eq('}') {
                return Err(bare_err("expected ',' or '}' in behavior", ""));
            }
        }
        Ok(BehaviorConfig {
            soliloquy_enabled: soliloquy_enabled.unwrap_or(false),
            hourly_chime_enabled: hourly_chime_enabled.unwrap_or(false),
            battery_icon_enabled: battery_icon_enabled.unwrap_or(false),
            toast_overlay_enabled: toast_overlay_enabled.unwrap_or(false),
            auto_torque_release_ms: auto_torque_release_ms.unwrap_or(0),
            audio_debug_udp_target: audio_debug_udp_target.unwrap_or_default(),
            agent_sidecar_url: agent_sidecar_url.unwrap_or_default(),
            agent_sidecar_token: agent_sidecar_token.unwrap_or_default(),
            follower_leader_hostname: follower_leader_hostname.unwrap_or_default(),
            wake_word_enabled: wake_word_enabled.unwrap_or(false),
            wake_word_threshold: wake_word_threshold.unwrap_or(100),
            wake_word_arena_kib: wake_word_arena_kib.unwrap_or(64),
            persona_name: persona_name.unwrap_or_default(),
            voicevox_url: voicevox_url.unwrap_or_default(),
            voicevox_speaker_id: voicevox_speaker_id.unwrap_or(1),
        })
    }

    /// Parse the optional `"appearance"` object. Both fields default
    /// to the empty "not pinned" string so a body that pre-dates the
    /// block round-trips cleanly.
    fn parse_appearance(&mut self) -> Result<AppearanceConfig, ConfigError> {
        self.expect_char('{')?;
        let mut palette: Option<String> = None;
        let mut face_geometry: Option<String> = None;
        loop {
            self.skip_ws();
            if self.try_consume_char('}') {
                break;
            }
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect_char(':')?;
            self.skip_ws();
            let value = self.parse_string()?;
            match key.as_str() {
                "palette" => {
                    if palette.is_some() {
                        return Err(bare_err("duplicate appearance field", "palette"));
                    }
                    palette = Some(value);
                }
                "face_geometry" => {
                    if face_geometry.is_some() {
                        return Err(bare_err("duplicate appearance field", "face_geometry"));
                    }
                    face_geometry = Some(value);
                }
                other => return Err(bare_err("unknown appearance field", other)),
            }
            self.skip_ws();
            if !self.try_consume_char(',') && !self.peek_eq('}') {
                return Err(bare_err("expected ',' or '}' in appearance", ""));
            }
        }
        Ok(AppearanceConfig {
            palette: palette.unwrap_or_default(),
            face_geometry: face_geometry.unwrap_or_default(),
        })
    }

    /// Parse `null` or a decimal `u8`. The JSON wire form for an
    /// `Option<u8>` — null = `None`, integer = `Some(n)`. Used for
    /// `esp_now.channel`.
    fn parse_optional_u8(&mut self) -> Result<Option<u8>, ConfigError> {
        if self.input.starts_with("null") {
            self.advance("null".len());
            return Ok(None);
        }
        Ok(Some(self.parse_u8()?))
    }

    /// Parse a JSON number into `f32`. Delegates to
    /// [`crate::bare::scan_f32`] so the RON and JSON parsers consume
    /// the identical grammar (and so a leading `+` is rejected
    /// uniformly — RFC 8259 §6 disallows it, and the RON path also
    /// has no use for it).
    fn parse_f32(&mut self) -> Result<f32, ConfigError> {
        crate::bare::scan_f32(&mut self.input)
    }

    /// Parse a contiguous run of decimal digits as `u8`. Out-of-range
    /// (>100) values pass parse but trip
    /// `ConfigError::InvalidVolumePct` in `validate` so the operator
    /// gets the exact offending value back.
    fn parse_u8(&mut self) -> Result<u8, ConfigError> {
        let bytes = self.input.as_bytes();
        let mut end = 0;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if end == 0 {
            return Err(bare_err("expected unsigned integer", ""));
        }
        let (digits, rest) = self.input.split_at(end);
        let parsed: u16 = digits
            .parse()
            .map_err(|_| bare_err("not a u8 literal", digits))?;
        if parsed > u16::from(u8::MAX) {
            return Err(bare_err("u8 literal out of range", digits));
        }
        self.input = rest;
        #[allow(clippy::cast_possible_truncation)]
        Ok(parsed as u8)
    }

    /// Parse a signed decimal literal as an `i8`. Used for
    /// `behavior.wake_word_threshold`. Accepts an optional leading
    /// `-`; out-of-range values land on `BareParse`.
    fn parse_i8(&mut self) -> Result<i8, ConfigError> {
        let negative = self.try_consume_char('-');
        let bytes = self.input.as_bytes();
        let mut end = 0;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if end == 0 {
            return Err(bare_err("expected signed integer", ""));
        }
        let (digits, rest) = self.input.split_at(end);
        let magnitude: i16 = digits
            .parse()
            .map_err(|_| bare_err("i8 literal out of range", digits))?;
        let signed = if negative { -magnitude } else { magnitude };
        if !(i16::from(i8::MIN)..=i16::from(i8::MAX)).contains(&signed) {
            return Err(bare_err("i8 literal out of range", digits));
        }
        self.input = rest;
        #[allow(clippy::cast_possible_truncation)]
        Ok(signed as i8)
    }

    /// Parse a contiguous run of decimal digits as `u32`. Used for
    /// `behavior.auto_torque_release_ms`. Digits past `u32::MAX` land
    /// on `BareParse`.
    fn parse_u32(&mut self) -> Result<u32, ConfigError> {
        let bytes = self.input.as_bytes();
        let mut end = 0;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if end == 0 {
            return Err(bare_err("expected unsigned integer", ""));
        }
        let (digits, rest) = self.input.split_at(end);
        let parsed: u32 = digits
            .parse()
            .map_err(|_| bare_err("not a u32 literal", digits))?;
        self.input = rest;
        Ok(parsed)
    }

    /// Parse a contiguous run of decimal digits as `u16`. Used for
    /// `behavior.voicevox_speaker_id`. Digits past `u16::MAX` land on
    /// `BareParse`.
    fn parse_u16(&mut self) -> Result<u16, ConfigError> {
        let bytes = self.input.as_bytes();
        let mut end = 0;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if end == 0 {
            return Err(bare_err("expected unsigned integer", ""));
        }
        let (digits, rest) = self.input.split_at(end);
        let parsed: u16 = digits
            .parse()
            .map_err(|_| bare_err("u16 literal out of range", digits))?;
        self.input = rest;
        Ok(parsed)
    }

    /// Parse a bare JSON `true` / `false` literal.
    fn parse_bool(&mut self) -> Result<bool, ConfigError> {
        if self.input.starts_with("true") {
            self.advance("true".len());
            Ok(true)
        } else if self.input.starts_with("false") {
            self.advance("false".len());
            Ok(false)
        } else {
            Err(bare_err("expected boolean literal", ""))
        }
    }

    /// Parse `[ "...", "...", ... ]` into a `Vec<String>`.
    fn parse_string_list(&mut self) -> Result<Vec<String>, ConfigError> {
        self.expect_char('[')?;
        let mut out: Vec<String> = Vec::new();
        loop {
            self.skip_ws();
            if self.try_consume_char(']') {
                break;
            }
            let s = self.parse_string()?;
            out.push(s);
            self.skip_ws();
            if !self.try_consume_char(',') && !self.peek_eq(']') {
                return Err(bare_err("expected ',' or ']' in list", ""));
            }
        }
        Ok(out)
    }

    /// Parse a `"..."` string literal with `\\`, `\"`, `\n`, `\t`,
    /// `\r` escapes.
    fn parse_string(&mut self) -> Result<String, ConfigError> {
        self.expect_char('"')?;
        let mut out = String::new();
        loop {
            let Some(ch) = self.peek_char() else {
                return Err(bare_err("unterminated string literal", ""));
            };
            if ch == '"' {
                self.advance(1);
                return Ok(out);
            }
            if ch == '\\' {
                self.advance(1);
                let Some(esc) = self.peek_char() else {
                    return Err(bare_err("dangling backslash", ""));
                };
                match esc {
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    other => return Err(bare_err("unsupported escape", &other.to_string())),
                }
                self.advance(esc.len_utf8());
            } else {
                out.push(ch);
                self.advance(ch.len_utf8());
            }
        }
    }

    /// Peek the first byte (interpreted as a `char`) without
    /// advancing.
    fn peek_char(&self) -> Option<char> {
        self.input.chars().next()
    }

    /// Drop `n` bytes from the front of [`Self::input`].
    const fn advance(&mut self, n: usize) {
        self.input = self.input.split_at(n).1;
    }

    /// Skip ASCII whitespace.
    const fn skip_ws(&mut self) {
        let bytes = self.input.as_bytes();
        let mut i = 0;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        self.advance(i);
    }

    /// Require the next char to equal `expected`; advance past it
    /// on success.
    fn expect_char(&mut self, expected: char) -> Result<(), ConfigError> {
        if self.try_consume_char(expected) {
            Ok(())
        } else {
            Err(bare_err("expected char", &expected.to_string()))
        }
    }

    /// Consume the next char if it equals `c`. Returns whether it
    /// did.
    fn try_consume_char(&mut self, c: char) -> bool {
        if self.peek_eq(c) {
            self.advance(c.len_utf8());
            true
        } else {
            false
        }
    }

    /// Whether the next char equals `c`.
    fn peek_eq(&self, c: char) -> bool {
        self.peek_char() == Some(c)
    }
}

/// Build a `BareParse` error. Format mirrors [`crate::bare::bare_err`]
/// so error strings stay homogeneous across the two parsers.
fn bare_err(reason: &str, detail: &str) -> ConfigError {
    let mut s = String::with_capacity(reason.len() + detail.len() + 4);
    s.push_str(reason);
    if !detail.is_empty() {
        s.push_str(": ");
        s.push_str(detail);
    }
    ConfigError::BareParse(s)
}

#[cfg(test)]
#[allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test-only: match-with-panic for variant extraction"
)]
mod tests {
    use super::*;

    fn full_config() -> Config {
        Config {
            wifi: WifiConfig {
                ssid: "myssid".to_string(),
                psk: "secret".to_string(),
                country: "US".to_string(),
            },
            mdns: MdnsConfig {
                hostname: "stackchan".to_string(),
            },
            time: TimeConfig {
                tz: "UTC".to_string(),
                sntp_servers: vec!["pool.ntp.org".to_string(), "time.google.com".to_string()],
            },
            auth: AuthConfig {
                token: "shared-secret".to_string(),
            },
            audio: AudioConfig {
                volume_pct: 33,
                muted: true,
            },
            tracker: TrackerSettings {
                fov_h_deg: 60.0,
                fov_v_deg: 45.0,
                target_smoothing_alpha: 0.4,
                flip_x: true,
                flip_y: false,
            },
            esp_now: EspNowConfig {
                enabled: true,
                pmk_hex: "0123456789abcdef0123456789abcdef".to_string(),
                peer_mac: "aa:bb:cc:dd:ee:ff".to_string(),
                lmk_hex: "fedcba9876543210fedcba9876543210".to_string(),
                channel: Some(6),
                tx_rate_hz: 5,
            },
            behavior: BehaviorConfig {
                soliloquy_enabled: true,
                hourly_chime_enabled: false,
                battery_icon_enabled: true,
                toast_overlay_enabled: true,
                auto_torque_release_ms: 30_000,
                audio_debug_udp_target: "192.168.1.42:5005".to_string(),
                agent_sidecar_url: "http://192.168.1.42:8080/v1/listen".to_string(),
                agent_sidecar_token: "sk-sidecar-secret-1234".to_string(),
                follower_leader_hostname: "kitchen-cat".to_string(),
                wake_word_enabled: true,
                wake_word_threshold: 95,
                wake_word_arena_kib: 96,
                persona_name: "desk-buddy".to_string(),
                voicevox_url: "http://192.168.1.50:50021".to_string(),
                voicevox_speaker_id: 3,
            },
            head: HeadTrim {
                pan_trim_deg: -1.5,
                tilt_trim_deg: 47.5,
            },
            appearance: AppearanceConfig {
                palette: "cute".to_string(),
                face_geometry: "chibi".to_string(),
            },
        }
    }

    #[test]
    fn round_trips_through_render_then_parse() {
        let original = full_config();
        let rendered = render_settings_json(&original, false).unwrap();
        let parsed = parse_settings_json(&rendered).unwrap();
        assert_eq!(parsed, original);
    }

    #[test]
    fn render_redacts_psk_when_requested() {
        let original = full_config();
        let rendered = render_settings_json(&original, true).unwrap();
        assert!(
            rendered.contains("\"psk\":\"***\""),
            "expected redacted psk in: {rendered}"
        );
        assert!(
            !rendered.contains("secret"),
            "psk leaked through redaction: {rendered}"
        );
    }

    #[test]
    fn parses_minimal_pretty_input() {
        let input = r#"{
            "wifi":   { "ssid": "home", "psk": "p", "country": "US" },
            "mdns":   { "hostname": "stackchan" },
            "time":   { "tz": "UTC", "sntp_servers": ["pool.ntp.org"] }
        }"#;
        let parsed = parse_settings_json(input).unwrap();
        assert_eq!(parsed.wifi.ssid, "home");
        assert_eq!(parsed.time.sntp_servers, vec!["pool.ntp.org".to_string()]);
    }

    #[test]
    fn rejects_unknown_top_level_key() {
        let mut original = render_settings_json(&full_config(), false).unwrap();
        // Inject an unknown key by replacing the closing brace with one.
        original.pop(); // remove trailing }
        original.push_str(",\"extra\":\"junk\"}");
        let err = parse_settings_json(&original).unwrap_err();
        assert!(matches!(err, ConfigError::BareParse(_)), "got {err:?}");
    }

    #[test]
    fn rejects_missing_required_block() {
        let input = r#"{"wifi":{"ssid":"a","psk":"b","country":"US"},"mdns":{"hostname":"x"}}"#;
        let err = parse_settings_json(input).unwrap_err();
        assert!(matches!(err, ConfigError::BareParse(_)), "got {err:?}");
    }

    #[test]
    fn rejects_missing_wifi_field() {
        let input = r#"{"wifi":{"ssid":"a","country":"US"},"mdns":{"hostname":"x"},"time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]}}"#;
        let err = parse_settings_json(input).unwrap_err();
        assert!(matches!(err, ConfigError::BareParse(_)), "got {err:?}");
    }

    #[test]
    fn rejects_trailing_garbage_after_object() {
        let mut input = render_settings_json(&full_config(), false).unwrap();
        input.push_str(" extra");
        let err = parse_settings_json(&input).unwrap_err();
        assert!(matches!(err, ConfigError::BareParse(_)), "got {err:?}");
    }

    #[test]
    fn surfaces_validation_errors() {
        // Empty SNTP server list — schema-shape valid, validation rejects.
        let input = r#"{"wifi":{"ssid":"a","psk":"b","country":"US"},"mdns":{"hostname":"x"},"time":{"tz":"UTC","sntp_servers":[]}}"#;
        let err = parse_settings_json(input).unwrap_err();
        assert!(
            matches!(err, ConfigError::NoSntpServers),
            "expected NoSntpServers, got {err:?}"
        );
    }

    #[test]
    fn render_redacts_token_when_requested() {
        let original = full_config();
        let rendered = render_settings_json(&original, true).unwrap();
        assert!(
            rendered.contains("\"token\":\"***\""),
            "expected redacted token in: {rendered}"
        );
        assert!(
            !rendered.contains("shared-secret"),
            "token leaked through redaction: {rendered}"
        );
    }

    #[test]
    fn render_does_not_redact_empty_token() {
        // An empty token is meaningful (= auth disabled); it should
        // render as `""` even when `redact_secrets = true`, because
        // `***` is the rejected sentinel and a no-auth device must
        // be able to round-trip its (empty) token through GET → PUT.
        let mut cfg = full_config();
        cfg.auth.token = String::new();
        let redacted = render_settings_json(&cfg, true).unwrap();
        assert!(
            redacted.contains("\"token\":\"\""),
            "empty token should render as empty string: {redacted}"
        );
        // Round-trip via the lossless render to confirm parser side.
        let lossless = render_settings_json(&cfg, false).unwrap();
        let parsed = parse_settings_json(&lossless).unwrap();
        assert_eq!(parsed.auth.token, "");
    }

    #[test]
    fn parser_accepts_redacted_token_for_preserve_round_trip() {
        // GET /settings emits `"token":"***"` for a configured token;
        // a dashboard form that submits unchanged should send the same
        // sentinel back, and the parser must accept it. Merge happens
        // downstream via [`merge_settings_with_current`].
        let body = r#"{
            "wifi":{"ssid":"a","psk":"realkey","country":"US"},
            "mdns":{"hostname":"x"},
            "time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]},
            "auth":{"token":"***"}
        }"#;
        let parsed = parse_settings_json(body).unwrap();
        assert_eq!(parsed.auth.token, TOKEN_REDACTED);
    }

    #[test]
    fn missing_auth_block_defaults_to_empty_token() {
        // Schema-v1 bodies (rendered before auth was added) lack the
        // `auth` field. The parser must fall back to the default empty
        // token so existing operators don't get locked out on first
        // boot of a firmware build that knows about auth.
        let input = r#"{"wifi":{"ssid":"a","psk":"b","country":"US"},"mdns":{"hostname":"x"},"time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]}}"#;
        let parsed = parse_settings_json(input).unwrap();
        assert_eq!(parsed.auth.token, "");
    }

    #[test]
    fn omitted_blocks_keep_current_values() {
        // A trimmed PUT body carrying only the required blocks must
        // not reset dialled-in state: tracker calibration, ESP-NOW
        // keys, head trim, behavior, appearance, audio, and the auth
        // token all survive from `current`.
        let current = full_config();
        let input = r#"{"wifi":{"ssid":"newnet","psk":"newkey","country":"US"},"mdns":{"hostname":"x"},"time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]}}"#;
        let parsed = parse_settings_json_with_current(input, &current).unwrap();
        assert_eq!(parsed.wifi.ssid, "newnet");
        assert_eq!(parsed.auth, current.auth);
        assert_eq!(parsed.audio, current.audio);
        assert_eq!(parsed.tracker, current.tracker);
        assert_eq!(parsed.esp_now, current.esp_now);
        assert_eq!(parsed.behavior, current.behavior);
        assert_eq!(parsed.head, current.head);
        assert_eq!(parsed.appearance, current.appearance);
    }

    #[test]
    fn present_block_replaces_current_wholesale() {
        // A block that IS in the body replaces the current one field
        // for field — omission is the only preserve mechanism at this
        // layer (secret sentinels merge downstream).
        let current = full_config();
        let input = r#"{"wifi":{"ssid":"a","psk":"b","country":"US"},"mdns":{"hostname":"x"},"time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]},"head":{"pan_trim_deg":2.0,"tilt_trim_deg":0.0}}"#;
        let parsed = parse_settings_json_with_current(input, &current).unwrap();
        assert!((parsed.head.pan_trim_deg - 2.0).abs() < f32::EPSILON);
        assert!((parsed.head.tilt_trim_deg - 0.0).abs() < f32::EPSILON);
        assert_eq!(parsed.tracker, current.tracker);
    }

    #[test]
    fn required_blocks_never_fall_back_to_current() {
        // Only the optional blocks fill from `current` — omitting
        // `wifi` is still a hard parse error even with a
        // fully-populated fallback config.
        let current = full_config();
        let input =
            r#"{"mdns":{"hostname":"x"},"time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]}}"#;
        let err = parse_settings_json_with_current(input, &current).unwrap_err();
        assert!(matches!(err, ConfigError::BareParse(_)));
    }

    #[test]
    fn parser_accepts_redacted_psk_for_preserve_round_trip() {
        // The redacted body emitted by `GET /settings` round-trips
        // through the parser; the literal sentinel value flows
        // through to the downstream merge step rather than tripping
        // a 400.
        let body = render_settings_json(&full_config(), true).unwrap();
        let parsed = parse_settings_json(&body).unwrap();
        assert_eq!(parsed.wifi.psk, PSK_REDACTED);
        assert_eq!(parsed.auth.token, TOKEN_REDACTED);
    }

    #[test]
    fn merge_substitutes_redacted_psk_with_current() {
        let current = full_config(); // psk = "secret", token = "shared-secret"
        let new = Config {
            wifi: WifiConfig {
                ssid: "newssid".to_string(),
                psk: PSK_REDACTED.to_string(),
                country: "JP".to_string(),
            },
            ..current.clone()
        };
        let merged = merge_settings_with_current(new, &current);
        assert_eq!(merged.wifi.psk, "secret", "psk preserved from current");
        assert_eq!(
            merged.wifi.ssid, "newssid",
            "non-secret fields pass through"
        );
        assert_eq!(merged.wifi.country, "JP");
    }

    #[test]
    fn merge_substitutes_redacted_token_with_current() {
        let current = full_config(); // token = "shared-secret"
        let new = Config {
            auth: AuthConfig {
                token: TOKEN_REDACTED.to_string(),
            },
            ..current.clone()
        };
        let merged = merge_settings_with_current(new, &current);
        assert_eq!(merged.auth.token, "shared-secret");
    }

    #[test]
    fn render_redacts_agent_sidecar_token_when_requested() {
        let original = full_config();
        let rendered = render_settings_json(&original, true).unwrap();
        assert!(
            rendered.contains("\"agent_sidecar_token\":\"***\""),
            "expected redacted agent_sidecar_token in: {rendered}"
        );
        assert!(
            !rendered.contains("sk-sidecar-secret-1234"),
            "agent_sidecar_token leaked through redaction: {rendered}"
        );
    }

    #[test]
    fn render_does_not_redact_empty_agent_sidecar_token() {
        let mut cfg = full_config();
        cfg.behavior.agent_sidecar_token = String::new();
        let redacted = render_settings_json(&cfg, true).unwrap();
        assert!(
            redacted.contains("\"agent_sidecar_token\":\"\""),
            "empty agent_sidecar_token should render as empty string: {redacted}"
        );
    }

    #[test]
    fn merge_substitutes_redacted_agent_sidecar_token_with_current() {
        let current = full_config();
        let new = Config {
            behavior: BehaviorConfig {
                agent_sidecar_token: SIDECAR_TOKEN_REDACTED.to_string(),
                ..current.behavior.clone()
            },
            ..current.clone()
        };
        let merged = merge_settings_with_current(new, &current);
        assert_eq!(
            merged.behavior.agent_sidecar_token,
            "sk-sidecar-secret-1234"
        );
    }

    #[test]
    fn merge_overwrites_explicit_value() {
        let current = full_config();
        let new = Config {
            wifi: WifiConfig {
                ssid: current.wifi.ssid.clone(),
                psk: "new-psk".to_string(),
                country: current.wifi.country.clone(),
            },
            auth: AuthConfig {
                token: "new-token".to_string(),
            },
            ..current.clone()
        };
        let merged = merge_settings_with_current(new, &current);
        assert_eq!(merged.wifi.psk, "new-psk");
        assert_eq!(merged.auth.token, "new-token");
    }

    #[test]
    fn merge_clears_to_empty_when_explicitly_empty() {
        // An empty-string PSK or token isn't the redaction sentinel;
        // it's a meaningful value (open AP / auth disabled) and must
        // pass through.
        let current = full_config();
        let new = Config {
            wifi: WifiConfig {
                psk: String::new(),
                ..current.wifi.clone()
            },
            auth: AuthConfig {
                token: String::new(),
            },
            ..current.clone()
        };
        let merged = merge_settings_with_current(new, &current);
        assert!(merged.wifi.psk.is_empty(), "empty PSK clears to empty");
        assert!(merged.auth.token.is_empty(), "empty token disables auth");
    }

    #[test]
    fn render_redacts_pmk_hex_when_requested() {
        let original = full_config();
        let rendered = render_settings_json(&original, true).unwrap();
        assert!(
            rendered.contains("\"pmk_hex\":\"***\""),
            "expected redacted pmk_hex in: {rendered}"
        );
        assert!(
            !rendered.contains("0123456789abcdef0123456789abcdef"),
            "pmk_hex leaked through redaction: {rendered}"
        );
    }

    #[test]
    fn render_redacts_lmk_hex_when_requested() {
        let original = full_config();
        let rendered = render_settings_json(&original, true).unwrap();
        assert!(
            rendered.contains("\"lmk_hex\":\"***\""),
            "expected redacted lmk_hex in: {rendered}"
        );
        assert!(
            !rendered.contains("fedcba9876543210fedcba9876543210"),
            "lmk_hex leaked through redaction: {rendered}"
        );
    }

    #[test]
    fn render_does_not_redact_empty_psk() {
        // An empty PSK is a meaningful value (open AP); the GET
        // /settings response has to carry it as `""` instead of the
        // sentinel so a downstream PUT can echo it back and the merge
        // step preserves "open AP" rather than substituting the
        // currently-persisted PSK.
        let mut cfg = full_config();
        cfg.wifi.psk = String::new();
        let redacted = render_settings_json(&cfg, true).unwrap();
        assert!(
            redacted.contains("\"psk\":\"\""),
            "empty psk should render as empty string, not sentinel: {redacted}"
        );
    }

    #[test]
    fn render_does_not_redact_empty_pmk_hex() {
        let mut cfg = full_config();
        cfg.esp_now.pmk_hex = String::new();
        let redacted = render_settings_json(&cfg, true).unwrap();
        assert!(
            redacted.contains("\"pmk_hex\":\"\""),
            "empty pmk_hex should render as empty string: {redacted}"
        );
    }

    #[test]
    fn render_does_not_redact_empty_lmk_hex() {
        let mut cfg = full_config();
        cfg.esp_now.lmk_hex = String::new();
        let redacted = render_settings_json(&cfg, true).unwrap();
        assert!(
            redacted.contains("\"lmk_hex\":\"\""),
            "empty lmk_hex should render as empty string: {redacted}"
        );
    }

    #[test]
    fn merge_substitutes_redacted_pmk_hex_with_current() {
        let current = full_config();
        let new = Config {
            esp_now: EspNowConfig {
                pmk_hex: ESP_NOW_KEY_REDACTED.to_string(),
                ..current.esp_now.clone()
            },
            ..current.clone()
        };
        let merged = merge_settings_with_current(new, &current);
        assert_eq!(merged.esp_now.pmk_hex, "0123456789abcdef0123456789abcdef");
    }

    #[test]
    fn merge_substitutes_redacted_lmk_hex_with_current() {
        let current = full_config();
        let new = Config {
            esp_now: EspNowConfig {
                lmk_hex: ESP_NOW_KEY_REDACTED.to_string(),
                ..current.esp_now.clone()
            },
            ..current.clone()
        };
        let merged = merge_settings_with_current(new, &current);
        assert_eq!(merged.esp_now.lmk_hex, "fedcba9876543210fedcba9876543210");
    }

    #[test]
    fn put_body_that_clears_the_lmk_but_keeps_the_pmk_is_rejected() {
        let current = full_config();
        let body = render_settings_json(&current, true)
            .unwrap()
            .replace("\"lmk_hex\":\"***\"", "\"lmk_hex\":\"\"");
        assert!(body.contains("\"pmk_hex\":\"***\""));
        let result = parse_settings_json_with_current(&body, &current);
        assert!(
            matches!(result, Err(ConfigError::InvalidEspNowKey("lmk_hex"))),
            "{result:?}"
        );
    }

    #[test]
    fn merged_config_without_a_stored_lmk_fails_the_disk_gate() {
        let mut current = full_config();
        current.esp_now.pmk_hex.clear();
        current.esp_now.lmk_hex.clear();
        let mut new = full_config();
        new.esp_now.lmk_hex = ESP_NOW_KEY_REDACTED.to_string();
        assert!(validate(&new).is_ok());

        let merged = merge_settings_with_current(new, &current);
        assert!(matches!(
            crate::config::validate_for_disk(&merged),
            Err(ConfigError::InvalidEspNowKey("lmk_hex"))
        ));
    }

    #[test]
    fn merge_overwrites_every_secret_explicitly() {
        // Every redacted field has its own branch in
        // `merge_settings_with_current`; this test pins the
        // overwrite leg of all five so a future copy-paste bug in
        // any branch surfaces immediately rather than after a real
        // operator clobbers their own secret.
        let current = full_config();
        let new = Config {
            wifi: WifiConfig {
                psk: "new-psk".to_string(),
                ..current.wifi.clone()
            },
            auth: AuthConfig {
                token: "new-token".to_string(),
            },
            esp_now: EspNowConfig {
                pmk_hex: "11111111111111111111111111111111".to_string(),
                lmk_hex: "22222222222222222222222222222222".to_string(),
                ..current.esp_now.clone()
            },
            behavior: BehaviorConfig {
                agent_sidecar_token: "new-sidecar-token".to_string(),
                ..current.behavior.clone()
            },
            ..current.clone()
        };
        let merged = merge_settings_with_current(new, &current);
        assert_eq!(merged.wifi.psk, "new-psk");
        assert_eq!(merged.auth.token, "new-token");
        assert_eq!(merged.esp_now.pmk_hex, "11111111111111111111111111111111");
        assert_eq!(merged.esp_now.lmk_hex, "22222222222222222222222222222222");
        assert_eq!(merged.behavior.agent_sidecar_token, "new-sidecar-token");
    }

    #[test]
    fn merge_clears_every_secret_when_explicitly_empty() {
        // The empty-string leg of every redacted field. An empty
        // value isn't the sentinel and must pass through — open AP,
        // disabled auth, ESP-NOW without encryption, sidecar without
        // bearer auth are all legitimate operator choices.
        let current = full_config();
        let new = Config {
            wifi: WifiConfig {
                psk: String::new(),
                ..current.wifi.clone()
            },
            auth: AuthConfig {
                token: String::new(),
            },
            esp_now: EspNowConfig {
                pmk_hex: String::new(),
                lmk_hex: String::new(),
                ..current.esp_now.clone()
            },
            behavior: BehaviorConfig {
                agent_sidecar_token: String::new(),
                ..current.behavior.clone()
            },
            ..current.clone()
        };
        let merged = merge_settings_with_current(new, &current);
        assert!(merged.wifi.psk.is_empty());
        assert!(merged.auth.token.is_empty());
        assert!(merged.esp_now.pmk_hex.is_empty());
        assert!(merged.esp_now.lmk_hex.is_empty());
        assert!(merged.behavior.agent_sidecar_token.is_empty());
    }

    #[test]
    fn redacted_render_then_parse_then_merge_preserves_every_field() {
        // The canonical GET /settings → echo PUT /settings round
        // trip. A dashboard that fetches the redacted JSON, leaves
        // every field untouched, and PUTs the same body back must
        // end up with byte-identical config — both secret fields
        // (preserved via the `***` sentinel + merge) and every other
        // field (passed through render → parse losslessly).
        let original = full_config();
        let redacted = render_settings_json(&original, true).unwrap();
        let parsed = parse_settings_json(&redacted).unwrap();
        let merged = merge_settings_with_current(parsed, &original);
        assert_eq!(merged, original, "GET → PUT round trip clobbered a field");
    }

    #[test]
    fn omitted_appearance_and_head_blocks_reset_to_default() {
        // The parser defaults any omitted top-level block to its zero
        // value and `merge_settings_with_current` takes `head` /
        // `appearance` from `new` verbatim — neither block carries a
        // redaction sentinel. A PUT body that drops these blocks
        // therefore wipes a pinned boot appearance / head trim. This
        // pins that contract so the dashboard (and any other client)
        // is forced to round-trip both blocks; the regression this
        // guards is a form that omits them.
        let current = full_config();
        let body = r#"{"wifi":{"ssid":"a","psk":"b","country":"US"},"mdns":{"hostname":"x"},"time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]}}"#;
        let parsed = parse_settings_json(body).unwrap();
        let merged = merge_settings_with_current(parsed, &current);
        assert_eq!(merged.appearance, AppearanceConfig::default());
        assert_eq!(merged.head, HeadTrim::default());
    }

    #[test]
    fn echoed_appearance_and_head_survive_merge() {
        // The dashboard's fix: a PUT body that carries the appearance
        // and head blocks read from GET /settings round-trips them
        // untouched through parse + merge, even when other fields change.
        let current = full_config();
        let rendered = render_settings_json(&current, true).unwrap();
        let mut parsed = parse_settings_json(&rendered).unwrap();
        parsed.wifi.ssid = "different".to_string();
        let merged = merge_settings_with_current(parsed, &current);
        assert_eq!(merged.appearance, current.appearance);
        assert_eq!(merged.head, current.head);
    }

    #[test]
    fn render_uses_psk_redacted_constant() {
        // Pin: the sentinel string emitted by render is the same
        // string parse rejects.
        let body = render_settings_json(&full_config(), true).unwrap();
        assert!(body.contains(&format!("\"psk\":\"{PSK_REDACTED}\"")));
    }

    #[test]
    fn rejects_duplicate_top_level_field() {
        let input = r#"{"wifi":{"ssid":"a","psk":"b","country":"US"},"wifi":{"ssid":"x","psk":"y","country":"JP"},"mdns":{"hostname":"x"},"time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]}}"#;
        let err = parse_settings_json(input).unwrap_err();
        match err {
            ConfigError::BareParse(msg) => assert!(
                msg.contains("duplicate top-level field"),
                "expected duplicate-field message, got `{msg}`"
            ),
            other => panic!("expected BareParse, got {other:?}"),
        }
    }

    #[test]
    fn rejects_duplicate_nested_field() {
        let input = r#"{"wifi":{"ssid":"a","ssid":"b","psk":"p","country":"US"},"mdns":{"hostname":"x"},"time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]}}"#;
        let err = parse_settings_json(input).unwrap_err();
        match err {
            ConfigError::BareParse(msg) => assert!(
                msg.contains("duplicate wifi field"),
                "expected duplicate-wifi-field message, got `{msg}`"
            ),
            other => panic!("expected BareParse, got {other:?}"),
        }
    }

    #[test]
    fn handles_string_escapes() {
        let input = r#"{"wifi":{"ssid":"a\tb","psk":"\\\"x","country":"US"},"mdns":{"hostname":"x"},"time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]}}"#;
        let parsed = parse_settings_json(input).unwrap();
        assert_eq!(parsed.wifi.ssid, "a\tb");
        assert_eq!(parsed.wifi.psk, "\\\"x");
    }

    #[test]
    fn maximal_payload_fits_under_http_body_cap() {
        // Pin the upper bound on `PUT /settings` payloads. Numbers
        // mirror real-world maxima:
        //   - SSID: 32 chars (IEEE 802.11 limit)
        //   - PSK: 63 chars (WPA2/3 PSK upper bound)
        //   - hostname: 63 chars (RFC-952 / firmware validator)
        //   - tz: long IANA label
        //   - sntp_servers: 4 servers, 16 chars each (typical FQDN)
        // Firmware caps the body at 1024 bytes; this test fails if a
        // schema addition pushes legitimate payloads past that cap so
        // we notice before users do.
        let config = Config {
            wifi: WifiConfig {
                ssid: "x".repeat(32),
                psk: "x".repeat(63),
                country: "US".to_string(),
            },
            mdns: MdnsConfig {
                hostname: "x".repeat(63),
            },
            time: TimeConfig {
                tz: "America/Argentina/Buenos_Aires".to_string(),
                sntp_servers: vec![
                    "time1.google.com".to_string(),
                    "time2.google.com".to_string(),
                    "time3.google.com".to_string(),
                    "time4.google.com".to_string(),
                ],
            },
            auth: AuthConfig {
                token: "x".repeat(64),
            },
            audio: AudioConfig {
                volume_pct: 100,
                muted: false,
            },
            tracker: TrackerSettings::DEFAULT,
            esp_now: EspNowConfig {
                enabled: true,
                pmk_hex: "0".repeat(32),
                peer_mac: "aa:bb:cc:dd:ee:ff".to_string(),
                lmk_hex: "f".repeat(32),
                channel: Some(11),
                tx_rate_hz: 20,
            },
            behavior: BehaviorConfig {
                soliloquy_enabled: true,
                hourly_chime_enabled: false,
                battery_icon_enabled: true,
                toast_overlay_enabled: true,
                auto_torque_release_ms: 30_000,
                audio_debug_udp_target: "192.168.1.42:5005".to_string(),
                agent_sidecar_url: "http://192.168.1.42:8080/v1/listen".to_string(),
                agent_sidecar_token: "y".repeat(96),
                follower_leader_hostname: "kitchen-cat".to_string(),
                wake_word_enabled: true,
                wake_word_threshold: -32,
                wake_word_arena_kib: 128,
                persona_name: "desk-buddy".to_string(),
                voicevox_url: "http://192.168.100.200:50021".to_string(),
                voicevox_speaker_id: u16::MAX,
            },
            head: HeadTrim {
                pan_trim_deg: 90.0,
                tilt_trim_deg: -90.0,
            },
            appearance: AppearanceConfig {
                palette: "dog".to_string(),
                face_geometry: "sleepy".to_string(),
            },
        };
        let rendered = render_settings_json(&config, false).unwrap();
        assert!(
            rendered.len() < 2048,
            "maximal payload exceeded firmware MAX_BODY_BYTES: {} bytes",
            rendered.len()
        );
        let parsed = parse_settings_json(&rendered).unwrap();
        assert_eq!(parsed, config);
    }

    #[test]
    fn missing_audio_block_defaults_to_50_unmuted() {
        let input = r#"{"wifi":{"ssid":"a","psk":"b","country":"US"},"mdns":{"hostname":"x"},"time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]}}"#;
        let parsed = parse_settings_json(input).unwrap();
        assert_eq!(parsed.audio.volume_pct, 50);
        assert!(!parsed.audio.muted);
    }

    #[test]
    fn wake_word_threshold_round_trips_negative() {
        // Confirms `parse_i8` handles the optional leading `-` and
        // that the render side emits a signed-i8 literal the parser
        // accepts. The 1.42 fixture sets `wake_word_threshold: -32`
        // (a sensitive cut-point for a calibrated model); round-trip
        // through render+parse must preserve the sign.
        let input = r#"{
            "wifi":{"ssid":"a","psk":"b","country":"US"},
            "mdns":{"hostname":"x"},
            "time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]},
            "behavior":{"wake_word_threshold":-32}
        }"#;
        let parsed = parse_settings_json(input).unwrap();
        assert_eq!(parsed.behavior.wake_word_threshold, -32);
    }

    #[test]
    fn wake_word_arena_kib_round_trips_custom_value() {
        let input = r#"{
            "wifi":{"ssid":"a","psk":"b","country":"US"},
            "mdns":{"hostname":"x"},
            "time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]},
            "behavior":{"wake_word_arena_kib":96}
        }"#;
        let parsed = parse_settings_json(input).unwrap();
        assert_eq!(parsed.behavior.wake_word_arena_kib, 96);
    }

    #[test]
    fn wake_word_arena_kib_defaults_to_64_when_absent() {
        let input = r#"{
            "wifi":{"ssid":"a","psk":"b","country":"US"},
            "mdns":{"hostname":"x"},
            "time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]}
        }"#;
        let parsed = parse_settings_json(input).unwrap();
        assert_eq!(parsed.behavior.wake_word_arena_kib, 64);
    }

    #[test]
    fn wake_word_threshold_defaults_to_100_when_absent() {
        let input = r#"{
            "wifi":{"ssid":"a","psk":"b","country":"US"},
            "mdns":{"hostname":"x"},
            "time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]}
        }"#;
        let parsed = parse_settings_json(input).unwrap();
        assert_eq!(parsed.behavior.wake_word_threshold, 100);
    }

    #[test]
    fn wake_word_threshold_rejects_out_of_range() {
        let input = r#"{
            "wifi":{"ssid":"a","psk":"b","country":"US"},
            "mdns":{"hostname":"x"},
            "time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]},
            "behavior":{"wake_word_threshold":200}
        }"#;
        let err = parse_settings_json(input).unwrap_err();
        assert!(matches!(err, ConfigError::BareParse(_)), "got {err:?}");
    }

    #[test]
    fn voicevox_fields_round_trip_custom_values() {
        let input = r#"{
            "wifi":{"ssid":"a","psk":"b","country":"US"},
            "mdns":{"hostname":"x"},
            "time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]},
            "behavior":{"voicevox_url":"http://10.0.0.5:50021","voicevox_speaker_id":8}
        }"#;
        let parsed = parse_settings_json(input).unwrap();
        assert_eq!(parsed.behavior.voicevox_url, "http://10.0.0.5:50021");
        assert_eq!(parsed.behavior.voicevox_speaker_id, 8);
    }

    #[test]
    fn voicevox_fields_default_when_absent() {
        let input = r#"{
            "wifi":{"ssid":"a","psk":"b","country":"US"},
            "mdns":{"hostname":"x"},
            "time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]}
        }"#;
        let parsed = parse_settings_json(input).unwrap();
        assert!(parsed.behavior.voicevox_url.is_empty());
        assert_eq!(parsed.behavior.voicevox_speaker_id, 1);
    }

    #[test]
    fn voicevox_speaker_id_rejects_out_of_range() {
        let input = r#"{
            "wifi":{"ssid":"a","psk":"b","country":"US"},
            "mdns":{"hostname":"x"},
            "time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]},
            "behavior":{"voicevox_speaker_id":70000}
        }"#;
        let err = parse_settings_json(input).unwrap_err();
        assert!(matches!(err, ConfigError::BareParse(_)), "got {err:?}");
    }

    #[test]
    fn parses_audio_block_with_explicit_values() {
        let input = r#"{
            "wifi":{"ssid":"a","psk":"b","country":"US"},
            "mdns":{"hostname":"x"},
            "time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]},
            "audio":{"volume_pct":75,"muted":true}
        }"#;
        let parsed = parse_settings_json(input).unwrap();
        assert_eq!(parsed.audio.volume_pct, 75);
        assert!(parsed.audio.muted);
    }

    #[test]
    fn tracker_fov_rejects_leading_plus() {
        // RFC 8259 §6 disallows a leading `+` on JSON numbers; the
        // shared `scan_f32` helper rejects it for both the RON and
        // JSON parsers. Pin: a `+62.0` lands on `BareParse`, not
        // silently sneaks through to `f32::from_str`.
        let input = r#"{
            "wifi":{"ssid":"a","psk":"b","country":"US"},
            "mdns":{"hostname":"x"},
            "time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]},
            "tracker":{"fov_h_deg":+62.0,"fov_v_deg":49.0,
                       "target_smoothing_alpha":1.0,
                       "flip_x":false,"flip_y":false}
        }"#;
        let err = parse_settings_json(input).unwrap_err();
        assert!(
            matches!(err, ConfigError::BareParse(_)),
            "expected BareParse on leading-plus, got {err:?}"
        );
    }

    #[test]
    fn audio_block_round_trips() {
        let original = full_config();
        let rendered = render_settings_json(&original, false).unwrap();
        let parsed = parse_settings_json(&rendered).unwrap();
        assert_eq!(parsed.audio, original.audio);
    }

    #[test]
    fn audio_volume_above_100_fails_validate() {
        let input = r#"{
            "wifi":{"ssid":"a","psk":"b","country":"US"},
            "mdns":{"hostname":"x"},
            "time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]},
            "audio":{"volume_pct":200,"muted":false}
        }"#;
        let err = parse_settings_json(input).unwrap_err();
        assert!(
            matches!(err, ConfigError::InvalidVolumePct(200)),
            "got {err:?}"
        );
    }

    #[test]
    fn audio_rejects_duplicate_field() {
        let input = r#"{
            "wifi":{"ssid":"a","psk":"b","country":"US"},
            "mdns":{"hostname":"x"},
            "time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]},
            "audio":{"volume_pct":50,"volume_pct":75,"muted":false}
        }"#;
        let err = parse_settings_json(input).unwrap_err();
        match err {
            ConfigError::BareParse(msg) => assert!(
                msg.contains("duplicate audio field"),
                "expected duplicate-audio-field, got `{msg}`"
            ),
            other => panic!("expected BareParse, got {other:?}"),
        }
    }

    #[test]
    fn merge_passes_audio_through_unchanged() {
        // Audio has no redaction, so merge should always take the
        // `new` value verbatim — operators who tweak hostname via PUT
        // /settings should still get their volume/mute echo correctly.
        let current = full_config(); // volume 33, muted true
        let new = Config {
            audio: AudioConfig {
                volume_pct: 80,
                muted: false,
            },
            ..current.clone()
        };
        let merged = merge_settings_with_current(new, &current);
        assert_eq!(merged.audio.volume_pct, 80);
        assert!(!merged.audio.muted);
    }

    #[test]
    fn ron_parsed_config_round_trips_to_json() {
        // Pin: the bare RON parser and the bare JSON parser produce
        // structurally identical Config values for the same logical
        // schema instance.
        let from_ron = crate::bare::parse_ron_bare(
            r#"
            (
                wifi: ( ssid: "home", psk: "p", country: "US" ),
                mdns: ( hostname: "stackchan" ),
                time: ( tz: "UTC", sntp_servers: [ "pool.ntp.org" ] ),
            )
            "#,
        )
        .unwrap();
        let json = render_settings_json(&from_ron, false).unwrap();
        let from_json = parse_settings_json(&json).unwrap();
        assert_eq!(from_ron, from_json);
    }

    // ============================================================
    // Per-block error-path coverage — duplicate / unknown / scanner
    // ============================================================

    /// Boilerplate base body: just enough of the schema to satisfy
    /// required top-level fields. `extra` must either be empty or
    /// start with `","` so that the appended field is properly
    /// separated from `"time"` (e.g. `with_base(r#","auth":{...}"#)`).
    fn with_base(extra: &str) -> String {
        format!(
            r#"{{
                "wifi":{{"ssid":"n","psk":"p","country":"US"}},
                "mdns":{{"hostname":"h"}},
                "time":{{"tz":"UTC","sntp_servers":["pool.ntp.org"]}}
                {extra}
            }}"#
        )
    }

    fn assert_bare_parse_err(input: &str) -> String {
        match parse_settings_json(input).unwrap_err() {
            ConfigError::BareParse(msg) => msg,
            other => panic!("expected BareParse, got {other:?}"),
        }
    }

    #[test]
    fn rejects_unknown_wifi_field() {
        let s = r#"{"wifi":{"ssid":"n","psk":"p","country":"US","what":"x"},"mdns":{"hostname":"h"},"time":{"tz":"UTC","sntp_servers":["a"]}}"#;
        let msg = assert_bare_parse_err(s);
        assert!(msg.contains("unknown wifi field"), "got {msg}");
    }

    #[test]
    fn rejects_unknown_mdns_field() {
        let s = r#"{"wifi":{"ssid":"n","psk":"p","country":"US"},"mdns":{"hostname":"h","what":"x"},"time":{"tz":"UTC","sntp_servers":["a"]}}"#;
        let msg = assert_bare_parse_err(s);
        assert!(msg.contains("unknown mdns field"), "got {msg}");
    }

    #[test]
    fn rejects_unknown_time_field() {
        let s = r#"{"wifi":{"ssid":"n","psk":"p","country":"US"},"mdns":{"hostname":"h"},"time":{"tz":"UTC","sntp_servers":["a"],"oops":"no"}}"#;
        let msg = assert_bare_parse_err(s);
        assert!(msg.contains("unknown time field"), "got {msg}");
    }

    #[test]
    fn rejects_unknown_auth_field() {
        let s = with_base(r#","auth":{"token":"t","oops":"no"}"#);
        let msg = assert_bare_parse_err(&s);
        assert!(msg.contains("unknown auth field"), "got {msg}");
    }

    #[test]
    fn rejects_unknown_audio_field() {
        let s = with_base(r#","audio":{"volume_pct":50,"muted":false,"oops":"no"}"#);
        let msg = assert_bare_parse_err(&s);
        assert!(msg.contains("unknown audio field"), "got {msg}");
    }

    #[test]
    fn rejects_unknown_tracker_field() {
        let s = with_base(r#","tracker":{"fov_h_deg":60.0,"oops":1}"#);
        let msg = assert_bare_parse_err(&s);
        assert!(msg.contains("unknown tracker field"), "got {msg}");
    }

    #[test]
    fn rejects_unknown_esp_now_field() {
        let s = with_base(r#","esp_now":{"enabled":false,"oops":1}"#);
        let msg = assert_bare_parse_err(&s);
        assert!(msg.contains("unknown esp_now field"), "got {msg}");
    }

    #[test]
    fn rejects_unknown_behavior_field() {
        let s = with_base(r#","behavior":{"soliloquy_enabled":false,"oops":1}"#);
        let msg = assert_bare_parse_err(&s);
        assert!(msg.contains("unknown behavior field"), "got {msg}");
    }

    // Duplicate-field rejection across every block other than wifi
    // (already covered by rejects_duplicate_nested_field above).

    #[test]
    fn rejects_duplicate_mdns_field() {
        let s = r#"{"wifi":{"ssid":"n","psk":"p","country":"US"},"mdns":{"hostname":"a","hostname":"b"},"time":{"tz":"UTC","sntp_servers":["a"]}}"#;
        let msg = assert_bare_parse_err(s);
        assert!(msg.contains("duplicate mdns field"), "got {msg}");
    }

    #[test]
    fn rejects_duplicate_time_field() {
        let s = r#"{"wifi":{"ssid":"n","psk":"p","country":"US"},"mdns":{"hostname":"h"},"time":{"tz":"UTC","tz":"PST","sntp_servers":["a"]}}"#;
        let msg = assert_bare_parse_err(s);
        assert!(msg.contains("duplicate time field"), "got {msg}");
    }

    #[test]
    fn rejects_duplicate_auth_field() {
        let s = with_base(r#","auth":{"token":"a","token":"b"}"#);
        let msg = assert_bare_parse_err(&s);
        assert!(msg.contains("duplicate auth field"), "got {msg}");
    }

    #[test]
    fn rejects_duplicate_tracker_field() {
        let s = with_base(r#","tracker":{"fov_h_deg":60.0,"fov_h_deg":80.0}"#);
        let msg = assert_bare_parse_err(&s);
        assert!(msg.contains("duplicate tracker field"), "got {msg}");
    }

    #[test]
    fn rejects_duplicate_esp_now_field() {
        let s = with_base(r#","esp_now":{"enabled":true,"enabled":false}"#);
        let msg = assert_bare_parse_err(&s);
        assert!(msg.contains("duplicate esp_now field"), "got {msg}");
    }

    #[test]
    fn rejects_duplicate_behavior_field() {
        let s = with_base(r#","behavior":{"soliloquy_enabled":true,"soliloquy_enabled":false}"#);
        let msg = assert_bare_parse_err(&s);
        assert!(msg.contains("duplicate behavior field"), "got {msg}");
    }

    #[test]
    fn rejects_unknown_head_field() {
        let s = with_base(r#","head":{"pan_trim_deg":0.0,"oops":1}"#);
        let msg = assert_bare_parse_err(&s);
        assert!(msg.contains("unknown head field"), "got {msg}");
    }

    #[test]
    fn rejects_duplicate_head_field() {
        let s = with_base(r#","head":{"pan_trim_deg":0.0,"pan_trim_deg":1.0}"#);
        let msg = assert_bare_parse_err(&s);
        assert!(msg.contains("duplicate head field"), "got {msg}");
    }

    #[test]
    fn rejects_head_trim_out_of_range() {
        for head in [
            r#"{"pan_trim_deg":0.0,"tilt_trim_deg":491.0}"#,
            r#"{"pan_trim_deg":-491.0,"tilt_trim_deg":0.0}"#,
        ] {
            let err = parse_settings_json(&with_base(&format!(r#","head":{head}"#))).unwrap_err();
            assert!(
                matches!(err, ConfigError::InvalidHeadTrim(_)),
                "got {err:?}"
            );
        }
    }

    #[test]
    fn missing_head_block_defaults_to_compile_trim() {
        let input = r#"{"wifi":{"ssid":"a","psk":"b","country":"US"},"mdns":{"hostname":"x"},"time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]}}"#;
        let parsed = parse_settings_json(input).unwrap();
        assert_eq!(parsed.head, HeadTrim::DEFAULT);
    }

    #[test]
    fn head_block_round_trips_through_render_then_parse() {
        let input = r#"{
            "wifi":{"ssid":"a","psk":"b","country":"US"},
            "mdns":{"hostname":"x"},
            "time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]},
            "head":{"pan_trim_deg":-2.5,"tilt_trim_deg":47.0}
        }"#;
        let parsed = parse_settings_json(input).unwrap();
        assert!((parsed.head.pan_trim_deg - (-2.5)).abs() < f32::EPSILON);
        assert!((parsed.head.tilt_trim_deg - 47.0).abs() < f32::EPSILON);
        let rendered = render_settings_json(&parsed, false).unwrap();
        let reparsed = parse_settings_json(&rendered).unwrap();
        assert_eq!(parsed, reparsed);
    }

    #[test]
    fn merge_preserves_head_block() {
        let current = full_config();
        let new = Config {
            head: HeadTrim {
                pan_trim_deg: 3.0,
                tilt_trim_deg: 51.0,
            },
            ..current.clone()
        };
        let merged = merge_settings_with_current(new, &current);
        assert!((merged.head.pan_trim_deg - 3.0).abs() < f32::EPSILON);
        assert!((merged.head.tilt_trim_deg - 51.0).abs() < f32::EPSILON);
    }

    // ============================================================
    // Scanner error paths exercised through the top-level parser.
    // ============================================================

    #[test]
    fn rejects_non_boolean_for_bool_field() {
        let s = with_base(r#","audio":{"volume_pct":50,"muted":"yes"}"#);
        let msg = assert_bare_parse_err(&s);
        assert!(msg.contains("expected boolean literal"), "got {msg}");
    }

    #[test]
    fn rejects_non_digit_for_unsigned_field() {
        let s = with_base(r#","audio":{"volume_pct":"oops","muted":false}"#);
        let msg = assert_bare_parse_err(&s);
        assert!(msg.contains("expected unsigned integer"), "got {msg}");
    }

    #[test]
    fn rejects_unsigned_value_out_of_u8_range() {
        let s = with_base(r#","audio":{"volume_pct":300,"muted":false}"#);
        let msg = assert_bare_parse_err(&s);
        assert!(msg.contains("u8 literal out of range"), "got {msg}");
    }

    #[test]
    fn rejects_non_digit_for_signed_field() {
        let s = with_base(r#","behavior":{"wake_word_threshold":"oops"}"#);
        let msg = assert_bare_parse_err(&s);
        assert!(msg.contains("expected signed integer"), "got {msg}");
    }

    #[test]
    fn rejects_unterminated_string() {
        // Trailing string never closes — scanner returns
        // "unterminated string literal".
        let s = "{\"wifi\":{\"ssid\":\"never closes";
        let msg = assert_bare_parse_err(s);
        assert!(msg.contains("unterminated string literal"), "got {msg}");
    }

    #[test]
    fn rejects_dangling_backslash() {
        let s = "{\"wifi\":{\"ssid\":\"oops\\";
        let msg = assert_bare_parse_err(s);
        assert!(msg.contains("dangling backslash"), "got {msg}");
    }

    #[test]
    fn rejects_unsupported_string_escape() {
        let s = r#"{"wifi":{"ssid":"bad\xescape","psk":"p","country":"US"},"mdns":{"hostname":"h"},"time":{"tz":"UTC","sntp_servers":["a"]}}"#;
        let msg = assert_bare_parse_err(s);
        assert!(msg.contains("unsupported escape"), "got {msg}");
    }

    #[test]
    fn supports_n_t_r_string_escapes() {
        let s = r#"{"wifi":{"ssid":"a\nb\tc\rd","psk":"p","country":"US"},"mdns":{"hostname":"h"},"time":{"tz":"UTC","sntp_servers":["a"]}}"#;
        let cfg = parse_settings_json(s).unwrap();
        assert_eq!(cfg.wifi.ssid, "a\nb\tc\rd");
    }

    #[test]
    fn rejects_string_list_missing_separator() {
        let s = r#"{"wifi":{"ssid":"n","psk":"p","country":"US"},"mdns":{"hostname":"h"},"time":{"tz":"UTC","sntp_servers":["a" "b"]}}"#;
        let msg = assert_bare_parse_err(s);
        assert!(msg.contains("expected ',' or ']' in list"), "got {msg}");
    }

    #[test]
    fn rejects_missing_separator_between_top_level_fields() {
        let s = r#"{"wifi":{"ssid":"n","psk":"p","country":"US"} "mdns":{"hostname":"h"},"time":{"tz":"UTC","sntp_servers":["a"]}}"#;
        let msg = assert_bare_parse_err(s);
        assert!(msg.contains("expected ',' or '}'"), "got {msg}");
    }

    // ============================================================
    // Renderer: write_string escape arms.
    // ============================================================

    #[test]
    fn renderer_emits_escapes_for_special_chars() {
        // push_field_string runs through every match arm:
        // \\, \", \n, \t, \r. Build a config whose ssid carries
        // all five, round-trip through render then re-parse, and
        // confirm the bytes survive intact.
        let mut cfg = full_config();
        cfg.wifi.ssid = "back\\slash and \"quote\"\nnewline\ttab\rreturn".to_string();
        let rendered = render_settings_json(&cfg, false).unwrap();
        // Direct byte assertion against the renderer output.
        assert!(rendered.contains(r#""ssid":"back\\slash and \"quote\"\nnewline\ttab\rreturn""#));
        let reparsed = parse_settings_json(&rendered).unwrap();
        assert_eq!(reparsed.wifi.ssid, cfg.wifi.ssid);
    }
}
