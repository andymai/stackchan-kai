//! When the head servos hold their pose and when they go limp.
//!
//! The firmware head task asks [`TorqueGate`] what to do on each tick.
//! Two things make the head limp: operator sleep mode, and the idle
//! saver that `behavior.auto_torque_release_ms` turns on.

use crate::clock::Instant;
use crate::head::Pose;

/// What the head task does with the servos on one tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TorqueStep {
    /// Torque is on: write the pose.
    Command,
    /// Enable holding torque, then write the pose.
    Enable,
    /// Release holding torque.
    Release,
    /// Torque is off and stays off: leave the servos alone.
    Limp,
}

/// Tracks holding torque and decides the next [`TorqueStep`].
///
/// The gate asks for a torque change on every tick until the caller
/// reports it with [`Self::set_holding`], so a failed bus write gets a
/// retry on the next tick. The idle window starts again on each request
/// to enable torque, so the saver does not end the retries.
#[derive(Debug, Clone, Copy)]
pub struct TorqueGate {
    /// Idle window before the saver releases torque. `0` turns the
    /// saver off.
    idle_release_ms: u64,
    /// Whether the servos hold torque now.
    holding: bool,
    /// Pose seen on the previous tick.
    last_pose: Pose,
    /// Last tick with a pose change, with sleep mode on, or with a
    /// request to enable torque.
    last_active_at: Instant,
}

impl TorqueGate {
    /// Start with torque on, as the servo bring-up leaves it.
    #[must_use]
    pub const fn new(idle_release_ms: u64, now: Instant) -> Self {
        Self {
            idle_release_ms,
            holding: true,
            last_pose: Pose::NEUTRAL,
            last_active_at: now,
        }
    }

    /// Decide what to do with the servos on this tick.
    pub fn step(&mut self, pose: Pose, sleeping: bool, now: Instant) -> TorqueStep {
        if sleeping || pose != self.last_pose {
            self.last_active_at = now;
        }
        self.last_pose = pose;
        let idle_ms = now.saturating_duration_since(self.last_active_at);
        let idle = self.idle_release_ms > 0 && idle_ms >= self.idle_release_ms;
        let hold = !sleeping && !idle;
        match (hold, self.holding) {
            (true, true) => TorqueStep::Command,
            (true, false) => {
                self.last_active_at = now;
                TorqueStep::Enable
            }
            (false, true) => TorqueStep::Release,
            (false, false) => TorqueStep::Limp,
        }
    }

    /// Record a torque write that the servos accepted.
    pub const fn set_holding(&mut self, holding: bool) {
        self.holding = holding;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UP: Pose = Pose::new(0.0, 10.0);

    fn at(ms: u64) -> Instant {
        Instant::from_millis(ms)
    }

    /// Step the gate and accept the torque change that it asks for.
    fn drive(gate: &mut TorqueGate, pose: Pose, sleeping: bool, ms: u64) -> TorqueStep {
        let step = gate.step(pose, sleeping, at(ms));
        match step {
            TorqueStep::Enable => gate.set_holding(true),
            TorqueStep::Release => gate.set_holding(false),
            TorqueStep::Command | TorqueStep::Limp => {}
        }
        step
    }

    #[test]
    fn sleep_releases_torque_once_and_wake_enables_it() {
        let mut gate = TorqueGate::new(0, at(0));
        let steps = [false, true, true, true, false, false]
            .map(|sleeping| drive(&mut gate, Pose::NEUTRAL, sleeping, 20));
        assert_eq!(
            steps,
            [
                TorqueStep::Command,
                TorqueStep::Release,
                TorqueStep::Limp,
                TorqueStep::Limp,
                TorqueStep::Enable,
                TorqueStep::Command,
            ]
        );
    }

    #[test]
    fn pose_change_in_sleep_keeps_the_head_limp() {
        let mut gate = TorqueGate::new(0, at(0));
        drive(&mut gate, Pose::NEUTRAL, true, 20);
        assert_eq!(drive(&mut gate, UP, true, 40), TorqueStep::Limp);
    }

    #[test]
    fn failed_torque_write_is_retried() {
        let mut gate = TorqueGate::new(0, at(0));
        assert_eq!(gate.step(Pose::NEUTRAL, true, at(20)), TorqueStep::Release);
        assert_eq!(gate.step(Pose::NEUTRAL, true, at(40)), TorqueStep::Release);
        gate.set_holding(false);
        assert_eq!(gate.step(Pose::NEUTRAL, false, at(60)), TorqueStep::Enable);
        assert_eq!(gate.step(Pose::NEUTRAL, false, at(80)), TorqueStep::Enable);
    }

    #[test]
    fn failed_enable_is_retried_after_the_idle_window() {
        let mut gate = TorqueGate::new(100, at(0));
        assert_eq!(drive(&mut gate, UP, false, 20), TorqueStep::Command);
        assert_eq!(drive(&mut gate, UP, false, 120), TorqueStep::Release);
        for ms in (140..=1_000).step_by(20) {
            assert_eq!(gate.step(Pose::NEUTRAL, false, at(ms)), TorqueStep::Enable);
        }
        gate.set_holding(true);
        assert_eq!(
            drive(&mut gate, Pose::NEUTRAL, false, 1_020),
            TorqueStep::Command
        );
        assert_eq!(
            drive(&mut gate, Pose::NEUTRAL, false, 1_100),
            TorqueStep::Release
        );
    }

    #[test]
    fn idle_saver_releases_torque_until_the_pose_changes() {
        let mut gate = TorqueGate::new(1_000, at(0));
        assert_eq!(drive(&mut gate, UP, false, 100), TorqueStep::Command);
        assert_eq!(drive(&mut gate, UP, false, 1_099), TorqueStep::Command);
        assert_eq!(drive(&mut gate, UP, false, 1_100), TorqueStep::Release);
        assert_eq!(drive(&mut gate, UP, false, 9_000), TorqueStep::Limp);
        assert_eq!(
            drive(&mut gate, Pose::NEUTRAL, false, 9_020),
            TorqueStep::Enable
        );
        assert_eq!(
            drive(&mut gate, Pose::NEUTRAL, false, 9_040),
            TorqueStep::Command
        );
    }

    #[test]
    fn zero_window_turns_the_idle_saver_off() {
        let mut gate = TorqueGate::new(0, at(0));
        assert_eq!(
            drive(&mut gate, Pose::NEUTRAL, false, 86_400_000),
            TorqueStep::Command
        );
    }

    #[test]
    fn wake_lifts_the_head_and_restarts_the_idle_window() {
        let mut gate = TorqueGate::new(1_000, at(0));
        assert_eq!(drive(&mut gate, UP, false, 100), TorqueStep::Command);
        assert_eq!(drive(&mut gate, UP, false, 2_000), TorqueStep::Release);
        assert_eq!(drive(&mut gate, UP, true, 5_000), TorqueStep::Limp);
        assert_eq!(drive(&mut gate, UP, false, 5_020), TorqueStep::Enable);
        assert_eq!(drive(&mut gate, UP, false, 6_019), TorqueStep::Command);
        assert_eq!(drive(&mut gate, UP, false, 6_020), TorqueStep::Release);
    }
}
