//! Feetech SCServo-backed [`HeadDriver`] for the StackChan pan/tilt servos.
//!
//! Two smart servos share a half-duplex TTL UART bus (UART1 on CoreS3 at
//! 1 Mbaud, TX=GPIO6, RX=GPIO7). Each servo is addressable by a 1-byte
//! ID — [`YAW_SERVO_ID`] for pan and [`PITCH_SERVO_ID`] for tilt. The
//! physical assembly is pre-wired by M5Stack's base, so this is a
//! solderless plug-in for standard Stack-chan units.
//!
//! This module owns the servo driver + per-axis servo math + the
//! inter-task [`Signal`] used to hand poses from the render task (which
//! runs the Modifier pipeline) to the 50 Hz head task. Smooth start-up
//! is handled by the firmware's boot-nod gesture in `main` rather than
//! an implicit ramp here — the gesture is the gentle-first-move.
//!
//! ## Wiring
//!
//! | Axis  | Servo ID | Mapping |
//! |-------|----------|---------|
//! | Pan   | 1 (yaw)     | `+pan_deg` → bigger step count |
//! | Tilt  | 2 (pitch)   | `+tilt_deg` → bigger step count |
//!
//! Invert a direction by flipping `PAN_DIRECTION` / `TILT_DIRECTION`
//! to `-1.0`. The sign-discovery step is the first bench-test with a
//! real unit; until then both default to `+1.0`.
//!
//! ## Calibration
//!
//! [`PAN_TRIM_DEG`] / [`TILT_TRIM_DEG`] are the per-unit trim defaults
//! applied at the driver edge: `commanded_pos = POSITION_CENTER +
//! direction * (pose.axis + axis_trim) * POSITION_PER_DEGREE`. They are
//! the compile-time fallback; [`ScsHead`] carries the live trim as
//! runtime fields seeded from the boot config (`head.pan_trim_deg` /
//! `head.tilt_trim_deg` in `STACKCHAN.RON`) via [`ScsHead::set_trims`],
//! so a unit can be re-calibrated over `PUT /settings` without a
//! reflash. A cold boot with no SD card falls back to the consts.

use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal};
use embassy_time::{Duration, with_timeout};
use embedded_io_async::{Read, Write};
use scservo::{POSITION_CENTER, POSITION_PER_DEGREE, Scservo};
use stackchan_core::{HeadDriver, Instant, Pose};

/// Time-bounded drain of the 6-byte Feetech status response.
/// Servos with Status Return Level = 2 send one after every write;
/// servos with Level = 0 stay silent, so an unbounded drain would
/// hang. 2 ms is comfortably longer than the ~60 µs transmission of
/// 6 bytes at 1 Mbaud plus the servo's own response latency.
const STATUS_DRAIN_TIMEOUT_MS: u64 = 2;

/// `SCServo` ID wired to the pan (yaw) servo, matching the old C++
/// firmware's convention.
pub const YAW_SERVO_ID: u8 = 1;
/// `SCServo` ID wired to the tilt (pitch) servo.
pub const PITCH_SERVO_ID: u8 = 2;

/// Pan direction sign: +1.0 if the servo turns the head right for
/// positive step counts; -1.0 if it's wired inverted.
const PAN_DIRECTION: f32 = 1.0;
/// Tilt direction sign: +1.0 if the servo nods the head up for positive
/// step counts; -1.0 otherwise.
const TILT_DIRECTION: f32 = 1.0;

/// Per-unit pan trim, in degrees. Positive = head points rightward at
/// commanded NEUTRAL. Zero until bench-measured on a real unit.
pub const PAN_TRIM_DEG: f32 = 0.0;
/// Per-unit tilt trim, in degrees. Positive = head aims up at NEUTRAL.
/// Combines two corrections:
///
/// - **Encoder offset (~+44°):** the pitch servo's internal encoder
///   zero (raw=512) sits ~44° below physical horizontal on this unit.
/// - **Anti-droop bias (~+5°):** without a small upward over-command,
///   `cmd=0` lands at gravity-rest (head visibly drooping ~1° below
///   level). Adding ~5° pushes the motor's goal high enough to overcome
///   the front-heavy gravity load and hold the head visibly tilted up
///   when idle. Bench data: `cmd=+5°` produced actual ≈ +5 raw counts
///   above rest, so this bias keeps the motor outside its dead-band.
///
/// Cleaner long-term: write the SCSCL Position Correction register
/// (EEPROM `0x1F`) and add a counterweight; re-measure with
/// `examples/tilt_freewheel.rs`.
pub const TILT_TRIM_DEG: f32 = 49.0;

/// Move-time sent with every `WritePos`. `SCServo` servos interpolate
/// internally over this many milliseconds, smoothing out the 50 Hz
/// step commands we send.
const MOVE_TIME_MS: u16 = 20;

/// Move-speed parameter sent with every `WritePos`. `0` means "use time
/// control" (see [`MOVE_TIME_MS`]).
const MOVE_SPEED: u16 = 0;

/// Commanded-pose signal: render task → head task.
///
/// The render task calls [`Signal::signal`] with the latest
/// `avatar.head_pose` after each modifier pass; the head task drains
/// it via [`Signal::try_take`] on every tick (and holds the prior pose
/// if nothing new is pending).
pub static POSE_SIGNAL: Signal<CriticalSectionRawMutex, Pose> = Signal::new();

/// Observed-pose signal: head task → render task.
///
/// The head task reads the servos' live position at ~1 Hz and signals
/// the result back here; the render task consumes via `try_take` and
/// writes to `avatar.head_pose_actual`. Used for feedback logging +
/// future gaze-compensation work. Signal semantics: latest wins, no
/// backlog.
pub static HEAD_POSE_ACTUAL_SIGNAL: Signal<CriticalSectionRawMutex, Pose> = Signal::new();

/// Operator-supplied head zero-point correction.
///
/// Layered on top of the per-unit head trim ([`PAN_TRIM_DEG`] /
/// [`TILT_TRIM_DEG`], overridable from the boot config via
/// [`ScsHead::set_trims`]): the trim absorbs the per-unit servo
/// encoder offset (a durable property of the assembled module);
/// `OFFSETS` absorbs day-of mounting / cabling differences that an
/// operator wants to dial in live. These offsets persist in the
/// SD-backed `RuntimeStore` (`/sd/RUNTIME.RON`) and are restored on
/// boot; the trim persists separately in `/sd/STACKCHAN.RON`.
pub static OFFSETS_SIGNAL: Signal<CriticalSectionRawMutex, HeadOffsets> = Signal::new();

/// Operator-supplied head zero-point correction; latched in the head
/// task between [`OFFSETS_SIGNAL`] updates. Defaults to zero on both
/// axes (identical to v0.1.0 behaviour).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HeadOffsets {
    /// Pan (yaw) correction in degrees. `+` = head shifted right of
    /// the modifier-commanded value.
    pub yaw_offset_deg: f32,
    /// Tilt (pitch) correction in degrees. `+` = head shifted up
    /// from the modifier-commanded value.
    pub tilt_offset_deg: f32,
}

impl From<stackchan_net::http_command::HeadOffsets> for HeadOffsets {
    fn from(o: stackchan_net::http_command::HeadOffsets) -> Self {
        Self {
            yaw_offset_deg: o.yaw_offset_deg,
            tilt_offset_deg: o.tilt_offset_deg,
        }
    }
}

impl HeadOffsets {
    /// Apply this offset to a commanded pose, returning the
    /// servo-bound pose. Pure addition — no clamping; the `SCServo`
    /// driver clamps to mechanical range further down.
    #[must_use]
    pub fn apply(&self, pose: Pose) -> Pose {
        Pose::new(
            pose.pan_deg + self.yaw_offset_deg,
            pose.tilt_deg + self.tilt_offset_deg,
        )
    }
}

/// Cached current offsets, mirrored from [`OFFSETS_SIGNAL`] each
/// time the head task drains the signal.
///
/// The HTTP `GET /head/offsets` route reads this back so an operator
/// can confirm the live value without round-tripping through the
/// modifier pipeline.
pub static OFFSETS_CACHE: embassy_sync::blocking_mutex::Mutex<
    CriticalSectionRawMutex,
    core::cell::Cell<HeadOffsets>,
> = embassy_sync::blocking_mutex::Mutex::new(core::cell::Cell::new(HeadOffsets {
    yaw_offset_deg: 0.0,
    tilt_offset_deg: 0.0,
}));

/// Read the most recently applied head offsets. Cheap — non-blocking
/// `Cell::get` under the critical-section mutex.
#[must_use]
pub fn current_offsets() -> HeadOffsets {
    OFFSETS_CACHE.lock(core::cell::Cell::get)
}

#[cfg(test)]
mod head_offsets_tests {
    use super::*;

    #[test]
    fn apply_adds_each_axis_independently() {
        let offsets = HeadOffsets {
            yaw_offset_deg: 1.5,
            tilt_offset_deg: -2.0,
        };
        let out = offsets.apply(Pose::new(10.0, 5.0));
        assert!((out.pan_deg - 11.5).abs() < f32::EPSILON);
        assert!((out.tilt_deg - 3.0).abs() < f32::EPSILON);
    }

    #[test]
    fn default_is_identity() {
        let offsets = HeadOffsets::default();
        let pose = Pose::new(7.0, -3.0);
        let out = offsets.apply(pose);
        assert!((out.pan_deg - pose.pan_deg).abs() < f32::EPSILON);
        assert!((out.tilt_deg - pose.tilt_deg).abs() < f32::EPSILON);
    }
}

#[cfg(test)]
mod trim_tests {
    use super::*;
    use scservo::Scservo;

    /// A `Write` sink that drops everything — enough to construct an
    /// `ScsHead` so the trim-field accessors can be exercised on host.
    struct NullWrite;

    impl embedded_io_async::ErrorType for NullWrite {
        type Error = core::convert::Infallible;
    }

    impl Write for NullWrite {
        async fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
            Ok(buf.len())
        }
    }

    #[test]
    fn position_for_uses_supplied_trim() {
        let neutral = ScsHead::<NullWrite>::position_for(0.0, 0.0, PAN_DIRECTION);
        let trimmed = ScsHead::<NullWrite>::position_for(0.0, 10.0, PAN_DIRECTION);
        let direct = ScsHead::<NullWrite>::position_for(10.0, 0.0, PAN_DIRECTION);
        assert_eq!(trimmed, direct);
        assert_ne!(trimmed, neutral);
    }

    #[test]
    fn deg_for_inverts_position_for_with_trim() {
        let trim = 49.0;
        let pos = ScsHead::<NullWrite>::position_for(12.0, trim, TILT_DIRECTION);
        let back = ScsHead::<NullWrite>::deg_for(pos, trim, TILT_DIRECTION);
        assert!((back - 12.0).abs() < 1.0, "round-trip drift: {back}");
    }

    #[test]
    fn new_seeds_compile_default_trims() {
        let head = ScsHead::new(Scservo::new(NullWrite));
        assert!((head.pan_trim_deg - PAN_TRIM_DEG).abs() < f32::EPSILON);
        assert!((head.tilt_trim_deg - TILT_TRIM_DEG).abs() < f32::EPSILON);
    }

    #[test]
    fn set_trims_overrides_defaults() {
        let mut head = ScsHead::new(Scservo::new(NullWrite));
        head.set_trims(2.0, 45.0);
        assert!((head.pan_trim_deg - 2.0).abs() < f32::EPSILON);
        assert!((head.tilt_trim_deg - 45.0).abs() < f32::EPSILON);
    }
}

/// Feetech SCServo-backed head driver.
pub struct ScsHead<W> {
    /// Underlying `SCServo` protocol driver on the UART bus.
    bus: Scservo<W>,
    /// Per-unit pan trim in degrees, seeded from [`PAN_TRIM_DEG`] and
    /// overridable from the boot config via [`Self::set_trims`].
    pan_trim_deg: f32,
    /// Per-unit tilt trim in degrees, seeded from [`TILT_TRIM_DEG`] and
    /// overridable from the boot config via [`Self::set_trims`].
    tilt_trim_deg: f32,
}

impl<W: Write> ScsHead<W> {
    /// Wrap an [`Scservo`] bus driver, seeding the per-unit trims to the
    /// compile-time [`PAN_TRIM_DEG`] / [`TILT_TRIM_DEG`] defaults. The
    /// caller is responsible for configuring the UART baud rate
    /// (1 Mbaud for SCS defaults). Use [`Self::set_trims`] to apply a
    /// boot-config override once the SD config is loaded.
    #[must_use]
    pub const fn new(bus: Scservo<W>) -> Self {
        Self {
            bus,
            pan_trim_deg: PAN_TRIM_DEG,
            tilt_trim_deg: TILT_TRIM_DEG,
        }
    }

    /// Override the per-unit pan / tilt trims from the boot config.
    /// Applied after construction (and after the boot-nod gesture) once
    /// `/sd/STACKCHAN.RON` has been parsed; takes effect on the next
    /// `set_pose` / `read_pose`.
    pub const fn set_trims(&mut self, pan_trim_deg: f32, tilt_trim_deg: f32) {
        self.pan_trim_deg = pan_trim_deg;
        self.tilt_trim_deg = tilt_trim_deg;
    }

    /// Borrow the wrapped bus mutably. Needed by firmware `main` to
    /// issue `ping` + boot-nod commands before handing the driver to
    /// the head task.
    pub const fn bus_mut(&mut self) -> &mut Scservo<W> {
        &mut self.bus
    }

    /// Convert one axis angle (deg) into a servo step count, applying
    /// trim and direction. Clamps defensively to 0..=1023.
    fn position_for(angle_deg: f32, trim_deg: f32, direction: f32) -> u16 {
        let effective = (angle_deg + trim_deg) * direction;
        let offset = effective * POSITION_PER_DEGREE;
        let raw = f32::from(POSITION_CENTER) + offset;
        let clamped = raw.clamp(0.0, 1023.0);
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to [0, 1023] above, safely fits u16"
        )]
        let pos = clamped as u16;
        pos
    }

    /// Inverse of [`Self::position_for`]: convert a live servo step
    /// count back into degrees in the same reference frame the caller
    /// commanded. Used by the 1 Hz position poll.
    fn deg_for(position: u16, trim_deg: f32, direction: f32) -> f32 {
        // `direction` is a ±1.0 const today; belt-and-suspenders check
        // against a future refactor that makes it runtime-configurable,
        // because a 0.0 would silently return ±inf here rather than an
        // out-of-range Pose that later clamps cleanly.
        debug_assert!(
            direction.is_finite() && direction != 0.0,
            "direction must be a non-zero finite sign; a 0.0 would make deg_for return ±inf"
        );
        let offset = f32::from(position) - f32::from(POSITION_CENTER);
        let effective = offset / POSITION_PER_DEGREE;
        // Inverse direction + trim from `position_for`.
        (effective / direction) - trim_deg
    }
}

impl<U: Read + Write> ScsHead<U> {
    /// Enable or disable holding torque on both servos. Sleep mode and
    /// the auto-torque-release idle saver release it so the head goes
    /// limp and the motors' standing draw drops. Errors on the first
    /// failing write — the caller logs + continues so a transient
    /// glitch doesn't reboot the binary.
    ///
    /// # Errors
    /// Returns the transport error on the first failing write.
    pub async fn set_torque(&mut self, enabled: bool) -> Result<(), scservo::Error<U::Error>> {
        self.bus.write_torque_enable(YAW_SERVO_ID, enabled).await?;
        self.drain_status().await;
        self.bus
            .write_torque_enable(PITCH_SERVO_ID, enabled)
            .await?;
        self.drain_status().await;
        Ok(())
    }

    /// Drain the 6-byte status response after a write so it doesn't
    /// pile up in the UART RX FIFO and corrupt the periodic `read_pose`
    /// readback. Silent servos (Status Return Level = 0) make the drain
    /// hang, so it's time-bounded.
    async fn drain_status(&mut self) {
        let _ = with_timeout(
            Duration::from_millis(STATUS_DRAIN_TIMEOUT_MS),
            self.bus.drain_write_status(),
        )
        .await;
    }

    /// Read the live position of both servos, return a `Pose` in the
    /// same commanded-reference-frame as `set_pose` inputs. Useful for
    /// feedback logging + the future `EyeGaze` modifier.
    ///
    /// # Errors
    /// Returns the transport error on the first failing read; the
    /// caller typically logs + continues rather than treating this as
    /// fatal.
    pub async fn read_pose(&mut self) -> Result<Pose, scservo::Error<U::Error>> {
        let pan_pos = self.bus.read_position(YAW_SERVO_ID).await?;
        let tilt_pos = self.bus.read_position(PITCH_SERVO_ID).await?;
        let pan_deg = Self::deg_for(pan_pos, self.pan_trim_deg, PAN_DIRECTION);
        let tilt_deg = Self::deg_for(tilt_pos, self.tilt_trim_deg, TILT_DIRECTION);
        Ok(Pose::new(pan_deg, tilt_deg))
    }
}

impl<U: Read + Write> HeadDriver for ScsHead<U> {
    type Error = scservo::Error<U::Error>;

    async fn set_pose(&mut self, pose: Pose, _now: Instant) -> Result<(), Self::Error> {
        let pan_pos = Self::position_for(pose.pan_deg, self.pan_trim_deg, PAN_DIRECTION);
        let tilt_pos = Self::position_for(pose.tilt_deg, self.tilt_trim_deg, TILT_DIRECTION);
        self.bus
            .write_position(YAW_SERVO_ID, pan_pos, MOVE_TIME_MS, MOVE_SPEED)
            .await?;
        self.drain_status().await;
        self.bus
            .write_position(PITCH_SERVO_ID, tilt_pos, MOVE_TIME_MS, MOVE_SPEED)
            .await?;
        self.drain_status().await;
        Ok(())
    }
}
