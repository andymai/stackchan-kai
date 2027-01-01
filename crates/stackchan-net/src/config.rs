//! Schema v1 of the Stack-chan RON config — `wifi`, `mdns`, `time`.
//!
//! The data types are always available (`no_std` + `alloc`, no extra
//! deps). The `serde` derives, [`parse_ron`], and [`render_ron`] are
//! gated behind the `parse` feature — host builds enable it, the
//! firmware target does not because `ron 0.10` hard-pins
//! `serde/std + base64/std` which are broken on
//! `xtensa-esp32s3-none-elf`. Firmware does its own hand-rolled
//! RON parsing (and produces these same types).

use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

#[cfg(feature = "parse")]
use serde::{Deserialize, Serialize};

use crate::error::ConfigError;

/// Top-level on-disk config.
///
/// Defaults are tuned for offline-first boot: an empty SSID is a
/// no-op at the Wi-Fi layer, hostname `"stackchan"` is the canonical
/// mDNS label, `time` points at `pool.ntp.org` so SNTP picks up
/// once Wi-Fi is configured, and `auth.token` is empty until the
/// operator sets one in `STACKCHAN.RON`.
#[derive(Debug, Default, Clone, PartialEq)]
#[cfg_attr(feature = "parse", derive(Serialize, Deserialize))]
pub struct Config {
    /// Wi-Fi station credentials and regulatory country code.
    pub wifi: WifiConfig,
    /// Local hostname advertised on `.local` via mDNS.
    pub mdns: MdnsConfig,
    /// Timezone label + SNTP server list.
    pub time: TimeConfig,
    /// HTTP control-plane authentication. See [`AuthConfig`].
    #[cfg_attr(feature = "parse", serde(default))]
    pub auth: AuthConfig,
    /// Audio output: persistent volume + mute state. Mirrored to the
    /// AW88298 amplifier on boot and on every `POST /volume` / `POST
    /// /mute` write.
    #[cfg_attr(feature = "parse", serde(default))]
    pub audio: AudioConfig,
    /// Camera-tracker tuning: lens FOV, target smoothing, and
    /// orientation flips. Applied to the firmware tracker at boot;
    /// changes via `PUT /settings` take effect on the next boot
    /// (mirrors the mDNS / SNTP / audio-init pattern).
    #[cfg_attr(feature = "parse", serde(default))]
    pub tracker: TrackerSettings,
    /// ESP-NOW remote-control radio settings. Default: disabled. With
    /// `enabled = true` the firmware spawns the inbound RX task and the
    /// optional outbound heartbeat at `tx_rate_hz`. When `peer_mac` is
    /// non-empty the address is registered statically at boot;
    /// otherwise peer registration only happens during a `POST /pair`
    /// pairing window.
    #[cfg_attr(feature = "parse", serde(default))]
    pub esp_now: EspNowConfig,
    /// Behavioural toggles — opt-in autonomous beats that aren't
    /// part of the always-on reactive surface (which is driven by
    /// the canonical modifier stack at all times).
    #[cfg_attr(feature = "parse", serde(default))]
    pub behavior: BehaviorConfig,
    /// Per-unit head zero-point trim. Boot-time override of the
    /// firmware's compile-time `PAN_TRIM_DEG` / `TILT_TRIM_DEG`
    /// defaults; seeded into the `SCServo` driver at construction.
    /// Changes via `PUT /settings` take effect on the next boot
    /// (mirrors the tracker / audio-init pattern). Distinct from the
    /// per-session operator offsets set via `POST /head/offsets`.
    #[cfg_attr(feature = "parse", serde(default))]
    pub head: HeadTrim,
    /// Default appearance the operator can pin in the boot config:
    /// the colour palette and face-geometry preset. Seeds the runtime
    /// store only on first boot (when `/sd/RUNTIME.RON` is absent); a
    /// later operator change via `POST /palette` / `POST /face-geometry`
    /// persists to `RUNTIME.RON` and wins on subsequent boots.
    #[cfg_attr(feature = "parse", serde(default))]
    pub appearance: AppearanceConfig,
}

/// Default appearance pinned in the boot config.
///
/// Both fields are wire strings rather than the `stackchan-core`
/// enums: that crate has no `serde` dependency, and the string form
/// mirrors how `RUNTIME.RON` round-trips the same values via
/// `Palette::wire_str` / `FaceGeometry::wire_str`. An empty string
/// means "not pinned" — the firmware falls back to the variant
/// default, exactly like an unknown value would.
///
/// Default: both empty. A missing `appearance:` block reproduces the
/// firmware's pre-runtime-config behaviour (neutral palette + default
/// geometry).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "parse", derive(Serialize, Deserialize))]
pub struct AppearanceConfig {
    /// Lowercase palette wire name (`"default"`, `"dark"`, `"cute"`,
    /// `"dog"`). Empty = not pinned. A non-empty value that doesn't
    /// parse via `stackchan_core::Palette::from_wire_str` is rejected
    /// by [`validate`].
    pub palette: String,
    /// Lowercase face-geometry wire name (`"default"`, `"chibi"`,
    /// `"wide"`, `"sleepy"`). Empty = not pinned. A non-empty value
    /// that doesn't parse via
    /// `stackchan_core::FaceGeometry::from_wire_str` is rejected by
    /// [`validate`].
    pub face_geometry: String,
}

/// Wi-Fi station credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "parse", derive(Serialize, Deserialize))]
pub struct WifiConfig {
    /// SSID of the access point to join. An empty string disables the
    /// Wi-Fi join attempt entirely (avatar runs offline-first).
    pub ssid: String,
    /// WPA2/WPA3 pre-shared key. Empty string permitted for open APs.
    pub psk: String,
    /// ISO-3166 alpha-2 country code. Default `"US"`. Determines
    /// channel availability and TX power per regulatory domain.
    pub country: String,
}

impl Default for WifiConfig {
    fn default() -> Self {
        Self {
            ssid: String::new(),
            psk: String::new(),
            country: "US".to_string(),
        }
    }
}

/// mDNS hostname configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "parse", derive(Serialize, Deserialize))]
pub struct MdnsConfig {
    /// Hostname advertised on `.local`. Default `"stackchan"` →
    /// device reachable as `stackchan.local`.
    pub hostname: String,
}

impl Default for MdnsConfig {
    fn default() -> Self {
        Self {
            hostname: "stackchan".to_string(),
        }
    }
}

/// HTTP control-plane authentication.
///
/// [`crate::http_auth::TokenRule`] has the rule of each route. The
/// default `token` is the empty string: most `POST` routes then need
/// no token, and `PUT /settings`, `GET /settings/backup`, and the
/// restart, reset, and update routes answer `401`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "parse", derive(Serialize, Deserialize))]
pub struct AuthConfig {
    /// Shared-secret bearer token. Empty = no token configured.
    pub token: String,
}

/// Audio output configuration — persistent volume + mute state.
///
/// `volume_pct` is on the wire as an integer 0..=100 to keep the
/// operator-facing surface intuitive; the firmware maps it linearly
/// across the AW88298's dB range when applying to the amp. `0` is
/// audible-but-quiet, not silent — explicit `muted: true` is the
/// actual-silence path. Default `volume_pct = 50` lands at roughly
/// the chip's prior compile-time boot default; default `muted =
/// false` matches the behaviour the firmware shipped with before
/// runtime audio control existed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "parse", derive(Serialize, Deserialize))]
pub struct AudioConfig {
    /// Output volume as a percentile (0..=100). Mapped linearly over
    /// dB by the firmware before being written to the amp.
    pub volume_pct: u8,
    /// Whether the output stage is muted. Independent of
    /// `volume_pct` so unmuting restores the prior level.
    pub muted: bool,
}

impl AudioConfig {
    /// Const-evaluable default. Exposed so static initializers (e.g.
    /// the firmware's `AvatarSnapshot` constant) can reference the
    /// canonical defaults without duplicating the literals — `Default`
    /// itself isn't `const`-evaluable.
    pub const DEFAULT: Self = Self {
        volume_pct: 50,
        muted: false,
    };
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Operator-tunable subset of `tracker::TrackerConfig`.
///
/// These are the fields most likely to need adjustment in the field
/// rather than at compile time. Lens FOV varies between hardware
/// revisions, smoothing is a taste call, and orientation flips depend
/// on physical mounting.
///
/// The full `tracker::TrackerConfig` algorithm tuning (P-gain, block
/// thresholds, dead zones, idle behaviour, ...) stays compile-time
/// only — operators shouldn't need it, and exposing it would balloon
/// the schema for marginal value.
///
/// Defaults match `tracker::TrackerConfig::DEFAULT` so a missing
/// `tracker:` block reproduces the firmware's pre-runtime-config
/// behaviour exactly.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "parse", derive(Serialize, Deserialize))]
pub struct TrackerSettings {
    /// Camera horizontal field of view in degrees. GC0308 with the
    /// CoreS3 lens is roughly 62°. Range: `(0, 180]` — must be
    /// strictly positive and at most 180°.
    pub fov_h_deg: f32,
    /// Camera vertical field of view in degrees. ~49° on the same
    /// lens. Range: `(0, 180]` — same gate as `fov_h_deg`.
    pub fov_v_deg: f32,
    /// Single-pole EMA on the published target pose. `1.0` is the
    /// pass-through default; lower values add inertia. Range:
    /// 0.05..=1.0 (clamped at the use site as defence-in-depth).
    pub target_smoothing_alpha: f32,
    /// Mirror the centroid horizontally before mapping to pan. Set
    /// when the camera is mounted left-right reversed relative to the
    /// head's pan direction.
    pub flip_x: bool,
    /// Mirror vertically. Set when the camera image is upside-down
    /// relative to the head's tilt direction.
    pub flip_y: bool,
}

impl TrackerSettings {
    /// Const-evaluable default mirroring `tracker::TrackerConfig::DEFAULT`.
    pub const DEFAULT: Self = Self {
        fov_h_deg: 62.0,
        fov_v_deg: 49.0,
        target_smoothing_alpha: 1.0,
        flip_x: false,
        flip_y: false,
    };
}

impl Default for TrackerSettings {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Per-unit head zero-point trim, in degrees.
///
/// These absorb the per-physical-unit servo encoder offset (a fixed
/// property of the assembled module — the pitch encoder zero sits well
/// below physical horizontal) and rarely change after a unit is
/// calibrated. The firmware applies them at the driver edge inside the
/// `SCServo` head:
/// `commanded_pos = CENTER + direction * (pose.axis + axis_trim) * per_deg`.
///
/// This is deliberately a separate layer from the per-session operator
/// offsets set via `POST /head/offsets`: those are applied in the head
/// task on top of the modifier-commanded pose and dialed in for day-of
/// mounting differences. The trim is the durable per-unit zero.
///
/// The defaults below MUST stay in sync with `PAN_TRIM_DEG` /
/// `TILT_TRIM_DEG` in `crates/stackchan-firmware/src/head.rs` — those
/// firmware consts are the canonical fallback the device uses on a
/// cold boot with no SD card, so a missing `head:` block reproduces
/// the firmware's compile-time behaviour exactly.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "parse", derive(Serialize, Deserialize))]
pub struct HeadTrim {
    /// Pan (yaw) trim in degrees. Positive = head points rightward at
    /// commanded NEUTRAL.
    pub pan_trim_deg: f32,
    /// Tilt (pitch) trim in degrees. Positive = head aims up at
    /// NEUTRAL. ~49° on the reference unit (encoder offset + anti-droop
    /// bias).
    pub tilt_trim_deg: f32,
}

impl HeadTrim {
    /// Const-evaluable default mirroring the firmware's `PAN_TRIM_DEG`
    /// / `TILT_TRIM_DEG` compile-time consts.
    pub const DEFAULT: Self = Self {
        pan_trim_deg: 0.0,
        tilt_trim_deg: 49.0,
    };
}

impl Default for HeadTrim {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// ESP-NOW remote-control radio settings.
///
/// ESP-NOW is a connectionless 2.4 GHz protocol layered on top of
/// 802.11 — peers agree on a Wi-Fi channel without ever associating.
/// `channel = None` is the standard mode where this device follows
/// whatever channel the Wi-Fi STA picked when it associated; setting
/// `channel = Some(n)` is for ESP-NOW-only operation without
/// joining a Wi-Fi network.
///
/// All on-disk hex strings are case-insensitive and accept either bare
/// hex (`"aabbccddeeff"`) or RFC-style colon-delimited MAC
/// (`"aa:bb:cc:dd:ee:ff"`). Empty strings are sentinels for "not
/// configured" — see field docs for how each field treats them.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "parse", derive(Serialize, Deserialize))]
pub struct EspNowConfig {
    /// Master switch. Default `false`; the firmware skips ESP-NOW init
    /// entirely. Setting to `true` requires either a non-empty
    /// `peer_mac` (static peer) or an operator-driven
    /// [`crate::http_command::parse_enter_pairing`] window before any
    /// frames are accepted.
    pub enabled: bool,
    /// Pre-master key as a 32-character hex string (16 bytes). Empty
    /// disables encryption — fine for development on a private LAN,
    /// but expose AES-CCM by setting a real PMK before shipping a
    /// device with `enabled = true` to a less-trusted environment.
    pub pmk_hex: String,
    /// Peer's MAC address. Either empty (no static peer; operator
    /// must use the pairing window), bare 12 hex chars, or
    /// colon-delimited (`xx:xx:xx:xx:xx:xx`). Case-insensitive.
    pub peer_mac: String,
    /// Local master key for the static peer. Same hex shape as
    /// `pmk_hex`. Required if `peer_mac` is non-empty AND `pmk_hex`
    /// is non-empty (encryption enabled with a static peer); empty
    /// in dev mode.
    pub lmk_hex: String,
    /// Wi-Fi channel to lock the radio to. `None` follows the Wi-Fi
    /// STA's chosen channel — the standard mode where ESP-NOW
    /// piggybacks on the Wi-Fi association. `Some(n)` (1..=14) is
    /// for ESP-NOW-only deployments without Wi-Fi association.
    pub channel: Option<u8>,
    /// Outbound heartbeat rate in Hz. `0` disables outbound entirely
    /// (RX-only). Range gated to `0..=20`. Default `5`.
    pub tx_rate_hz: u8,
}

impl EspNowConfig {
    /// Const-evaluable default: disabled, no peer, no encryption,
    /// channel follows STA, 5 Hz heartbeat (a no-op while disabled).
    pub const DEFAULT: Self = Self {
        enabled: false,
        pmk_hex: String::new(),
        peer_mac: String::new(),
        lmk_hex: String::new(),
        channel: None,
        tx_rate_hz: 5,
    };
}

impl Default for EspNowConfig {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Behavioural toggles. Opt-in autonomous beats that aren't part of
/// the always-on reactive surface.
///
/// Default: every flag `false`, `wake_word_threshold: 100`,
/// `wake_word_arena_kib: 64`. The boot config doesn't need a
/// `behavior:` block at all — `serde(default)` on the parent
/// populates it. Operators opt in by adding the block via
/// `PUT /settings` or editing `STACKCHAN.RON` directly.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "parse", derive(Serialize, Deserialize))]
#[allow(
    clippy::struct_excessive_bools,
    reason = "each flag gates a distinct opt-in behavior; consolidating into bitflags \
              hides the wire-format key names that operators edit in STACKCHAN.RON"
)]
pub struct BehaviorConfig {
    /// When `true`, the firmware writes a randomly-picked
    /// soliloquy line to `face.bubble` at random intervals
    /// (no audio playback in this iteration; audio rides on a
    /// follow-up that adds the corresponding phrase pool to the
    /// baked TTS catalog).
    pub soliloquy_enabled: bool,
    /// When `true`, the firmware emits a chirp at the top of every
    /// wall-clock hour (00, 01, ..., 23). Off by default so a
    /// desk-toy in a quiet office stays quiet; operators opt in via
    /// the boot config or `PUT /settings`. The task waits for an
    /// SNTP-synced wall clock before scheduling, then resyncs after
    /// each chime so a mid-day clock correction doesn't drift the
    /// next-fire time.
    pub hourly_chime_enabled: bool,
    /// When `true`, the firmware renders a small battery indicator
    /// in the top-left corner of the face. Off by default so the
    /// avatar's resting expression stays clean; operators opt in via
    /// the boot config or `PUT /settings`. The bucket is quantised
    /// at the source so a one-percent change does not re-trigger a
    /// frame redraw.
    pub battery_icon_enabled: bool,
    /// When `true`, the firmware renders a short toast band at the
    /// bottom of the screen for any warn / error events posted via
    /// `crate::toast::push`. Off by default so the avatar's resting
    /// expression stays clean; operators opt in via the boot config
    /// or `PUT /settings`. Toasts have a fixed 3-second TTL.
    pub toast_overlay_enabled: bool,
    /// Idle window (in milliseconds) after which the firmware
    /// releases holding torque on the `SCServo` pan / tilt motors. `0`
    /// disables the saver — torque stays on continuously, matching
    /// v0.1.0 behaviour. Otherwise, after this many ms with no
    /// commanded pose change, the head task sends
    /// `write_torque_enable(false)` to both servos; the next
    /// commanded change re-enables torque before issuing the
    /// position write. Useful for desk-toy units that sit idle for
    /// hours and don't need the motors' standing draw.
    pub auto_torque_release_ms: u32,
    /// UDP target for the audio debug stream, as `"host:port"`. Empty
    /// disables the debug task. When set, the firmware subscribes to
    /// `AUDIO_FRAME_PUBSUB` and forwards each 20 ms frame's raw
    /// little-endian `i16` samples to this address. Pair with the
    /// canned `aplay` / `nc` receive command in `docs/audio-debug.md`
    /// to listen on the host. Bench-only — leave empty in production.
    pub audio_debug_udp_target: String,
    /// HTTP URL of the operator-supplied agent sidecar, as
    /// `"http://ip:port/path"`. Empty disables the agent task.
    /// When set, every `POST /listen` (or MCP `start_listen`) opens
    /// a PCM capture window of the configured `duration_ms`; the
    /// captured 16 kHz mono `i16` LE PCM is posted to this URL with
    /// `Content-Type: audio/L16;rate=16000;channels=1`. The
    /// sidecar's JSON reply (OpenAI-Chat-Completions-shaped, with
    /// an optional `kai_emotion` extension) surfaces on the
    /// firmware toast overlay. Schema + curl recipe in
    /// `docs/sidecar.md`. Hostname-only URLs are not resolved —
    /// use a raw IPv4 literal (mirrors `audio_debug_udp_target`).
    pub agent_sidecar_url: String,
    /// Shared-secret bearer token presented to the agent sidecar
    /// as `Authorization: Bearer <token>` on every POST. Empty
    /// disables the header — pick that only when the sidecar is on
    /// a trusted LAN with no other reachable callers. Wire-redacted
    /// in `GET /settings` exactly like `wifi.psk` and `auth.token`:
    /// the `"***"` sentinel echoed back on `PUT /settings` preserves
    /// the persisted value.
    pub agent_sidecar_token: String,
    /// mDNS hostname of another Stack-chan to mimic, as the bare
    /// first label (`"kitchen-cat"`, not the fully-qualified
    /// `"kitchen-cat.local"`). Empty disables follower mode.
    /// When set, the firmware inspects every inbound mDNS
    /// multicast packet for the leader's TXT record and applies
    /// its `yaw` / `pitch` to the local head as a 1.5 s
    /// `RemoteCommand::LookAt` hold — long enough to bridge a
    /// single dropped multicast packet, short enough that
    /// operator-driven `POST /look-at` commands still feel
    /// snappy. Both devices must be on the same LAN multicast
    /// segment.
    pub follower_leader_hostname: String,
    /// When `true`, the firmware runs on-device wake-word
    /// detection over the ES7210 microphone stream. The detector
    /// loads `/sd/WAKE_WORD.tflite` at boot, feeds incoming
    /// 16 kHz PCM through the mel-spectrogram frontend, and
    /// fires [`crate`]-side `PTT_TRIGGER` on detection so the
    /// agent-sidecar task captures the post-wake utterance. Off
    /// by default so units without a model or microphone don't
    /// pay the inference cost. If the file is missing or the
    /// model fails to load, the task logs and parks — the rest
    /// of the firmware is unaffected.
    pub wake_word_enabled: bool,
    /// Int8 score threshold above which the wake-word detector
    /// treats a model output as a positive detection. The
    /// microWakeWord int8 quantization maps the streaming
    /// classifier's `[0.0, 1.0]` confidence onto `[-128, 127]`;
    /// the firmware default `100` is a confidence of about 0.89,
    /// and 0.95 is about `114`. Lower values (≈80) increase
    /// sensitivity (more wakes, more false positives); higher
    /// values (≈115) tighten it. Tune on device per model: a
    /// different `.tflite` may want a different cut-point.
    pub wake_word_threshold: i8,
    /// Size of the tensor arena handed to `TFLite` Micro at boot,
    /// in KiB. The `microWakeWord` v2 streaming family declares
    /// 17–26 KiB nominal; the default `64` leaves headroom for the
    /// TFLM planner's scratch space and small architecture changes.
    /// Bump when a custom `.tflite` model fails `allocate_tensors`
    /// with the default. Allocated once at boot from PSRAM — config
    /// changes via `PUT /settings` take effect on next reboot.
    /// Must be `>= 1`; `0` is rejected by [`validate`] so the
    /// operator gets feedback from the HTTP write rather than
    /// discovering a parked task on next reboot.
    pub wake_word_arena_kib: u32,
    /// Persona slug the firmware advertises to the sidecar via
    /// `X-Persona-Name` on every `POST /v1/listen`. Empty (the
    /// default) leaves the header off so the sidecar applies its
    /// baked-in default persona — keeps the wire surface unchanged
    /// for installs that don't multiplex personas.
    ///
    /// When set, must be a short slug (≤ 64 bytes, ASCII control-free,
    /// no path separators) so it can't inject extra HTTP headers via
    /// `\r\n` or pivot to arbitrary files on the sidecar's filesystem.
    /// The sidecar still validates per-request — this is defence in
    /// depth at the firmware boundary.
    pub persona_name: String,
    /// HTTP base URL of a self-hosted `VoiceVox` (or API-compatible)
    /// TTS engine, as `"http://ip:port"`. Empty disables the
    /// `VoiceVox` synthesis task. When set, the firmware drives the
    /// engine's two-step `/audio_query` → `/synthesis` protocol to
    /// turn dynamic speech text into PCM and enqueues it on the audio
    /// TX path. Hostname-only URLs are not resolved — use a raw IPv4
    /// literal (mirrors `agent_sidecar_url`). The wire format lives in
    /// [`stackchan_tts::voicevox`](../../stackchan-tts/src/voicevox.rs).
    pub voicevox_url: String,
    /// `VoiceVox` engine speaker (voice) ID. The engine ships a
    /// catalogue of numbered voices — `1` (Zundamon "ノーマル") is the
    /// common default; query the engine's `GET /speakers` for the full
    /// list. Ignored when `voicevox_url` is empty. Any `u16` is a
    /// valid wire value; the engine rejects unknown IDs at synthesis
    /// time, so there's no config-side range gate.
    pub voicevox_speaker_id: u16,
}

impl Default for BehaviorConfig {
    fn default() -> Self {
        Self {
            soliloquy_enabled: false,
            hourly_chime_enabled: false,
            battery_icon_enabled: false,
            toast_overlay_enabled: false,
            auto_torque_release_ms: 0,
            audio_debug_udp_target: String::new(),
            agent_sidecar_url: String::new(),
            agent_sidecar_token: String::new(),
            follower_leader_hostname: String::new(),
            wake_word_enabled: false,
            wake_word_threshold: 100,
            wake_word_arena_kib: 64,
            persona_name: String::new(),
            voicevox_url: String::new(),
            voicevox_speaker_id: DEFAULT_VOICEVOX_SPEAKER_ID,
        }
    }
}

/// Default `VoiceVox` speaker ID — Zundamon "ノーマル". Mirrors
/// `stackchan_tts::DEFAULT_VOICEVOX_SPEAKER_ID`; kept as a local
/// literal so the config schema doesn't take a dependency on the TTS
/// crate for one constant.
const DEFAULT_VOICEVOX_SPEAKER_ID: u16 = 1;

/// Time / SNTP configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "parse", derive(Serialize, Deserialize))]
pub struct TimeConfig {
    /// IANA timezone label (e.g. `"UTC"`, `"Etc/GMT+8"`,
    /// `"America/Los_Angeles"`). Pass to [`tz_offset_minutes`] for the
    /// signed minutes-from-UTC value. The BM8563 RTC always stores
    /// UTC; the offset is applied only at display time.
    pub tz: String,
    /// SNTP servers to query in order. The firmware tries each with
    /// a 5-second timeout before falling back to the next.
    pub sntp_servers: Vec<String>,
}

impl Default for TimeConfig {
    fn default() -> Self {
        Self {
            tz: "UTC".to_string(),
            sntp_servers: vec!["pool.ntp.org".to_string()],
        }
    }
}

/// Resolve a timezone label to a signed minutes-from-UTC offset.
///
/// Recognised forms:
///
/// - `"UTC"` / `"Z"` — zero offset.
/// - `"Etc/GMT+N"` / `"Etc/GMT-N"` — explicit offset; **note the
///   IANA sign-inversion convention**, so `Etc/GMT-9` is `+9` hours
///   (Tokyo) and `Etc/GMT+8` is `-8` hours (Pacific Standard Time).
/// - A small lookup table of common named zones at their **standard
///   time** offset (no DST handling). The exhaustive list lives in
///   the function body — refer there as the source of truth, not
///   here. Coverage skews toward the timezones Stack-chan operators
///   most often configure: APAC, mainland Europe, the Americas, plus
///   a few common African / Pacific zones. Special cases:
///   - `Africa/Casablanca` is `UTC+1` (Morocco's 2018 permanent shift,
///     not `UTC+0` as a naïve EU-Western reading would suggest).
///   - `Africa/Cairo` is Egypt Standard Time `UTC+2`.
///
/// Anything else returns `None`; callers should treat that as
/// "fall back to UTC and log a warning." The intent is to cover the
/// common cases without bundling a full tz database; users in
/// DST-affected zones can either swap the label seasonally or use
/// the explicit `Etc/GMT±N` form.
#[must_use]
pub fn tz_offset_minutes(tz: &str) -> Option<i32> {
    if tz.eq_ignore_ascii_case("UTC") || tz.eq_ignore_ascii_case("Z") {
        return Some(0);
    }
    if let Some(rest) = tz.strip_prefix("Etc/GMT") {
        // Form is `Etc/GMT[+-]N` where N is 0..=14. The IANA sign
        // convention is inverted relative to ISO 8601, hence the
        // negation below.
        let (sign, digits) = match rest.as_bytes().first() {
            Some(b'+') => (-1_i32, &rest[1..]),
            Some(b'-') => (1_i32, &rest[1..]),
            _ => return None,
        };
        let hours: i32 = digits.parse().ok()?;
        if !(0..=14).contains(&hours) {
            return None;
        }
        return Some(sign * hours * 60);
    }
    // Common named zones at standard time. DST-disclaimer applies.
    let minutes = match tz {
        "Asia/Tokyo" | "Asia/Seoul" => 9 * 60,
        "Asia/Shanghai" | "Asia/Singapore" | "Asia/Hong_Kong" | "Asia/Taipei"
        | "Australia/Perth" => 8 * 60,
        "Asia/Kolkata" => 5 * 60 + 30,
        "Europe/London" => 0,
        "Europe/Paris" | "Europe/Berlin" | "Europe/Madrid" | "Europe/Rome" | "Europe/Amsterdam"
        | "Africa/Lagos"
        // Morocco moved permanently to UTC+1 in Oct 2018 when they stopped
        // reverting from DST. IANA reflects UTC+1 year-round.
        | "Africa/Casablanca" => 60,
        // Cairo runs Egypt Standard Time (EET, UTC+2) — DST has flipped on
        // and off historically; the standard offset is the durable choice.
        "Africa/Cairo" => 2 * 60,
        "Europe/Moscow" => 3 * 60,
        "America/New_York" | "America/Toronto" => -5 * 60,
        "America/Chicago" | "America/Mexico_City" => -6 * 60,
        "America/Denver" | "America/Phoenix" => -7 * 60,
        "America/Los_Angeles" | "America/Vancouver" => -8 * 60,
        "America/Anchorage" => -9 * 60,
        "Pacific/Honolulu" => -10 * 60,
        "Australia/Sydney" | "Australia/Melbourne" => 10 * 60,
        "Pacific/Auckland" => 12 * 60,
        _ => return None,
    };
    Some(minutes)
}

/// Parse + validate a RON document into a [`Config`].
///
/// Disk-load entry point — runs the strict [`validate_for_disk`]
/// gate, which permits an empty SSID and rejects the redaction
/// sentinel (`"***"`) in any secret field.
///
/// # Errors
///
/// Returns [`ConfigError::Parse`] on malformed RON, one of the
/// validation variants ([`ConfigError::InvalidCountry`],
/// [`ConfigError::InvalidHostname`], [`ConfigError::NoSntpServers`])
/// on out-of-range values, or
/// [`ConfigError::RedactionSentinelOnDisk`] on a literal `"***"`
/// in a secret field.
#[cfg(feature = "parse")]
pub fn parse_ron(input: &str) -> Result<Config, ConfigError> {
    let config: Config = ron::from_str(input)?;
    validate_for_disk(&config)?;
    Ok(config)
}

/// Render a [`Config`] back to a pretty-printed RON string.
///
/// Used to persist user changes back to SD, and as the round-trip
/// pair to [`parse_ron`]. **Not directly safe for unauthed network
/// readback** — see Security below.
///
/// # Security
///
/// This serializer faithfully renders every field, including
/// `wifi.psk`. Any caller that exposes the output over an unauthed
/// channel must redact the PSK on the read path (separate read/write
/// DTOs, or a masked-render variant). The `parse_ron` ↔ `render_ron`
/// round trip is preserved here so SD reads/writes stay lossless.
///
/// # Errors
///
/// Returns [`ConfigError::Serialize`] on serializer failure. Should
/// not happen with a well-formed [`Config`].
#[cfg(feature = "parse")]
pub fn render_ron(config: &Config) -> Result<String, ConfigError> {
    let pretty = ron::ser::PrettyConfig::new();
    ron::ser::to_string_pretty(config, pretty).map_err(ConfigError::Serialize)
}

/// Run the v1 schema validators against a [`Config`] that a client
/// sends to a robot on Wi-Fi.
///
/// An empty SSID fails here, because the robot would go off the network
/// and the client could not correct it. A file on disk can have one, see
/// [`validate_for_disk`]. The firmware wraps any failure in
/// `defmt::Debug2Format` for logging.
///
/// # Errors
///
/// Returns one of the validation variants
/// ([`ConfigError::EmptySsid`], [`ConfigError::InvalidCountry`],
/// [`ConfigError::InvalidHostname`], [`ConfigError::NoSntpServers`],
/// [`ConfigError::EmptySntpServer`]) on out-of-range values.
pub fn validate(config: &Config) -> Result<(), ConfigError> {
    if config.wifi.ssid.trim().is_empty() {
        return Err(ConfigError::EmptySsid);
    }
    validate_except_ssid(config)
}

/// The validators that apply to each [`Config`], with or without Wi-Fi.
fn validate_except_ssid(config: &Config) -> Result<(), ConfigError> {
    if !is_valid_country(&config.wifi.country) {
        return Err(ConfigError::InvalidCountry(config.wifi.country.clone()));
    }
    if !is_valid_hostname(&config.mdns.hostname) {
        return Err(ConfigError::InvalidHostname(config.mdns.hostname.clone()));
    }
    if config.time.sntp_servers.is_empty() {
        return Err(ConfigError::NoSntpServers);
    }
    if let Some(idx) = config
        .time
        .sntp_servers
        .iter()
        .position(|s| s.trim().is_empty())
    {
        return Err(ConfigError::EmptySntpServer(idx));
    }
    if config.audio.volume_pct > 100 {
        return Err(ConfigError::InvalidVolumePct(config.audio.volume_pct));
    }
    if !is_valid_fov_deg(config.tracker.fov_h_deg) {
        return Err(ConfigError::InvalidFovDeg(config.tracker.fov_h_deg));
    }
    if !is_valid_fov_deg(config.tracker.fov_v_deg) {
        return Err(ConfigError::InvalidFovDeg(config.tracker.fov_v_deg));
    }
    if !is_valid_smoothing_alpha(config.tracker.target_smoothing_alpha) {
        return Err(ConfigError::InvalidSmoothingAlpha(
            config.tracker.target_smoothing_alpha,
        ));
    }
    if !is_valid_head_trim(config.head.pan_trim_deg) {
        return Err(ConfigError::InvalidHeadTrim(config.head.pan_trim_deg));
    }
    if !is_valid_head_trim(config.head.tilt_trim_deg) {
        return Err(ConfigError::InvalidHeadTrim(config.head.tilt_trim_deg));
    }
    validate_esp_now(&config.esp_now)?;
    if config.behavior.wake_word_arena_kib == 0 {
        return Err(ConfigError::InvalidWakeWordArenaKib);
    }
    validate_agent_sidecar_token(&config.behavior.agent_sidecar_token)?;
    validate_persona_name(&config.behavior.persona_name)?;
    validate_appearance(&config.appearance)?;
    Ok(())
}

/// Strict validator for disk-loaded configs.
///
/// Runs the checks of [`validate`], but permits an empty SSID: the
/// robot then starts without Wi-Fi and waits for a setup over BLE. That
/// setup writes the loaded config back, so a refused file would lose all
/// its other settings.
///
/// Then rejects the redaction sentinel `"***"` in any secret field. The
/// sentinel exists only as a
/// "preserve current value" wire marker on the HTTP `PUT /settings`
/// merge path — see [`crate::bare_json::merge_settings_with_current`].
/// A literal `"***"` on disk is operator error: typically a copy of
/// the body returned by `GET /settings?redact=true` dumped to SD
/// without filling in the real secret. Without this gate the
/// firmware would try to associate Wi-Fi with PSK = `"***"` and the
/// only signal would be `WPA: wrong-password` deep in the auth log.
///
/// Use this from any disk-loading path. The HTTP-PUT pipeline parses
/// with [`validate`] (lenient) so a dashboard form that re-submits the
/// redacted body still works, then runs this gate on the merged config:
/// a file that fails it makes the next boot fall back to defaults.
///
/// # Errors
///
/// Returns [`ConfigError::RedactionSentinelOnDisk`] with the
/// offending field name on a sentinel match, or one of the variants of
/// [`validate`] except [`ConfigError::EmptySsid`].
pub fn validate_for_disk(config: &Config) -> Result<(), ConfigError> {
    use crate::bare_json::{
        ESP_NOW_KEY_REDACTED, PSK_REDACTED, SIDECAR_TOKEN_REDACTED, TOKEN_REDACTED,
    };
    validate_except_ssid(config)?;
    if config.wifi.psk == PSK_REDACTED {
        return Err(ConfigError::RedactionSentinelOnDisk("wifi.psk"));
    }
    if config.auth.token == TOKEN_REDACTED {
        return Err(ConfigError::RedactionSentinelOnDisk("auth.token"));
    }
    if config.esp_now.pmk_hex == ESP_NOW_KEY_REDACTED {
        return Err(ConfigError::RedactionSentinelOnDisk("esp_now.pmk_hex"));
    }
    if config.esp_now.lmk_hex == ESP_NOW_KEY_REDACTED {
        return Err(ConfigError::RedactionSentinelOnDisk("esp_now.lmk_hex"));
    }
    if config.behavior.agent_sidecar_token == SIDECAR_TOKEN_REDACTED {
        return Err(ConfigError::RedactionSentinelOnDisk(
            "behavior.agent_sidecar_token",
        ));
    }
    Ok(())
}

/// Cap on the bearer-token byte length the firmware will accept.
///
/// The firmware sizes its per-request header buffer to absorb the
/// baseline POST line + `Host` + `Content-Type` + `Content-Length` +
/// `Connection: close` + the fixed-size `X-Session-Id` line, leaving
/// ~256 bytes for the bearer token. Reject anything above that at
/// config time so the operator gets immediate feedback instead of
/// silent per-POST `HeaderTooLong` failures after a `PUT /settings`.
const AGENT_SIDECAR_TOKEN_MAX_BYTES: usize = 256;

/// Reject sidecar tokens that would corrupt or oversize the HTTP
/// request.
///
/// Empty + the redaction sentinel (`"***"`) short-circuit — those
/// are the documented "no auth" and "preserve current" wire
/// markers. Otherwise the token must be ASCII-control-free (so it
/// can't inject extra headers via embedded `\r\n`) and fit within
/// [`AGENT_SIDECAR_TOKEN_MAX_BYTES`].
fn validate_agent_sidecar_token(token: &str) -> Result<(), ConfigError> {
    if token.is_empty() || token == "***" {
        return Ok(());
    }
    if token.len() > AGENT_SIDECAR_TOKEN_MAX_BYTES {
        return Err(ConfigError::AgentSidecarTokenTooLong(token.len()));
    }
    if token.chars().any(|c| c.is_ascii_control()) {
        return Err(ConfigError::AgentSidecarTokenInvalidChars);
    }
    Ok(())
}

/// Max length of a persona slug. 64 bytes is well above typical
/// kebab-case names (`stack-chan`, `desk-buddy`, etc.) and small
/// enough that an `X-Persona-Name` header stays well under the
/// firmware's `HEADER_CAPACITY` budget.
const PERSONA_NAME_MAX_BYTES: usize = 64;

/// Reject persona slugs that would corrupt the HTTP request or
/// pivot the sidecar's filesystem lookup.
///
/// Empty short-circuits — that's the documented "let the sidecar pick
/// its default" marker. Otherwise the slug must be:
/// - ASCII-control-free (no embedded `\r\n` to inject headers)
/// - free of `/`, `\`, and `..` (no traversal into the sidecar's
///   `personas/` parent)
/// - within [`PERSONA_NAME_MAX_BYTES`]
///
/// The sidecar still re-validates per-request — this is defence in
/// depth at the firmware config boundary.
fn validate_persona_name(name: &str) -> Result<(), ConfigError> {
    if name.is_empty() {
        return Ok(());
    }
    if name.len() > PERSONA_NAME_MAX_BYTES {
        return Err(ConfigError::PersonaNameTooLong(name.len()));
    }
    if name
        .chars()
        .any(|c| c.is_ascii_control() || c == '/' || c == '\\')
        || name.contains("..")
    {
        return Err(ConfigError::PersonaNameInvalidChars);
    }
    Ok(())
}

/// Reject a pinned appearance whose non-empty wire string doesn't
/// parse back into the `stackchan-core` enum.
///
/// Empty short-circuits — that's the "not pinned" marker the firmware
/// resolves to the variant default. A non-empty unknown string would
/// otherwise silently fall back to the default at boot, hiding the
/// operator's typo; rejecting at validation surfaces it on the
/// `PUT /settings` write instead.
fn validate_appearance(a: &AppearanceConfig) -> Result<(), ConfigError> {
    if !a.palette.is_empty() && stackchan_core::Palette::from_wire_str(&a.palette).is_none() {
        return Err(ConfigError::InvalidPalette(a.palette.clone()));
    }
    if !a.face_geometry.is_empty()
        && stackchan_core::FaceGeometry::from_wire_str(&a.face_geometry).is_none()
    {
        return Err(ConfigError::InvalidFaceGeometry(a.face_geometry.clone()));
    }
    Ok(())
}

/// Run the ESP-NOW sub-block validators against [`EspNowConfig`].
///
/// Empty hex strings short-circuit — they're sentinels for "not set".
/// Non-empty strings must match the documented shape (32 hex chars for
/// keys, 12 raw or colon-delimited for the MAC).
///
/// # Errors
///
/// Returns one of [`ConfigError::InvalidEspNowKey`],
/// [`ConfigError::InvalidEspNowMac`],
/// [`ConfigError::InvalidEspNowChannel`], or
/// [`ConfigError::InvalidEspNowTxRate`] on out-of-range values.
fn validate_esp_now(c: &EspNowConfig) -> Result<(), ConfigError> {
    if !is_redacted_or_empty(&c.pmk_hex) && !is_valid_hex_key(&c.pmk_hex) {
        return Err(ConfigError::InvalidEspNowKey("pmk_hex"));
    }
    if !is_redacted_or_empty(&c.lmk_hex) && !is_valid_hex_key(&c.lmk_hex) {
        return Err(ConfigError::InvalidEspNowKey("lmk_hex"));
    }
    if !c.peer_mac.is_empty() && parse_mac(&c.peer_mac).is_none() {
        return Err(ConfigError::InvalidEspNowMac(c.peer_mac.clone()));
    }
    // Encrypted-static-peer requires both PMK + LMK. Pinning here so
    // an inconsistent triple (peer_mac + pmk set, lmk left blank)
    // can't drop the firmware into a silent unencrypted-unicast
    // fallback. A redacted PMK stands for a stored key, so it counts as
    // set.
    if !c.peer_mac.is_empty() && !c.pmk_hex.is_empty() && c.lmk_hex.is_empty() {
        return Err(ConfigError::InvalidEspNowKey("lmk_hex"));
    }
    if let Some(ch) = c.channel
        && !(1..=14).contains(&ch)
    {
        return Err(ConfigError::InvalidEspNowChannel(ch));
    }
    if c.tx_rate_hz > 20 {
        return Err(ConfigError::InvalidEspNowTxRate(c.tx_rate_hz));
    }
    Ok(())
}

/// True iff the value is empty or matches the `***` redaction sentinel
/// (mirroring `wifi.psk` / `auth.token` behaviour). The sentinel
/// flows through to the downstream
/// [`crate::bare_json::merge_settings_with_current`] step, which
/// substitutes the persisted value back in.
fn is_redacted_or_empty(s: &str) -> bool {
    s.is_empty() || s == "***"
}

/// True iff `s` is exactly 32 case-insensitive hex characters
/// (16 bytes — the ESP-NOW PMK / LMK size).
fn is_valid_hex_key(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Parse a MAC address from either `xx:xx:xx:xx:xx:xx` or bare 12-hex
/// form. Returns the raw 6 bytes on success, `None` on any structural
/// mismatch. Case-insensitive on the hex digits.
#[must_use]
pub fn parse_mac(s: &str) -> Option<[u8; 6]> {
    let bytes = s.as_bytes();
    let valid = match bytes.len() {
        12 => bytes.iter().all(u8::is_ascii_hexdigit),
        17 => {
            // `xx:xx:xx:xx:xx:xx` — colons at positions 2, 5, 8, 11, 14.
            for i in [2_usize, 5, 8, 11, 14] {
                if bytes[i] != b':' {
                    return None;
                }
            }
            (0..17).all(|i| matches!(i, 2 | 5 | 8 | 11 | 14) || bytes[i].is_ascii_hexdigit())
        }
        _ => return None,
    };
    if !valid {
        return None;
    }
    let mut out = [0_u8; 6];
    let mut hex = [0_u8; 12];
    if bytes.len() == 12 {
        hex.copy_from_slice(bytes);
    } else {
        // Skip the colons at 2/5/8/11/14.
        let mut j = 0;
        for (i, &b) in bytes.iter().enumerate() {
            if matches!(i, 2 | 5 | 8 | 11 | 14) {
                continue;
            }
            hex[j] = b;
            j += 1;
        }
    }
    for (i, byte) in out.iter_mut().enumerate() {
        let hi = hex_nibble(hex[i * 2])?;
        let lo = hex_nibble(hex[i * 2 + 1])?;
        *byte = (hi << 4) | lo;
    }
    Some(out)
}

/// Convert one ASCII hex digit to its numeric value (0..=15).
const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// True iff `deg` is a finite positive value within `(0, 180]`. Lens
/// FOVs outside that range can't be physical; rejecting at the
/// validator catches typos before they reach the camera task.
fn is_valid_fov_deg(deg: f32) -> bool {
    deg.is_finite() && deg > 0.0 && deg <= 180.0
}

/// True iff `deg` is a finite value within `[-90.0, 90.0]`. A head
/// trim is a small per-unit zero-point correction; the real tilt
/// encoder offset on the reference unit is ~49°, so the range stays
/// wide enough to accept it while still catching a fat-fingered value
/// (a stray `490.0` or a `NaN`) before it reaches the servo math,
/// where `position_for` would otherwise clamp it silently to a rail.
fn is_valid_head_trim(deg: f32) -> bool {
    deg.is_finite() && (-90.0..=90.0).contains(&deg)
}

/// True iff `alpha` is a finite value in `[0.05, 1.0]`. Lower than
/// 0.05 effectively freezes the published target for tens of seconds,
/// which is a UX bug; higher than 1.0 has no defined meaning for an
/// EMA. Matches the runtime clamp inside `Tracker::publish`.
fn is_valid_smoothing_alpha(alpha: f32) -> bool {
    alpha.is_finite() && (0.05..=1.0).contains(&alpha)
}

/// True iff `s` is exactly two uppercase ASCII letters (ISO-3166
/// alpha-2). esp-wifi's regulatory-domain API expects the canonical
/// uppercase form (`"US"`, `"JP"`); a lowercase value would silently
/// pass an alphabetic check and then mis-apply the channel/TX mask
/// at the driver layer, so the validator pins the case here.
fn is_valid_country(s: &str) -> bool {
    s.len() == 2 && s.bytes().all(|b| b.is_ascii_uppercase())
}

/// True iff `s` is an RFC-952 subset hostname: ASCII letters / digits
/// / hyphens, must start with a letter, must not end with a hyphen,
/// length 1-63.
fn is_valid_hostname(s: &str) -> bool {
    if s.is_empty() || s.len() > 63 {
        return false;
    }
    let bytes = s.as_bytes();
    if !bytes[0].is_ascii_alphabetic() {
        return false;
    }
    if bytes[bytes.len() - 1] == b'-' {
        return false;
    }
    bytes
        .iter()
        .all(|&b| b.is_ascii_alphanumeric() || b == b'-')
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "test-only: unwrap on Option / Result is the standard test idiom for asserting parse success"
)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_offline_first() {
        let c = Config::default();
        assert!(c.wifi.ssid.is_empty(), "empty SSID = no Wi-Fi attempt");
        assert_eq!(c.wifi.country, "US");
        assert_eq!(c.mdns.hostname, "stackchan");
        assert_eq!(c.time.tz, "UTC");
        assert_eq!(c.time.sntp_servers, vec!["pool.ntp.org".to_string()]);
        assert_eq!(c.audio.volume_pct, 50);
        assert!(!c.audio.muted);
        assert_eq!(c.head, HeadTrim::DEFAULT);
    }

    #[test]
    fn head_trim_default_matches_compile_consts() {
        // These literals MUST track PAN_TRIM_DEG / TILT_TRIM_DEG in
        // crates/stackchan-firmware/src/head.rs — the firmware uses
        // its own consts as the no-SD cold-boot fallback.
        assert!((HeadTrim::DEFAULT.pan_trim_deg - 0.0).abs() < f32::EPSILON);
        assert!((HeadTrim::DEFAULT.tilt_trim_deg - 49.0).abs() < f32::EPSILON);
    }

    #[test]
    fn validate_rejects_nan_head_trim() {
        let mut c = Config::default();
        c.wifi.ssid = "x".to_string();
        c.head.pan_trim_deg = f32::NAN;
        assert!(matches!(validate(&c), Err(ConfigError::InvalidHeadTrim(_))));
    }

    #[test]
    fn validate_rejects_out_of_range_head_trim() {
        let mut c = Config::default();
        c.wifi.ssid = "x".to_string();
        c.head.tilt_trim_deg = 490.0;
        assert!(matches!(
            validate(&c),
            Err(ConfigError::InvalidHeadTrim(490.0))
        ));
    }

    #[test]
    fn validate_accepts_head_trim_at_typical_offset() {
        let mut c = Config::default();
        c.wifi.ssid = "x".to_string();
        c.head = HeadTrim {
            pan_trim_deg: -3.0,
            tilt_trim_deg: 49.0,
        };
        assert!(validate(&c).is_ok());
    }

    #[test]
    fn validate_rejects_volume_above_100() {
        let mut c = Config::default();
        c.wifi.ssid = "x".to_string();
        c.audio.volume_pct = 101;
        assert!(matches!(
            validate(&c),
            Err(ConfigError::InvalidVolumePct(101))
        ));
    }

    #[test]
    fn validate_rejects_zero_wake_word_arena_kib() {
        let mut c = Config::default();
        c.wifi.ssid = "x".to_string();
        c.behavior.wake_word_arena_kib = 0;
        assert!(matches!(
            validate(&c),
            Err(ConfigError::InvalidWakeWordArenaKib)
        ));
    }

    #[test]
    fn validate_rejects_agent_sidecar_token_too_long() {
        let mut c = Config::default();
        c.wifi.ssid = "x".to_string();
        c.behavior.agent_sidecar_token = "x".repeat(AGENT_SIDECAR_TOKEN_MAX_BYTES + 1);
        assert!(matches!(
            validate(&c),
            Err(ConfigError::AgentSidecarTokenTooLong(_))
        ));
    }

    #[test]
    fn validate_rejects_agent_sidecar_token_with_crlf() {
        let mut c = Config::default();
        c.wifi.ssid = "x".to_string();
        c.behavior.agent_sidecar_token = "good-token\r\nX-Pwned: 1".to_string();
        assert!(matches!(
            validate(&c),
            Err(ConfigError::AgentSidecarTokenInvalidChars)
        ));
    }

    #[test]
    fn validate_accepts_empty_or_redaction_sentinel_agent_sidecar_token() {
        let mut c = Config::default();
        c.wifi.ssid = "x".to_string();
        c.behavior.agent_sidecar_token = String::new();
        assert!(validate(&c).is_ok());
        c.behavior.agent_sidecar_token = "***".to_string();
        assert!(validate(&c).is_ok());
    }

    #[test]
    fn validate_accepts_volume_at_boundaries() {
        let mut c = Config::default();
        c.wifi.ssid = "x".to_string();
        for pct in [0u8, 1, 50, 99, 100] {
            c.audio.volume_pct = pct;
            assert!(validate(&c).is_ok(), "expected pct={pct} to pass");
        }
    }

    #[test]
    fn validates_country_length_and_case() {
        assert!(is_valid_country("US"));
        assert!(is_valid_country("JP"));
        assert!(!is_valid_country("USA"));
        assert!(!is_valid_country("U"));
        assert!(!is_valid_country(""));
        assert!(!is_valid_country("U1"));
        assert!(!is_valid_country("us"));
        assert!(!is_valid_country("jp"));
        assert!(!is_valid_country("Us"));
    }

    #[test]
    fn validates_hostname_rfc952_subset() {
        assert!(is_valid_hostname("stackchan"));
        assert!(is_valid_hostname("stackchan-01"));
        assert!(is_valid_hostname("a"));
        assert!(!is_valid_hostname(&"a".repeat(64)));
        assert!(!is_valid_hostname(""));
        assert!(!is_valid_hostname("1stackchan"));
        assert!(!is_valid_hostname("-stackchan"));
        assert!(!is_valid_hostname("stackchan-"));
        assert!(!is_valid_hostname("stack_chan"));
    }

    #[test]
    fn esp_now_default_is_disabled_and_empty() {
        let c = EspNowConfig::default();
        assert!(!c.enabled);
        assert!(c.pmk_hex.is_empty());
        assert!(c.peer_mac.is_empty());
        assert!(c.lmk_hex.is_empty());
        assert!(c.channel.is_none());
        assert_eq!(c.tx_rate_hz, 5);
    }

    #[test]
    fn parse_mac_accepts_both_formats() {
        let bare = parse_mac("aabbccddeeff").unwrap();
        let colon = parse_mac("aa:bb:cc:dd:ee:ff").unwrap();
        let upper = parse_mac("AA:BB:CC:DD:EE:FF").unwrap();
        assert_eq!(bare, [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff]);
        assert_eq!(bare, colon);
        assert_eq!(bare, upper);
    }

    #[test]
    fn parse_mac_rejects_garbage() {
        assert!(parse_mac("").is_none());
        assert!(parse_mac("not-a-mac").is_none());
        assert!(parse_mac("aa:bb:cc:dd:ee").is_none()); // too short
        assert!(parse_mac("aa:bb:cc:dd:ee:ff:gg").is_none()); // too long
        assert!(parse_mac("zz:bb:cc:dd:ee:ff").is_none()); // bad hex
        assert!(parse_mac("aabbccddeefz").is_none()); // bad hex bare
    }

    #[test]
    fn validate_rejects_bad_pmk() {
        let mut c = Config::default();
        c.wifi.ssid = "x".to_string();
        c.esp_now.pmk_hex = "tooshort".to_string();
        assert!(matches!(
            validate(&c),
            Err(ConfigError::InvalidEspNowKey("pmk_hex"))
        ));
    }

    #[test]
    fn validate_rejects_bad_peer_mac() {
        let mut c = Config::default();
        c.wifi.ssid = "x".to_string();
        c.esp_now.peer_mac = "not-a-mac".to_string();
        assert!(matches!(
            validate(&c),
            Err(ConfigError::InvalidEspNowMac(_))
        ));
    }

    #[test]
    fn validate_rejects_channel_out_of_range() {
        let mut c = Config::default();
        c.wifi.ssid = "x".to_string();
        c.esp_now.channel = Some(15);
        assert!(matches!(
            validate(&c),
            Err(ConfigError::InvalidEspNowChannel(15))
        ));
    }

    #[test]
    fn validate_rejects_tx_rate_too_high() {
        let mut c = Config::default();
        c.wifi.ssid = "x".to_string();
        c.esp_now.tx_rate_hz = 21;
        assert!(matches!(
            validate(&c),
            Err(ConfigError::InvalidEspNowTxRate(21))
        ));
    }

    #[test]
    fn validate_rejects_static_peer_with_pmk_but_no_lmk() {
        // peer_mac + pmk_hex set without lmk_hex would silently
        // register an encrypted peer with no per-peer key. Reject.
        let mut c = Config::default();
        c.wifi.ssid = "x".to_string();
        c.esp_now.peer_mac = "aa:bb:cc:dd:ee:ff".to_string();
        c.esp_now.pmk_hex = "0123456789abcdef0123456789abcdef".to_string();
        // lmk_hex left empty.
        assert!(matches!(
            validate(&c),
            Err(ConfigError::InvalidEspNowKey("lmk_hex"))
        ));
    }

    #[test]
    fn validate_accepts_static_peer_with_no_encryption() {
        // peer_mac + lmk + pmk all empty — open-mode static peer is
        // valid. Only the (peer + pmk + no-lmk) triple is rejected.
        let mut c = Config::default();
        c.wifi.ssid = "x".to_string();
        c.esp_now.peer_mac = "aa:bb:cc:dd:ee:ff".to_string();
        assert!(validate(&c).is_ok());
    }

    #[test]
    fn validate_accepts_well_formed_esp_now() {
        let mut c = Config::default();
        c.wifi.ssid = "x".to_string();
        c.esp_now.enabled = true;
        c.esp_now.pmk_hex = "0123456789abcdef0123456789abcdef".to_string();
        c.esp_now.peer_mac = "aa:bb:cc:dd:ee:ff".to_string();
        c.esp_now.lmk_hex = "fedcba9876543210fedcba9876543210".to_string();
        c.esp_now.channel = Some(6);
        c.esp_now.tx_rate_hz = 5;
        assert!(validate(&c).is_ok());
    }

    #[test]
    fn default_config_has_empty_appearance() {
        let c = Config::default();
        assert!(c.appearance.palette.is_empty());
        assert!(c.appearance.face_geometry.is_empty());
    }

    #[test]
    fn default_behavior_has_voicevox_disabled() {
        let c = Config::default();
        assert!(
            c.behavior.voicevox_url.is_empty(),
            "empty URL = VoiceVox task disabled"
        );
        assert_eq!(c.behavior.voicevox_speaker_id, DEFAULT_VOICEVOX_SPEAKER_ID);
    }

    #[test]
    fn validate_accepts_voicevox_config() {
        let mut c = Config::default();
        c.wifi.ssid = "x".to_string();
        c.behavior.voicevox_url = "http://192.168.1.50:50021".to_string();
        c.behavior.voicevox_speaker_id = 3;
        assert!(validate(&c).is_ok());
    }

    #[test]
    fn validate_accepts_empty_appearance() {
        let mut c = Config::default();
        c.wifi.ssid = "x".to_string();
        assert!(validate(&c).is_ok());
    }

    #[test]
    fn validate_accepts_known_appearance_wire_strings() {
        let mut c = Config::default();
        c.wifi.ssid = "x".to_string();
        c.appearance.palette = "cute".to_string();
        c.appearance.face_geometry = "chibi".to_string();
        assert!(validate(&c).is_ok());
    }

    #[test]
    fn validate_rejects_unknown_palette() {
        let mut c = Config::default();
        c.wifi.ssid = "x".to_string();
        c.appearance.palette = "rainbow".to_string();
        assert!(matches!(validate(&c), Err(ConfigError::InvalidPalette(_))));
    }

    #[test]
    fn validate_rejects_unknown_face_geometry() {
        let mut c = Config::default();
        c.wifi.ssid = "x".to_string();
        c.appearance.face_geometry = "compact".to_string();
        assert!(matches!(
            validate(&c),
            Err(ConfigError::InvalidFaceGeometry(_))
        ));
    }

    #[test]
    fn tz_offset_utc_aliases() {
        assert_eq!(tz_offset_minutes("UTC"), Some(0));
        assert_eq!(tz_offset_minutes("utc"), Some(0));
        assert_eq!(tz_offset_minutes("Z"), Some(0));
        assert_eq!(tz_offset_minutes("z"), Some(0));
    }

    #[test]
    fn tz_offset_etc_gmt_inverts_sign_per_iana_convention() {
        // IANA's `Etc/GMT-9` is in fact +9 hours (Tokyo) — sign is
        // inverted. `Etc/GMT+8` is -8 hours (PST).
        assert_eq!(tz_offset_minutes("Etc/GMT-9"), Some(9 * 60));
        assert_eq!(tz_offset_minutes("Etc/GMT+8"), Some(-8 * 60));
        assert_eq!(tz_offset_minutes("Etc/GMT-0"), Some(0));
        assert_eq!(tz_offset_minutes("Etc/GMT+0"), Some(0));
    }

    #[test]
    fn tz_offset_etc_gmt_rejects_out_of_range() {
        assert_eq!(tz_offset_minutes("Etc/GMT+15"), None);
        assert_eq!(tz_offset_minutes("Etc/GMT-15"), None);
    }

    #[test]
    fn tz_offset_etc_gmt_rejects_missing_sign() {
        assert_eq!(tz_offset_minutes("Etc/GMT9"), None);
    }

    #[test]
    fn tz_offset_named_zones_at_standard_time() {
        assert_eq!(tz_offset_minutes("Asia/Tokyo"), Some(9 * 60));
        assert_eq!(tz_offset_minutes("Asia/Kolkata"), Some(5 * 60 + 30));
        assert_eq!(tz_offset_minutes("America/Los_Angeles"), Some(-8 * 60));
        assert_eq!(tz_offset_minutes("Europe/Berlin"), Some(60));
        assert_eq!(tz_offset_minutes("Pacific/Auckland"), Some(12 * 60));
    }

    #[test]
    fn tz_offset_special_case_african_zones() {
        // Morocco moved permanently to UTC+1 in 2018; Egypt is UTC+2.
        // Both warrant explicit pins so a future cleanup that
        // alphabetises arms doesn't silently regress them.
        assert_eq!(tz_offset_minutes("Africa/Casablanca"), Some(60));
        assert_eq!(tz_offset_minutes("Africa/Cairo"), Some(2 * 60));
        assert_eq!(tz_offset_minutes("Africa/Lagos"), Some(60));
    }

    #[test]
    fn tz_offset_unknown_returns_none() {
        // Caller falls back to UTC + log warning.
        assert_eq!(tz_offset_minutes("Mars/Olympus_Mons"), None);
        assert_eq!(tz_offset_minutes(""), None);
        // Case sensitivity is intentional for IANA names — typos
        // shouldn't quietly succeed.
        assert_eq!(tz_offset_minutes("asia/tokyo"), None);
    }
}
