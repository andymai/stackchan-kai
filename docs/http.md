---
title: HTTP control plane
---

# HTTP control plane

A LAN-scoped HTTP/1.1 server runs on port 80 once Wi-Fi connects.
It exposes a small, fixed set of routes for live state, manual
override, persistent config, and an embedded operator dashboard.
Write routes (`PUT`, `POST`) are gated on a configurable bearer
token. See [Auth](#auth) for the rule of each route and how to set the
first token; [security](#security) covers what's still out of scope.

The wire-format implementation is hand-rolled in
[`crates/stackchan-firmware/src/net/http.rs`](https://github.com/andymai/stackchan-kai/tree/main/crates/stackchan-firmware/src/net/http.rs)
— the surface is small enough that a hand-rolled request matcher
beats pulling a full HTTP framework into the firmware target.

## Routes

| Method | Path             | Description                                         |
|--------|------------------|-----------------------------------------------------|
| GET    | `/`              | Operator dashboard (HTML + JS, embedded in firmware) |
| GET    | `/index.html`    | The same dashboard as `/`                           |
| GET    | `/health`        | Uptime, firmware version, free heap, running OTA slot (`ota_slot`) and whether it's still on trial (`ota_image`) |
| GET    | `/state`         | Snapshot JSON: emotion, head pose, battery, Wi-Fi, audio, last sidecar reply |
| GET    | `/sensors`       | Live IMU / ambient / audio-RMS / body-touch sample   |
| GET    | `/sensor-history` | Rolling 60-second window of one-per-second sensor snapshots, oldest first |
| GET    | `/hardware/status` | Boot-time servo-power-rail health (servo-power only, not a full hardware rollup) |
| GET    | `/tasks`         | Heartbeat count of the audio, IMU, ambient, power, and head tasks in the last 5 s, with a `stale` flag |
| GET    | `/events`        | Event log since boot, oldest first; the ring keeps only the latest entries |
| GET    | `/camera/snapshot` | Most recent `/sd/CAPTURE.565` frame as raw QVGA RGB565 BE |
| POST   | `/camera/mode`   | Switch the LCD between camera preview and avatar     |
| POST   | `/camera/capture` | Write the latest camera frame to `/sd/CAPTURE.565`  |
| GET    | `/state/stream`  | Server-Sent Events stream of state changes          |
| GET    | `/state/ws`      | WebSocket stream of state changes (RFC 6455)        |
| GET    | `/head/offsets`  | Current yaw + tilt zero-point offsets               |
| POST   | `/head/offsets`  | Update yaw + tilt zero-point offsets; persisted to SD |
| GET    | `/crash`         | Most recent panic log (404 if none recorded)        |
| POST   | `/crash/clear`   | Delete `/sd/CRASH.LOG` (idempotent)                 |
| POST   | `/emotion`       | Set affect with hold timer                          |
| POST   | `/look-at`       | Aim head + eyes with hold timer                     |
| POST   | `/look-at-point` | Aim head + eyes at a 3D point with hold timer       |
| POST   | `/face-target`   | Aim head + eyes at a point in the camera frame with hold timer |
| POST   | `/reset`         | Clear active emotion / look-at hold                 |
| POST   | `/sleep`         | Sleep mode: eyes shut, LEDs dark, head limp, only critical sound; empty body |
| POST   | `/wake`          | End sleep; empty body. A touch or a short press on the power button does the same |
| POST   | `/speak`         | Play a baked phrase / chirp through the speaker      |
| POST   | `/listen`        | Open a 3-second listen window — Ear decorator + ack chirp |
| POST   | `/pair`          | Open ESP-NOW pairing window with hold timer         |
| POST   | `/mood`          | Set the operator-selected energy baseline (runtime-only) |
| POST   | `/palette`       | Pick the avatar's colour palette (skin / eye / mouth) |
| POST   | `/behavior`      | Toggle one boolean flag in `behavior` (soliloquy / hourly chime / battery icon / toast overlay); persisted, reboot to apply |
| POST   | `/dance`         | Play a JSON keyframe script (head + emotion + decorator + LED) |
| POST   | `/motion`        | Play a named one-shot motion preset (greet/nod/shake/laugh)   |
| POST   | `/face-geometry` | Pick a face-geometry preset (eye + mouth baseline silhouette) |
| POST   | `/mcp`           | JSON-RPC 2.0 / MCP endpoint (initialize, tools/list, tools/call) |
| POST   | `/volume`        | Set output volume (0–100); persisted to SD           |
| POST   | `/mute`          | Mute / un-mute output stage; persisted to SD         |
| POST   | `/toast`         | Push a short toast band (warn / error); 3-second TTL |
| GET    | `/settings`      | Persisted config (PSK + token redacted)             |
| GET    | `/settings/backup` | Persisted config with the real PSK and tokens, to restore through `PUT /settings` |
| PUT    | `/settings`      | Replace persisted config; atomic SD writeback        |
| POST   | `/restart`       | Reboot after about 200 ms; empty body, answers `202` |
| POST   | `/factory-reset` | Delete the config, BLE bonds, last capture, and crash log from SD, then reboot; body `{"confirm":"erase"}`, answers `202` |
| POST   | `/firmware/update` | Signed OTA image; flashes the idle slot and reboots |

Some routes need `Authorization: Bearer <token>`. See [Auth](#auth) for
the rule of each route.

## Live state

```
$ curl http://stackchan.local/state
{"emotion":"Neutral","head_pose":{"pan_deg":0.00,"tilt_deg":0.00},
 "head_actual":{"pan_deg":0.10,"tilt_deg":-0.20},
 "battery":{"percent":78,"voltage_mv":3920},
 "wifi":{"connected":true,"ip":"192.168.1.42"},
 "audio":{"volume_pct":50,"muted":false},
 "sleep_state":"awake",
 "last_reply":{"ok":true,"seq":3,"text":"Sure! Let me check."}}
```

`sleep_state` is `awake` or `sleeping`. `POST /sleep` and `POST /wake`
change it, and a touch or a short press on the power button wakes the
robot.

`last_reply` is the outcome of the most recent agent-sidecar
listen round-trip (`null` before the first one): `ok` is `false`
on a failure, with the reason in `text`. Text is capped at 128
bytes, truncated at a char boundary. `seq` is a per-boot monotonic
exchange counter — it increments on every round-trip, so a repeated
byte-identical outcome still registers as a snapshot change (and an
SSE push) instead of being deduplicated away.

`GET /state/stream` opens a Server-Sent Events stream. The server
emits an initial event on connect, then one event per change. Idle
connections receive `: heartbeat` SSE comment lines every 15 s so
proxies and NAT idle timers don't close the connection.

```
$ curl -N http://stackchan.local/state/stream
data: {"emotion":"Neutral", ...}

data: {"emotion":"Happy", ...}

: heartbeat

```

Producer-side throttling caps events at ~10 Hz even when the
underlying render loop ticks at 30 Hz.

The HTTP layer accepts on a pool of four worker tasks, so a long-lived
SSE stream doesn't block other requests on the same port. Four open
streams do: see [Worker pool sizing](#worker-pool-sizing).

`GET /state/ws` opens an RFC 6455 WebSocket carrying the same
snapshot payload as `/state/stream`, framed as text frames
instead of `data:` lines. Operators choose whichever transport
their dashboard library speaks; both subscribe to the same
publisher so payloads are bit-identical. A 15 s ping frame keeps
proxies and NAT idle timers from closing the connection.

```
$ wscat -c ws://stackchan.local/state/ws
< {"emotion":"Neutral", ...}
< {"emotion":"Happy", ...}
```

Only server→client traffic is implemented today — the firmware
accepts the handshake, sends the initial snapshot, then pushes
text frames whenever the snapshot changes. Client-sent frames
are ignored; binary frames, fragmentation, and per-frame
masking are out of scope for this v1.

## Hardware status

`GET /hardware/status` reports the outcome of the boot-time
servo-power-rail enable. The firmware drives a PY32 co-processor pin
HIGH to gate the servo rail MOSFET; if that I²C write fails (retried a
few times at boot), the head is left unpowered while the rest of the
device boots normally. Reach for this route when a head won't move —
it distinguishes "rail never came up" from "servos present but stuck".

```
$ curl http://stackchan.local/hardware/status
{"servo_power":{"enabled":true,"attempts":1,"settled":true}}
```

| Field         | Type | Notes                                                        |
|---------------|------|--------------------------------------------------------------|
| `enabled`     | bool | Whether the rail-enable write ultimately succeeded.          |
| `attempts`    | u8   | Enable attempts made (`0` before boot reaches the step).     |
| `settled`     | bool | Whether the post-enable settle delay completed.              |

`enabled:false` means the PY32 write never succeeded — `ping_servo`
times out at boot and commanded poses produce no motion. A boot-time
failure is also recorded to the event ring (`GET /events`, `warn`
kind), but that ring is volatile and drains on reset, so the status
here is the durable-until-reset read-out. Scope is servo-power only,
not a full PMU / SD / sensor rollup.

## Manual control

`POST /emotion`, `POST /look-at`, and `POST /reset` write into the
modifier pipeline through the `RemoteCommandModifier` in
[`stackchan-core`](https://github.com/andymai/stackchan-kai/tree/main/crates/stackchan-core/src/modifiers/remote_command.rs).
Each command takes effect on the next render tick.

### `POST /emotion`

```
$ curl -X POST http://stackchan.local/emotion \
       -H 'Content-Type: application/json' \
       -d '{"emotion":"happy","hold_ms":30000}'
```

| Field    | Type   | Required | Notes                                             |
|----------|--------|----------|---------------------------------------------------|
| emotion  | string | yes      | One of the wire strings in [`Emotion::wire_str`](https://github.com/andymai/stackchan-kai/blob/main/crates/stackchan-core/src/emotion.rs) (e.g. `neutral`, `happy`, `sleepy`, …) |
| hold_ms  | u32    | no       | Default 30 000. `0` is fire-and-forget.            |

The hold blocks autonomous emotion drivers (touch, IR, ambient,
battery, EmotionCycle) for `hold_ms`. Source recorded as
`OverrideSource::Remote`.

### `POST /look-at`

```
$ curl -X POST http://stackchan.local/look-at \
       -H 'Content-Type: application/json' \
       -d '{"pan_deg":12.0,"tilt_deg":-3.0,"hold_ms":30000}'
```

| Field    | Type | Required | Notes                                       |
|----------|------|----------|---------------------------------------------|
| pan_deg  | f32  | yes      | Same coordinate system as `motor.head_pose` |
| tilt_deg | f32  | yes      | "                                           |
| hold_ms  | u32  | no       | Default 30 000.                             |

The handler writes `mind.attention = Attention::Tracking { target }`.
`HeadFromAttention` and `GazeFromAttention` translate that into
motor + eye motion. While the hold is active, fresh tracking
observations from the camera don't stomp the operator's target.

### `POST /look-at-point`

```
$ curl -X POST http://stackchan.local/look-at-point \
       -H 'Content-Type: application/json' \
       -d '{"x":0.3,"y":0.1,"z":1.0}'
```

| Field    | Type | Required | Notes                                       |
|----------|------|----------|---------------------------------------------|
| x, y, z  | f32  | yes      | Point as seen from the head: `+x` right, `+y` up, `+z` forward. Only the direction counts, so any unit works. The origin gets `400`. |
| hold_ms  | u32  | no       | Default 30 000.                             |

### `POST /face-target`

For a face or object detector that runs on a different computer.

```
$ curl -X POST http://stackchan.local/face-target \
       -H 'Content-Type: application/json' \
       -d '{"x":-0.4,"y":0.2,"hold_ms":500}'
```

| Field    | Type | Required | Notes                                       |
|----------|------|----------|---------------------------------------------|
| x, y     | f32  | yes      | Point in the camera frame, `-1.0..=1.0`. `(0, 0)` is the center, `+x` is right, `+y` is down. |
| hold_ms  | u32  | no       | Default 30 000. Use a value a little longer than the time between two requests. |

### `POST /reset`

```
$ curl -X POST http://stackchan.local/reset
```

Empty body. Clears any active emotion or look-at hold; autonomous
behaviours resume on the next render tick.

### `POST /speak`

```
$ curl -X POST http://stackchan.local/speak \
       -H 'Content-Type: application/json' \
       -d '{"phrase":"wake_chirp"}'
```

| Field   | Type   | Required | Notes                                                  |
|---------|--------|----------|--------------------------------------------------------|
| phrase  | string | yes      | Catalog entry — see vocabulary below                   |
| locale  | string | no       | `"en"` (default) / `"ja"` — only meaningful for verbal phrases |

**Phrase vocabulary** (matches [`stackchan_core::voice::PhraseId`]):

| Wire string                     | Kind           | Notes                                            |
|---------------------------------|----------------|--------------------------------------------------|
| `wake_chirp`                    | SFX            | 100 ms / 1 kHz                                   |
| `pickup_chirp`                  | SFX            | Two-tone upward sweep                            |
| `startle_chirp`                 | SFX            | Sharp 4 kHz tone                                 |
| `low_battery_chirp`             | SFX            | Two-pulse 2 kHz alert                            |
| `camera_mode_entered_chirp`     | SFX            | Upward "doot-DEE"                                |
| `camera_mode_exited_chirp`      | SFX            | Downward "DEE-doot"                              |
| `greeting`                      | Verbal phrase  | en + ja PCM assets                               |
| `acknowledge_name`              | Verbal phrase  | en + ja PCM assets                               |
| `battery_low`                   | Verbal phrase  | en + ja PCM assets                               |

Fire-and-forget — the request returns `204 No Content` once the
utterance is queued; playback completes asynchronously. Operator-
driven calls land at `Priority::Normal`. Modifier-internal call
sites (low-battery alert, etc.) use elevated priority via the
firmware's `audio::try_dispatch_utterance` directly and can preempt
or evict an in-flight operator request.

`POST /speak` is gated by [auth](#auth) when a token is configured.

### `POST /pair`

```
$ curl -X POST http://stackchan.local/pair \
       -H 'Content-Type: application/json' \
       -d '{"duration_ms":30000}'
```

| Field        | Type    | Required | Notes                                                |
|--------------|---------|----------|------------------------------------------------------|
| duration_ms  | integer | no       | Pairing window length in ms; default 30 000          |

Opens an ESP-NOW pairing window for the given duration. While the
window is open, the avatar shows the `Decorator::Pairing` overlay
(concentric blue rings) and the firmware-side ESP-NOW receiver
accepts new peer registrations. The window times out automatically;
`POST /reset` closes it early.

`POST /pair` is gated by [auth](#auth) when a token is configured.

### `POST /volume`

```
$ curl -X POST http://stackchan.local/volume \
       -H 'Content-Type: application/json' \
       -d '{"level":75}'
```

| Field | Type | Required | Notes                                      |
|-------|------|----------|--------------------------------------------|
| level | u8   | yes      | Output volume as a percentile, `0..=100`.  |

Persistent — the new value is written atomically to
`/sd/STACKCHAN.RON` (same writeback path as `PUT /settings`) and
mirrored into the live `audio.volume_pct` field surfaced on
`GET /state`. The firmware then signals the audio task, which calls
`Aw88298::set_volume_db` with the linear-in-dB mapping (`0% → -36
dB`, `100% → 0 dB`). Persist-then-apply ordering: a failed SD write
leaves the amp at its current level instead of partially applying.

### `POST /mute`

```
$ curl -X POST http://stackchan.local/mute \
       -H 'Content-Type: application/json' \
       -d '{"muted":true}'
```

| Field | Type | Required | Notes                                                      |
|-------|------|----------|------------------------------------------------------------|
| muted | bool | yes      | `true` = mute output stage, `false` = un-mute.             |

Persistent. Mute is independent of volume so unmuting restores the
prior level — `volume = 0` is "audible but very quiet"; `muted =
true` is the actual-silence path.

### `POST /camera/mode`

```
$ curl -X POST http://stackchan.local/camera/mode \
       -H 'Content-Type: application/json' \
       -d '{"enabled":true}'
```

| Field   | Type | Required | Notes                                                |
|---------|------|----------|------------------------------------------------------|
| enabled | bool | yes      | `true` = LCD shows camera preview, `false` = avatar. |

Display-only — tracking still runs in either mode. Ephemeral (no
SD writeback); a power-cycle returns to avatar. Mirrored on the
BLE view service (`8a1c0041-…`).

### `POST /camera/capture`

```
$ curl -X POST http://stackchan.local/camera/capture
```

Empty body. Signals the camera task to write the latest QVGA
RGB565 frame to `/sd/CAPTURE.565` (320 × 240 × 2 = 153 600 bytes,
big-endian); each capture overwrites the previous file. Returns
`202 Accepted` immediately — the SD write happens asynchronously
and stalls render for ~200 ms during the SPI burst. Mirrored on
the BLE view service (`8a1c0042-…`).

`GET /camera/snapshot` sends the number of the stored photo in the
`X-Frame-Seq` header. The first photo after a boot is `1`, and `0` is
a photo from before the boot. To get the new photo, read the number
before the capture, and then fetch until the number is higher. The MCP
tool `take_photo` returns the number to wait for as `frame_seq`. When
the SD write fails, the number stays the same.

Decode example (Python):

```python
import numpy as np
raw = np.fromfile('CAPTURE.565', dtype='>u2').reshape(240, 320)
r = ((raw >> 11) & 0x1F) * 255 // 31
g = ((raw >>  5) & 0x3F) * 255 // 63
b = ((raw      ) & 0x1F) * 255 // 31
img = np.dstack([r, g, b]).astype('u1')
```

## Persistent config

The boot config lives at `/sd/STACKCHAN.RON` in the schema described
by [`stackchan-net`](https://github.com/andymai/stackchan-kai/tree/main/crates/stackchan-net).
The HTTP control plane round-trips it as JSON.

### `GET /settings`

```
$ curl http://stackchan.local/settings
{"wifi":{"ssid":"my-net","psk":"***","country":"US"},
 "mdns":{"hostname":"stackchan"},
 "time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]},
 "auth":{"token":"***"},
 "audio":{"volume_pct":50,"muted":false},
 "tracker":{"fov_h_deg":62.0,"fov_v_deg":49.0,"target_smoothing_alpha":1.0,
            "flip_x":false,"flip_y":false},
 "head":{"pan_trim_deg":0.0,"tilt_trim_deg":49.0},
 "appearance":{"palette":"","face_geometry":""}}
```

`appearance` pins a default look in the boot config: `palette`
(`default` / `dark` / `cute` / `dog`) and `face_geometry`
(`default` / `chibi` / `wide` / `sleepy`). Both default to an empty
string, meaning "not pinned" — the firmware falls back to the
neutral palette and default geometry. A non-empty value that isn't a
known wire name is rejected on load. The appearance block is a
**first-boot seed only**: it populates `/sd/RUNTIME.RON` when that
file is absent, but once an operator changes the look at runtime via
`POST /palette` / `POST /face-geometry`, `RUNTIME.RON` exists and wins
on subsequent boots.

`tracker` carries the operator-tunable subset of the firmware
tracker config: physical lens FOV (`fov_h_deg` / `fov_v_deg`),
EMA smoothing on the published target (`target_smoothing_alpha`,
`1.0` = pass-through, lower = more inertia), and centroid
orientation flips for non-standard mountings. Algorithm tuning
(P-gain, block thresholds, dead zones) stays compile-time. Changes
take effect on next boot — same as `mdns.hostname` / `time.*`.

`head` carries the per-unit zero-point trim seeded into the SCServo
driver at boot: `pan_trim_deg` / `tilt_trim_deg` are added to every
commanded pose at the driver edge to absorb the assembled module's
servo encoder offset (the tilt encoder zero sits well below physical
horizontal, ~49° on the reference unit). This is the durable per-unit
calibration; it is distinct from the per-session `POST /head/offsets`
correction, which is applied on top and persisted to `/sd/RUNTIME.RON`. Both default
to the firmware's compile-time `PAN_TRIM_DEG` / `TILT_TRIM_DEG` when the
`head` block is absent. Range: `[-90.0, 90.0]`. Changes take effect on
next boot — same as `tracker.*`.

`wifi.psk` and a non-empty `auth.token` are redacted to `***`.
On `PUT /settings`, the server treats either sentinel as **"keep
current value"** rather than overwriting with the literal
placeholder — so a `GET → mutate hostname → PUT` round trip
preserves the secrets. An empty `""` value still means "clear"
(open AP / no token); only the literal `"***"` triggers the
preserve substitution.

### `GET /settings/backup`

```
$ curl http://stackchan.local/settings/backup \
       -H 'Authorization: Bearer s3cret' > backup.json
```

Same body as `GET /settings`, but with the real `wifi.psk` and tokens,
so `PUT /settings` can restore it. The route needs a configured
`auth.token` and answers `401` without it.

### `PUT /settings`

```
$ curl -X PUT http://stackchan.local/settings \
       -H 'Content-Type: application/json' \
       -H 'Authorization: Bearer s3cret' \
       -d '{"wifi":{"ssid":"new-net","psk":"realkey","country":"US"},
            "mdns":{"hostname":"stackchan"},
            "time":{"tz":"UTC","sntp_servers":["pool.ntp.org"]},
            "auth":{"token":"s3cret"},
            "audio":{"volume_pct":50,"muted":false},
            "tracker":{"fov_h_deg":62.0,"fov_v_deg":49.0,"target_smoothing_alpha":1.0,
                       "flip_x":false,"flip_y":false},
            "head":{"pan_trim_deg":0.0,"tilt_trim_deg":49.0},
            "appearance":{"palette":"","face_geometry":""}}'
{"reboot_required":true}
```

The route needs a configured `auth.token` and answers `401` without it.
See [Auth](#auth) for how to set the first token.

To remove the token, send `auth.token = ""` (the explicit empty string,
not the `***` sentinel) with the current token in the `Authorization`
header. After that, `PUT /settings` answers `401` until you set a new
token on the SD card.

Operators using curl who only want to update one field can echo
the rest of the body back from `GET /settings` unchanged — the
`***` sentinels for `wifi.psk` and `auth.token` will be merged
against the persisted values rather than clobbering them.

Block-level merge: the required `wifi` / `mdns` / `time` blocks must
always be present, but any optional block (`auth`, `audio`,
`tracker`, `esp_now`, `behavior`, `head`, `appearance`) omitted from
the body keeps its currently-persisted value — a trimmed curl body
that only carries the required blocks can't wipe tracker
calibration, ESP-NOW keys, or per-unit head trim. A block that *is*
present replaces the persisted one wholesale, so partial edits
within a block still need the other fields of that block echoed back
from `GET /settings`. The dashboard does this for every block it
binds fields from.

The server validates the merged config with the same check that runs at
boot (rejects empty SSID, invalid country code, invalid hostname, empty
SNTP list, an ESP-NOW peer with a `pmk_hex` but no `lmk_hex`) and then
writes back atomically:
the new config goes to `/sd/STACKCHAN.NEW`, gets copied onto
`/sd/STACKCHAN.RON`, and the staging file is removed. Mid-write
power loss leaves the old file intact.

New values for `wifi.ssid` and `wifi.psk` apply at once: the firmware
drops the link and connects with the new credentials, so the client can
miss the answer. A new `auth.token` applies to the next request.

`reboot_required` is `true` when a changed block is read only at boot:
`mdns`, `time`, `tracker`, or `behavior`. Two more blocks need a restart,
but the flag does not report them: `head` and `esp_now`. A changed
`audio` block shows in `GET /state` at once, but the speaker keeps its
level until a restart. Use `POST /volume` and `POST /mute` for a live
change.

### Crafting a config offline

`just config` runs a host-only tool over the same
`stackchan-net::config` API the firmware validates with at boot, so a
file it accepts will load on device:

```
just config list                                         # accepted palette + face-geometry wire names
just config template --palette cute --face-geometry chibi > STACKCHAN.RON
just config validate STACKCHAN.RON                        # exits non-zero on a bad file
```

## Firmware update

### `POST /firmware/update`

The body is a signed SCFW image (layout in
[`stackchan-net::ota`](../crates/stackchan-net/src/ota.rs)) with at
most 4 MiB of payload. The device checks two signatures, Ed25519 and
SLH-DSA-SHA2-128s, against the public keys baked in at build time
(`STACKCHAN_OTA_PUBLIC_KEY`), and both must be valid. Then it writes the
payload to the OTA slot it isn't running, points `otadata` at that slot,
answers `200`, and reboots about 200 ms later.

| Code | Meaning |
|------|---------|
| 200  | Image verified and flashed; the device reboots into it |
| 400  | Truncated body or bad SCFW framing |
| 401  | Missing or wrong bearer token, or no `auth.token` configured |
| 403  | One or both signatures don't match the device's public keys |
| 409  | Another update is already in flight |
| 413  | Body larger than the 4 MiB payload cap plus framing |
| 500  | Flash write failed |
| 503  | Built without `STACKCHAN_OTA_PUBLIC_KEY` |

Signing happens on the host with `sc-ota`, wrapped by just recipes:

```
mkdir -p ~/.config/stackchan
just ota keygen ~/.config/stackchan/ota.key               # once; keep the key private
export STACKCHAN_OTA_PUBLIC_KEY=$(just ota pubkey ~/.config/stackchan/ota.key)
just fmr                                                  # first OTA-capable firmware goes on over USB
just ota-image ~/.config/stackchan/ota.key                # release build -> target/ota/stackchan-firmware.scfw
STACKCHAN_TOKEN=s3cret just ota-push stackchan.local
```

After the reboot the new image runs as a trial. If it panics within
60 seconds, the next boot marks its slot invalid and resets, and the
bootloader falls back to the previous slot. Once the window passes
without a panic, the slot is marked valid. `GET /health` reports the
running slot as `ota_slot` (`0` or `1`) and the trial state as
`ota_image` (`trial`, `confirmed`, or `unknown`). A hang that never
panics isn't rolled back; reflash over USB.

A device only accepts images signed by the key its running firmware
was built with, so keep `STACKCHAN_OTA_PUBLIC_KEY` exported for every
build. `just ota-image` refuses to run when it doesn't match the key.

A device whose firmware checks only the Ed25519 signature answers `400`
to these images. To move it to the current format, build with a new
`just ota pubkey` value and run `just fmr` once over USB. The key file
stays the same.

## Status codes

| Code | Where it shows up                                                  |
|------|---------------------------------------------------------------------|
| 200  | GET responses, dashboard, successful PUT                            |
| 202  | POST `/camera/capture` / `/restart` / `/factory-reset` on success   |
| 204  | POST `/emotion` / `/look-at` / `/reset` / `/volume` / `/mute` on success |
| 400  | Malformed JSON, missing required fields, unknown field, invalid emotion / phrase / locale, `volume.level > 100`, validation failure on PUT `/settings` |
| 401  | Missing or wrong bearer token, or no `auth.token` configured on a route that always needs one (see [Auth](#auth)) |
| 403  | POST `/firmware/update` signature mismatch                          |
| 404  | Path not in the matcher                                             |
| 405  | Method not allowed                                                  |
| 409  | POST `/firmware/update` while another update is in flight           |
| 413  | Request body exceeds `MAX_BODY_BYTES` (1024), or the OTA cap on POST `/firmware/update` |
| 431  | Headers exceed `REQUEST_BUF_BYTES` before `\r\n\r\n` is reached     |
| 500  | SD write failed during PUT `/settings`; flash write failed during POST `/firmware/update` |
| 503  | GET `/settings` with no SD or before the config snapshot is loaded; POST `/firmware/update` on a build without OTA |

Error responses have `Content-Type: text/plain` with a single-line
reason — operators triage from `defmt` boot logs, the HTTP body is
just a hint.

## Dashboard

`GET /` returns a self-contained HTML page embedded in the firmware
binary via `include_bytes!`. Vanilla DOM + `EventSource` + `fetch`,
no framework, no external CDN. The dashboard:

- Subscribes to `/state/stream` for live state.
- Has a button per emotion (POST `/emotion` with a 30 s hold).
- Renders pan/tilt sliders that POST `/look-at` on release.
- Volume slider (POST `/volume` with a 250 ms client-side debounce
  so dragging doesn't burn an SD write per pointer move) and a mute
  toggle (POST `/mute`).
- Loads `/settings` into an editable form; submits PUT `/settings`
  on save and surfaces the `reboot_required` hint via toast.

To customise it, edit the HTML in
[`crates/stackchan-firmware/src/net/dashboard.html`](https://github.com/andymai/stackchan-kai/tree/main/crates/stackchan-firmware/src/net/dashboard.html)
and re-flash. Embedding via `include_bytes!` instead of serving from
SD is intentional: the dashboard works on a card-less device.

## Auth

The token is stored in `auth.token` of the persisted config. The HTTP
handler reads it from an in-memory snapshot on every gated request, and
`PUT /settings` updates that snapshot, so a new token applies to the next
request. The default is an empty token. A request sends the token as
`Authorization: Bearer <token>`.

| Routes | `auth.token` is set | `auth.token` is empty |
|--------|---------------------|-----------------------|
| `PUT /settings`, `GET /settings/backup`, `POST /restart`, `POST /factory-reset`, `POST /firmware/update` | needs the token | answers `401` |
| All other `POST` routes | needs the token | needs no token |
| All other `GET` routes | needs no token | needs no token |

A gated route returns `401` for a missing or wrong token.

Compare is constant-time across the byte length so a co-located
attacker can't leak the token byte by byte through timing — though
on a LAN, network jitter dominates any sub-microsecond difference.

```
$ curl -X POST http://stackchan.local/emotion
HTTP/1.1 401 Unauthorized
unauthorized

$ curl -X POST http://stackchan.local/emotion \
       -H 'Authorization: Bearer s3cret' \
       -H 'Content-Type: application/json' \
       -d '{"emotion":"happy"}'
HTTP/1.1 204 No Content
```

To set the first token:

1. Turn off the robot and put the SD card in a computer.
2. Set the token in `STACKCHAN.RON`:

   ```ron
   auth: ( token: "s3cret" ),
   ```

3. Put the card back and turn on the robot.

After that, `PUT /settings` can change the token. Wi-Fi setup over
Bluetooth needs no HTTP token, and it does not set one.

The dashboard at `GET /` keeps the token in `localStorage` and asks for
it on a `401`. If the robot has no token, the dashboard shows how to set
the first one. When you save a new token in the Settings form, the
dashboard also puts it in `localStorage`, so it does not ask again.

## Security

What's covered:

- LAN scope (port 80 binds to `0.0.0.0`; reachable inside the
  network the device joined).
- Bearer-token gate on writes and on `GET /settings/backup`.
- PSK and auth-token redaction on `GET /settings`.
- Atomic SD writeback for `PUT /settings`.

What isn't:

- **No TLS.** Tokens cross the wire in cleartext. A network
  observer on the same broadcast domain can capture and replay.
- **No rate limiting.** A misconfigured client can hammer `401`s
  without throttling.
- **No replay protection.** A captured request can be re-sent.
- **No CSRF protection on the dashboard.** Any page on the same
  LAN that can fetch the dashboard can also drive writes through
  the operator's browser.

These are acceptable for a desktop toy on a trusted home LAN and
explicitly out of scope for v0.x. If you put Stack-chan on an
untrusted network, fence it off.

## Worker pool sizing

The HTTP layer spawns a fixed pool of worker tasks
(`HTTP_WORKER_COUNT` in
[`net/http.rs`](https://github.com/andymai/stackchan-kai/tree/main/crates/stackchan-firmware/src/net/http.rs)).
Each worker holds its own rx/tx buffers and accepts one connection
at a time. SSE and WebSocket subscribers occupy a worker for the
lifetime of the stream; ordinary GET / POST / PUT requests free the
worker on response close.

The pool has four workers, so four open streams use all of them. Then
the device refuses each new connection, the dashboard included, until
a stream closes. An open dashboard tab counts as one stream.

`SSE_MAX_SUBSCRIBERS` in
[`net/snapshot.rs`](https://github.com/andymai/stackchan-kai/tree/main/crates/stackchan-firmware/src/net/snapshot.rs)
caps the concurrent stream consumers. The two constants have the same
value — bumping concurrency requires raising both.

## Related

- [Behavior flags](behavior) — operator-visible fields persisted
  through `PUT /settings`.
- [Signal channels](signals) — the typed `Signal<…, T>` plumbing
  the render task drains before each `/state` snapshot; SSE uses
  `PubSubChannel` for multi-subscriber `/state/stream` fan-out.
- [Sidecar agent](sidecar) — the agent that lives outside the
  firmware and talks to it over HTTP.
- [Dance choreography](dance) — wire format for the `POST /dance`
  keyframe stream.
