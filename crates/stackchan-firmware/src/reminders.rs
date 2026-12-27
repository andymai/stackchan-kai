//! In-memory reminder/timer scheduler.
//!
//! Holds a [`ReminderList`] of pending entries. Each entry pairs a
//! fire deadline (milliseconds since boot) with a [`ScheduledAction`] —
//! either a baked phrase to play or a named motion to run. A 1 Hz embassy task drains due entries and
//! dispatches each through the same control-plane signals that HTTP,
//! MCP, and ESP-NOW use, so the audio + motion paths stay uniform.
//!
//! ## Why monotonic, not wall-clock
//!
//! Wall-clock-based reminders need an SNTP-synced RTC, calendar
//! arithmetic, and a story for what happens when the clock is
//! corrected mid-flight. Monotonic deadlines (boot-relative) sidestep
//! all of that for the v0.2.0 MVP — operators schedule "in N seconds"
//! reminders, not absolute calendar times. A wall-clock variant can
//! ship as a follow-up that reuses this scheduler with a converter on
//! the input side.
//!
//! ## Persistence
//!
//! None — the list lives in RAM and resets on reboot. Reminders are
//! short-horizon by definition (5-day cap); the operator-tooling
//! cost of re-arming after a reboot is acceptable.

use alloc::sync::Arc;
use core::cell::RefCell;

use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_time::{Duration, Instant, Ticker};
use heapless::Vec;
use stackchan_core::RemoteCommand;
use stackchan_core::voice::{Locale, Priority};
use stackchan_net::reminders::ReminderList;
pub use stackchan_net::reminders::{
    CreateRequest, MAX_REMINDER_HORIZON_SECS, MAX_REMINDERS, Reminder, ReminderError,
    ScheduledAction,
};

use crate::net::http::{DANCE_SCRIPT_SIGNAL, enqueue_remote_command};

/// Tick cadence for the dispatcher task. 1 Hz — operator-facing
/// reminders don't need sub-second precision and a slower poll keeps
/// the firmware's idle power floor low.
const REMINDER_TICK: Duration = Duration::from_secs(1);

/// Shared reminder list. The dispatcher task and the HTTP/MCP create
/// paths both touch this static; the critical-section mutex covers
/// the brief in/out moments without any await.
static REMINDERS: Mutex<CriticalSectionRawMutex, RefCell<ReminderList>> =
    Mutex::new(RefCell::new(ReminderList::new()));

/// Insert a reminder. Returns the assigned id, or a typed error.
///
/// # Errors
///
/// See [`ReminderList::add`].
pub fn add_reminder(now: Instant, req: CreateRequest) -> Result<u32, ReminderError> {
    REMINDERS.lock(|cell| cell.borrow_mut().add(now.as_millis(), req))
}

/// Remove the reminder with `id`. Returns `true` if a matching entry
/// was found and dropped, `false` otherwise (caller surfaces a 404).
pub fn cancel_reminder(id: u32) -> bool {
    REMINDERS.lock(|cell| cell.borrow_mut().cancel(id))
}

/// Snapshot the current reminder list. Allocates a fresh `Vec` so
/// the caller can hold it across awaits without keeping the mutex.
#[must_use]
pub fn list_reminders() -> Vec<Reminder, MAX_REMINDERS> {
    REMINDERS.lock(|cell| cell.borrow().entries().clone())
}

/// Embassy task — drains due reminders at `REMINDER_TICK` cadence
/// and dispatches each through its action-appropriate channel.
/// `Speak` rides the same `REMOTE_COMMAND_QUEUE` that HTTP / MCP /
/// ESP-NOW speak paths use; `PlayMotion` signals the dance player
/// directly. [`REMINDER_BURST_SPACING_MS`] keeps simultaneously-due
/// motions apart.
#[embassy_executor::task]
pub async fn reminders_task() {
    defmt::info!(
        "reminders: dispatcher up (cap={=usize}, horizon={=u64}s)",
        MAX_REMINDERS,
        MAX_REMINDER_HORIZON_SECS,
    );
    let mut ticker = Ticker::every(REMINDER_TICK);
    loop {
        ticker.next().await;
        let now_ms = Instant::now().as_millis();
        let due = REMINDERS.lock(|cell| cell.borrow_mut().drain_due(now_ms));
        for r in due {
            match r.action {
                ScheduledAction::Speak(phrase) => {
                    defmt::info!(
                        "reminders: firing id={=u32} speak={:?}",
                        r.id,
                        defmt::Debug2Format(&phrase),
                    );
                    enqueue_remote_command(RemoteCommand::Speak {
                        phrase,
                        locale: Locale::En,
                        priority: Priority::Normal,
                    });
                }
                ScheduledAction::PlayMotion(motion) => {
                    defmt::info!(
                        "reminders: firing id={=u32} motion={:?}",
                        r.id,
                        defmt::Debug2Format(&motion),
                    );
                    DANCE_SCRIPT_SIGNAL.signal(Arc::new(motion.script()));
                }
            }
            embassy_time::Timer::after(embassy_time::Duration::from_millis(
                REMINDER_BURST_SPACING_MS,
            ))
            .await;
        }
    }
}

/// Spacing between back-to-back reminder fires when several land
/// due in the same tick. `DANCE_SCRIPT_SIGNAL` keeps only the latest
/// script, so without a pause the first of two motions would never
/// start. Sized comfortably above the 33 ms render cadence, because the
/// render task takes the script once per frame.
const REMINDER_BURST_SPACING_MS: u64 = 100;
