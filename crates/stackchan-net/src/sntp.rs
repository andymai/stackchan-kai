//! SNTP reply checks and query schedule for the firmware's clock sync.
//!
//! The firmware task owns the UDP socket and the RTC. The rules that
//! decide if a reply carries a usable time, and when the next query
//! goes out, stay here for the host CI test path.

/// Length of an SNTP packet without extension fields (RFC 4330 §4).
pub const PACKET_LEN: usize = 48;

/// Seconds between the NTP epoch (1900-01-01) and the Unix epoch
/// (1970-01-01).
const NTP_TO_UNIX_EPOCH_DELTA: u32 = 2_208_988_800;

/// Wait after a successful sync. The BM8563's stock crystal drifts less
/// than 30 s per day, so one query per hour is enough.
const RESYNC_INTERVAL_SECS: u32 = 3_600;

/// Wait after the first failed sync.
const FIRST_RETRY_SECS: u32 = 30;

/// Reasons a server reply carries no usable time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyError {
    /// Fewer than [`PACKET_LEN`] bytes.
    TooShort,
    /// Mode field is not `4` (server). Carries the received mode.
    NotServer(u8),
    /// Leap indicator is `3`: the server's own clock is not
    /// synchronized.
    Unsynchronized,
    /// Stratum is outside `1..=15`. `0` is a kiss-o'-death packet.
    InvalidStratum(u8),
    /// Transmit timestamp is zero, which RFC 4330 defines as "not
    /// available".
    NoTimestamp,
}

/// Read the server's transmit time from `reply` as Unix seconds.
///
/// # Errors
///
/// Returns a [`ReplyError`] when RFC 4330 §5 tells a client to discard
/// the reply.
pub fn parse_reply(reply: &[u8]) -> Result<u32, ReplyError> {
    if reply.len() < PACKET_LEN {
        return Err(ReplyError::TooShort);
    }
    let mode = reply[0] & 0b111;
    if mode != 4 {
        return Err(ReplyError::NotServer(mode));
    }
    if reply[0] >> 6 == 3 {
        return Err(ReplyError::Unsynchronized);
    }
    let stratum = reply[1];
    if !(1..=15).contains(&stratum) {
        return Err(ReplyError::InvalidStratum(stratum));
    }
    let ntp_secs = u32::from_be_bytes([reply[40], reply[41], reply[42], reply[43]]);
    if ntp_secs == 0 {
        return Err(ReplyError::NoTimestamp);
    }
    Ok(ntp_secs.wrapping_sub(NTP_TO_UNIX_EPOCH_DELTA))
}

/// Seconds to wait before the next query, after `failures` failed syncs
/// in a row.
///
/// Doubles from [`FIRST_RETRY_SECS`] up to [`RESYNC_INTERVAL_SECS`], so
/// a robot on a network without internet access does not send a query to
/// each server every 30 s.
#[must_use]
pub fn next_sync_delay_secs(failures: u32) -> u32 {
    let Some(doublings) = failures.checked_sub(1) else {
        return RESYNC_INTERVAL_SECS;
    };
    FIRST_RETRY_SECS
        .saturating_mul(2_u32.saturating_pow(doublings))
        .min(RESYNC_INTERVAL_SECS)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unix seconds for 2026-01-01 00:00:00 UTC.
    const NEW_YEAR_2026: u32 = 1_767_225_600;

    fn reply(leap: u8, mode: u8, stratum: u8, ntp_secs: u32) -> [u8; PACKET_LEN] {
        let mut packet = [0u8; PACKET_LEN];
        packet[0] = (leap << 6) | (4 << 3) | mode;
        packet[1] = stratum;
        packet[40..44].copy_from_slice(&ntp_secs.to_be_bytes());
        packet
    }

    #[test]
    fn synchronized_server_reply_gives_unix_seconds() {
        let ntp = NEW_YEAR_2026 + NTP_TO_UNIX_EPOCH_DELTA;
        for (leap, stratum) in [(0, 1), (1, 2), (2, 15)] {
            assert_eq!(
                parse_reply(&reply(leap, 4, stratum, ntp)),
                Ok(NEW_YEAR_2026)
            );
        }
    }

    #[test]
    fn timestamp_after_the_2036_era_change_still_decodes() {
        assert_eq!(parse_reply(&reply(0, 4, 2, 1)), Ok(2_085_978_497));
    }

    #[test]
    fn kiss_of_death_reply_is_rejected() {
        let mut packet = reply(3, 4, 0, 0);
        packet[12..16].copy_from_slice(b"RATE");
        assert_eq!(parse_reply(&packet), Err(ReplyError::Unsynchronized));
        packet[0] = 0b0010_0100;
        assert_eq!(parse_reply(&packet), Err(ReplyError::InvalidStratum(0)));
    }

    #[test]
    fn replies_without_a_usable_time_are_rejected() {
        let ntp = NEW_YEAR_2026 + NTP_TO_UNIX_EPOCH_DELTA;
        for (packet, expected) in [
            (reply(0, 3, 2, ntp), ReplyError::NotServer(3)),
            (reply(3, 4, 2, ntp), ReplyError::Unsynchronized),
            (reply(0, 4, 16, ntp), ReplyError::InvalidStratum(16)),
            (reply(0, 4, 2, 0), ReplyError::NoTimestamp),
        ] {
            assert_eq!(parse_reply(&packet), Err(expected));
        }
    }

    #[test]
    fn short_reply_is_rejected() {
        let packet = reply(0, 4, 2, NEW_YEAR_2026);
        assert_eq!(
            parse_reply(&packet[..PACKET_LEN - 1]),
            Err(ReplyError::TooShort)
        );
    }

    #[test]
    fn synced_clock_waits_an_hour() {
        assert_eq!(next_sync_delay_secs(0), 3_600);
    }

    #[test]
    fn failed_syncs_back_off_to_the_hourly_rate() {
        let delays: Vec<u32> = (1..=9).map(next_sync_delay_secs).collect();
        assert_eq!(delays, [30, 60, 120, 240, 480, 960, 1_920, 3_600, 3_600]);
        assert_eq!(next_sync_delay_secs(u32::MAX), 3_600);
    }
}
