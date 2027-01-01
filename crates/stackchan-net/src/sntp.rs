//! SNTP queries, reply checks, and schedule for the firmware's clock
//! sync.
//!
//! The firmware task owns the UDP socket and the RTC. The rules that
//! decide if a packet answers the query and carries a usable time, and
//! when the next query goes out, stay here for the host CI test path.

use core::net::SocketAddrV4;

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

/// First second (UTC) of the day of the build, from `build.rs`. Cargo can
/// reuse an older build of this crate, and then the day is older too. The
/// `just` recipes for the firmware set `SOURCE_DATE_EPOCH` to prevent this.
const BUILD_DAY_UNIX_SECS: u32 =
    match u32::from_str_radix(env!("STACKCHAN_BUILD_DAY_UNIX_SECS"), 10) {
        Ok(secs) => secs,
        Err(_) => panic!("the build day does not fit in 32 bits; correct SOURCE_DATE_EPOCH"),
    };

/// Reasons a received packet gives no usable time.
#[derive(Debug, Clone, Copy, thiserror::Error, PartialEq, Eq)]
pub enum ReplyError {
    /// The packet came from a different address or port than the
    /// server's.
    #[error("the packet did not come from the server")]
    WrongSender,
    /// Fewer than [`PACKET_LEN`] bytes.
    #[error("fewer than {PACKET_LEN} bytes")]
    TooShort,
    /// Originate timestamp is not the value that the query sent.
    #[error("the originate timestamp is not the one of the query")]
    WrongOriginate,
    /// Mode field is not `4` (server). Carries the received mode.
    #[error("mode {0} is not a server reply")]
    NotServer(u8),
    /// Leap indicator is `3`: the server's own clock is not
    /// synchronized.
    #[error("the clock of the server is not synchronized")]
    Unsynchronized,
    /// Stratum is outside `1..=15`. `0` is a kiss-o'-death packet.
    #[error("stratum {0} is not in 1..=15")]
    InvalidStratum(u8),
    /// Transmit timestamp is zero, which RFC 4330 defines as "not
    /// available".
    #[error("no transmit timestamp")]
    NoTimestamp,
    /// The date is before the day of the build, so the clock of the
    /// server is wrong. Carries the Unix seconds.
    #[error("the date (Unix time {0}) is before the build of the firmware")]
    BeforeBuild(i64),
}

impl ReplyError {
    /// `true` when nothing shows that the packet is the server's answer
    /// to this query. The real answer can still arrive, so the client
    /// keeps listening.
    #[must_use]
    pub const fn is_stray(self) -> bool {
        matches!(
            self,
            Self::WrongSender | Self::TooShort | Self::WrongOriginate
        )
    }
}

/// One query to one server.
///
/// The nonce goes out as the transmit timestamp, and a server copies it
/// into the originate timestamp of its reply. A sender that cannot read
/// the query must guess the nonce to have its packet accepted.
#[derive(Debug, Clone, Copy)]
pub struct Query {
    /// Address and port that the query goes to.
    server: SocketAddrV4,
    /// Transmit timestamp of the query, as sent on the wire.
    nonce: [u8; 8],
}

impl Query {
    /// Start a query to `server`. Use a new random `nonce` each time.
    #[must_use]
    pub const fn new(server: SocketAddrV4, nonce: u64) -> Self {
        Self {
            server,
            nonce: nonce.to_be_bytes(),
        }
    }

    /// Build the `SNTPv4` request packet.
    #[must_use]
    pub fn request(&self) -> [u8; PACKET_LEN] {
        let mut packet = [0u8; PACKET_LEN];
        packet[0] = 0b0010_0011; // LI=0, VN=4, Mode=3 (client)
        packet[40..48].copy_from_slice(&self.nonce);
        packet
    }

    /// Read the transmit time from `packet` as Unix seconds.
    ///
    /// # Errors
    ///
    /// Returns a [`ReplyError`] when `packet` is not the answer to this
    /// query, when RFC 4330 §5 tells a client to discard it, or when its
    /// date is before the build of the firmware.
    pub fn check_reply(&self, sender: SocketAddrV4, packet: &[u8]) -> Result<u32, ReplyError> {
        if sender != self.server {
            return Err(ReplyError::WrongSender);
        }
        if packet.len() < PACKET_LEN {
            return Err(ReplyError::TooShort);
        }
        if packet[24..32] != self.nonce {
            return Err(ReplyError::WrongOriginate);
        }
        let mode = packet[0] & 0b111;
        if mode != 4 {
            return Err(ReplyError::NotServer(mode));
        }
        if packet[0] >> 6 == 3 {
            return Err(ReplyError::Unsynchronized);
        }
        let stratum = packet[1];
        if !(1..=15).contains(&stratum) {
            return Err(ReplyError::InvalidStratum(stratum));
        }
        let ntp_secs = u32::from_be_bytes([packet[40], packet[41], packet[42], packet[43]]);
        if ntp_secs == 0 {
            return Err(ReplyError::NoTimestamp);
        }
        let unix_secs = ntp_to_unix(ntp_secs);
        u32::try_from(unix_secs)
            .ok()
            .filter(|secs| *secs >= BUILD_DAY_UNIX_SECS)
            .ok_or(ReplyError::BeforeBuild(unix_secs))
    }
}

/// Unix seconds for the seconds field of an NTP timestamp.
///
/// RFC 4330 §3: the field starts again at 0 in 2036. With its top bit
/// set, the date is in 1968..2036, and without it in 2036..2104.
fn ntp_to_unix(ntp_secs: u32) -> i64 {
    let first_era = ntp_secs >> 31 == 1;
    let era_start = if first_era { 0 } else { 1_i64 << 32 };
    era_start + i64::from(ntp_secs) - i64::from(NTP_TO_UNIX_EPOCH_DELTA)
}

/// Seconds to wait before the next query, after `failures` failed syncs
/// in a row.
///
/// Doubles from 30 s up to one hour, so a robot on a network without
/// internet access does not send a query to each server every 30 s.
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
    use core::net::Ipv4Addr;

    use super::*;

    /// Unix seconds for 2026-01-01 00:00:00 UTC.
    const NEW_YEAR_2026: u32 = 1_767_225_600;
    /// Unix seconds for 2035-01-01 00:00:00 UTC.
    const NEW_YEAR_2035: u32 = 2_051_222_400;
    const NONCE: u64 = 0x0123_4567_89AB_CDEF;
    const SERVER: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 1), 123);

    fn query() -> Query {
        Query::new(SERVER, NONCE)
    }

    /// Reply that echoes [`NONCE`] as its originate timestamp.
    fn reply(leap: u8, mode: u8, stratum: u8, ntp_secs: u32) -> [u8; PACKET_LEN] {
        let mut packet = [0u8; PACKET_LEN];
        packet[0] = (leap << 6) | (4 << 3) | mode;
        packet[1] = stratum;
        packet[24..32].copy_from_slice(&NONCE.to_be_bytes());
        packet[40..44].copy_from_slice(&ntp_secs.to_be_bytes());
        packet
    }

    fn good_reply() -> [u8; PACKET_LEN] {
        reply(0, 4, 2, NEW_YEAR_2035 + NTP_TO_UNIX_EPOCH_DELTA)
    }

    #[test]
    fn request_carries_the_nonce_as_transmit_timestamp() {
        let packet = query().request();
        assert_eq!(packet[0], 0x23);
        assert_eq!(packet[1..40], [0u8; 39]);
        assert_eq!(packet[40..48], NONCE.to_be_bytes());
    }

    #[test]
    fn synchronized_server_reply_gives_unix_seconds() {
        let ntp = NEW_YEAR_2035 + NTP_TO_UNIX_EPOCH_DELTA;
        for (leap, stratum) in [(0, 1), (1, 2), (2, 15)] {
            assert_eq!(
                query().check_reply(SERVER, &reply(leap, 4, stratum, ntp)),
                Ok(NEW_YEAR_2035)
            );
        }
    }

    #[test]
    fn timestamp_after_the_2036_era_change_still_decodes() {
        assert_eq!(
            query().check_reply(SERVER, &reply(0, 4, 2, 1)),
            Ok(2_085_978_497)
        );
    }

    #[test]
    fn reply_from_another_sender_is_stray() {
        let other_host = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 9), 123);
        let other_port = SocketAddrV4::new(*SERVER.ip(), 1_123);
        for sender in [other_host, other_port] {
            assert_eq!(
                query().check_reply(sender, &good_reply()),
                Err(ReplyError::WrongSender)
            );
        }
        assert!(ReplyError::WrongSender.is_stray());
    }

    #[test]
    fn reply_with_another_originate_timestamp_is_stray() {
        for index in 24..32 {
            let mut packet = good_reply();
            packet[index] ^= 1;
            assert_eq!(
                query().check_reply(SERVER, &packet),
                Err(ReplyError::WrongOriginate),
                "byte {index}"
            );
        }
        assert!(ReplyError::WrongOriginate.is_stray());
    }

    #[test]
    fn short_reply_is_stray() {
        assert_eq!(
            query().check_reply(SERVER, &good_reply()[..PACKET_LEN - 1]),
            Err(ReplyError::TooShort)
        );
        assert!(ReplyError::TooShort.is_stray());
    }

    #[test]
    fn good_reply_after_stray_packets_gives_the_time() {
        let query = query();
        let mut forged = reply(0, 4, 2, 1);
        forged[24..32].fill(0);
        let mut forged_kiss = forged;
        forged_kiss[1] = 0;
        let other_host = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 9), 123);
        let received: [(SocketAddrV4, &[u8]); 5] = [
            (SERVER, &forged),
            (SERVER, &forged_kiss),
            (SERVER, &forged[..4]),
            (other_host, &good_reply()),
            (SERVER, &good_reply()),
        ];

        let answer = received
            .iter()
            .map(|(sender, packet)| query.check_reply(*sender, packet))
            .find(|result| !result.is_err_and(ReplyError::is_stray));
        assert_eq!(answer, Some(Ok(NEW_YEAR_2035)));
    }

    #[test]
    fn kiss_of_death_reply_is_an_answer_without_a_time() {
        let mut packet = reply(3, 4, 0, 0);
        packet[12..16].copy_from_slice(b"RATE");
        assert_eq!(
            query().check_reply(SERVER, &packet),
            Err(ReplyError::Unsynchronized)
        );
        packet[0] = 0b0010_0100;
        assert_eq!(
            query().check_reply(SERVER, &packet),
            Err(ReplyError::InvalidStratum(0))
        );
    }

    #[test]
    fn replies_without_a_usable_time_are_rejected() {
        let ntp = NEW_YEAR_2035 + NTP_TO_UNIX_EPOCH_DELTA;
        for (packet, expected) in [
            (reply(0, 3, 2, ntp), ReplyError::NotServer(3)),
            (reply(3, 4, 2, ntp), ReplyError::Unsynchronized),
            (reply(0, 4, 16, ntp), ReplyError::InvalidStratum(16)),
            (reply(0, 4, 2, 0), ReplyError::NoTimestamp),
        ] {
            assert_eq!(query().check_reply(SERVER, &packet), Err(expected));
            assert!(!expected.is_stray(), "{expected:?}");
        }
    }

    #[test]
    fn date_before_the_build_is_refused() {
        // 1970-01-01, 2020-01-01, and the last second before the build day.
        for unix_secs in [0, 1_577_836_800, BUILD_DAY_UNIX_SECS - 1] {
            let packet = reply(0, 4, 2, unix_secs + NTP_TO_UNIX_EPOCH_DELTA);
            let expected = ReplyError::BeforeBuild(i64::from(unix_secs));
            assert_eq!(query().check_reply(SERVER, &packet), Err(expected));
            assert!(!expected.is_stray());
        }
    }

    #[test]
    fn date_before_1970_is_not_a_date_after_2104() {
        // 1968-01-20 03:14:08, the start of the first NTP era for RFC 4330.
        for ntp_secs in [0x8000_0000, NTP_TO_UNIX_EPOCH_DELTA - 1] {
            let unix_secs = i64::from(ntp_secs) - i64::from(NTP_TO_UNIX_EPOCH_DELTA);
            assert_eq!(
                query().check_reply(SERVER, &reply(0, 4, 2, ntp_secs)),
                Err(ReplyError::BeforeBuild(unix_secs))
            );
        }
        assert_eq!(
            query().check_reply(SERVER, &reply(0, 4, 2, 0x7FFF_FFFF)),
            Ok(4_233_462_143)
        );
    }

    #[test]
    fn date_on_the_build_day_is_accepted() {
        const { assert!(BUILD_DAY_UNIX_SECS > NEW_YEAR_2026) };
        for unix_secs in [BUILD_DAY_UNIX_SECS, BUILD_DAY_UNIX_SECS + 86_399] {
            let packet = reply(0, 4, 2, unix_secs.wrapping_add(NTP_TO_UNIX_EPOCH_DELTA));
            assert_eq!(query().check_reply(SERVER, &packet), Ok(unix_secs));
        }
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
