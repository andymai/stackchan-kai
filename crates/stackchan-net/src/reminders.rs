//! Pending-reminder list for the firmware's reminder scheduler.
//!
//! The firmware holds one [`ReminderList`] behind a mutex, stamps each
//! call with its boot clock, and dispatches the entries that
//! [`ReminderList::drain_due`] returns.

use heapless::Vec;
use stackchan_core::motion::NamedMotion;
use stackchan_core::voice::PhraseId;

/// Maximum simultaneous reminders. 16 is well beyond plausible
/// operator use (a desk-toy isn't a calendar) and bounded enough to
/// keep the static buffer small.
pub const MAX_REMINDERS: usize = 16;

/// Cap on the seconds-from-now operators can schedule.
///
/// Five days is generous for any legitimate desk-toy reminder; the
/// cap exists to surface accidental "fire in 31536000 seconds"
/// inputs as a validation error rather than a silent five-year-
/// from-now sleep.
pub const MAX_REMINDER_HORIZON_SECS: u64 = 5 * 24 * 60 * 60;

/// What happens when a [`Reminder`] fires.
///
/// Adding a new variant requires updating the firmware's
/// `render_reminders_json` so the operator-facing JSON surfaces a
/// recognisable discriminator field, plus the dispatcher's match arm
/// in its `reminders_task`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduledAction {
    /// Play a baked phrase through the speech path on fire.
    Speak(PhraseId),
    /// Play a canonical one-shot motion (greet / nod / shake / laugh)
    /// through the dance-player path on fire.
    PlayMotion(NamedMotion),
}

/// One scheduled reminder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reminder {
    /// Stable identifier returned by `create_reminder` /
    /// `schedule_motion` and consumed by `cancel_reminder`.
    pub id: u32,
    /// Boot-relative time at which the reminder fires, in milliseconds.
    pub deadline_ms: u64,
    /// What to do when the deadline passes.
    pub action: ScheduledAction,
}

/// Operator-supplied creation request. Validated into a [`Reminder`]
/// by [`ReminderList::add`] before insertion.
#[derive(Debug, Clone, Copy)]
pub struct CreateRequest {
    /// Seconds from `now` until the reminder should fire. Must be
    /// `> 0` and `<= MAX_REMINDER_HORIZON_SECS`.
    pub fire_in_secs: u64,
    /// What the dispatcher does when the reminder fires.
    pub action: ScheduledAction,
}

/// Validation errors surfaced to the HTTP / MCP edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReminderError {
    /// `fire_in_secs == 0`. Use `speak` for fire-now playback.
    NotInTheFuture,
    /// `fire_in_secs` exceeded [`MAX_REMINDER_HORIZON_SECS`].
    HorizonExceeded,
    /// The reminder list is full.
    QueueFull,
}

/// Pending reminders plus the id counter.
#[derive(Debug)]
pub struct ReminderList {
    /// Pending entries, in no particular order.
    entries: Vec<Reminder, MAX_REMINDERS>,
    /// Id for the next reminder. Wraps at `u32::MAX`.
    next_id: u32,
}

impl Default for ReminderList {
    fn default() -> Self {
        Self::new()
    }
}

impl ReminderList {
    /// Empty list. The first reminder gets id 1.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
            next_id: 1,
        }
    }

    /// Insert a reminder. Returns the assigned id, or a typed error. A
    /// refused request uses no id.
    ///
    /// # Errors
    ///
    /// - [`ReminderError::NotInTheFuture`] if `fire_in_secs == 0`.
    /// - [`ReminderError::HorizonExceeded`] if `fire_in_secs` is past
    ///   the advertised cap.
    /// - [`ReminderError::QueueFull`] if the list is full.
    pub fn add(&mut self, now_ms: u64, req: CreateRequest) -> Result<u32, ReminderError> {
        if req.fire_in_secs == 0 {
            return Err(ReminderError::NotInTheFuture);
        }
        if req.fire_in_secs > MAX_REMINDER_HORIZON_SECS {
            return Err(ReminderError::HorizonExceeded);
        }
        let id = self.next_id;
        self.entries
            .push(Reminder {
                id,
                deadline_ms: now_ms + req.fire_in_secs * 1000,
                action: req.action,
            })
            .map_err(|_| ReminderError::QueueFull)?;
        self.next_id = id.wrapping_add(1);
        Ok(id)
    }

    /// Remove the reminder with `id`. Returns `true` if a matching
    /// entry was found and dropped.
    pub fn cancel(&mut self, id: u32) -> bool {
        self.entries
            .iter()
            .position(|r| r.id == id)
            .is_some_and(|idx| {
                self.entries.swap_remove(idx);
                true
            })
    }

    /// Pending reminders.
    #[must_use]
    pub const fn entries(&self) -> &Vec<Reminder, MAX_REMINDERS> {
        &self.entries
    }

    /// Remove and return every reminder with a deadline at or before
    /// `now_ms`, earliest deadline first.
    #[must_use]
    pub fn drain_due(&mut self, now_ms: u64) -> Vec<Reminder, MAX_REMINDERS> {
        let mut due: Vec<Reminder, MAX_REMINDERS> = Vec::new();
        let mut i = 0;
        while i < self.entries.len() {
            if self.entries[i].deadline_ms <= now_ms {
                let r = self.entries.swap_remove(i);
                let _ = due.push(r);
            } else {
                i += 1;
            }
        }
        due.sort_unstable_by_key(|r| (r.deadline_ms, r.id));
        due
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "test-only: unwrap asserts that a valid request is accepted"
)]
mod tests {
    use super::*;

    /// Request that fires after `secs`.
    fn after(secs: u64) -> CreateRequest {
        CreateRequest {
            fire_in_secs: secs,
            action: ScheduledAction::Speak(PhraseId::WakeChirp),
        }
    }

    #[test]
    fn drain_returns_due_only() {
        let mut list = ReminderList::new();
        let id = list.add(0, after(1)).unwrap();
        list.add(0, after(60)).unwrap();

        let due = list.drain_due(2_000);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].id, id);
        assert_eq!(list.entries().len(), 1);
    }

    #[test]
    fn drain_returns_the_earliest_deadline_first() {
        let mut list = ReminderList::new();
        let far = list.add(0, after(60)).unwrap();
        let third = list.add(900, after(5)).unwrap();
        let second = list.add(400, after(5)).unwrap();
        let first = list.add(100, after(5)).unwrap();

        let ids: Vec<u32, MAX_REMINDERS> = list.drain_due(6_000).iter().map(|r| r.id).collect();
        assert_eq!(ids, [first, second, third]);
        assert_eq!(list.entries()[0].id, far);
    }

    #[test]
    fn drain_returns_equal_deadlines_in_creation_order() {
        let mut list = ReminderList::new();
        list.add(0, after(1)).unwrap();
        let early = list.add(0, after(5)).unwrap();
        let late = list.add(0, after(5)).unwrap();
        assert_eq!(list.drain_due(1_000).len(), 1);

        let ids: Vec<u32, MAX_REMINDERS> = list.drain_due(5_000).iter().map(|r| r.id).collect();
        assert_eq!(ids, [early, late]);
    }

    #[test]
    fn add_rejects_zero_horizon() {
        let mut list = ReminderList::new();
        assert_eq!(list.add(0, after(0)), Err(ReminderError::NotInTheFuture));
    }

    #[test]
    fn add_rejects_horizon_above_cap() {
        let mut list = ReminderList::new();
        assert_eq!(
            list.add(0, after(MAX_REMINDER_HORIZON_SECS + 1)),
            Err(ReminderError::HorizonExceeded)
        );
    }

    #[test]
    fn cancel_returns_false_for_unknown_id() {
        assert!(!ReminderList::new().cancel(9999));
    }

    #[test]
    fn cancel_removes_matching_id() {
        let mut list = ReminderList::new();
        let id = list.add(0, after(30)).unwrap();
        assert!(list.cancel(id));
        assert!(list.entries().is_empty());
        assert!(!list.cancel(id));
    }

    #[test]
    fn add_to_a_full_list_uses_no_id() {
        let mut list = ReminderList::new();
        let mut newest = 0;
        for _ in 0..MAX_REMINDERS {
            newest = list.add(0, after(30)).unwrap();
        }
        assert_eq!(list.add(0, after(30)), Err(ReminderError::QueueFull));
        assert!(list.cancel(newest));
        assert_eq!(list.add(0, after(30)), Ok(newest + 1));
    }
}
