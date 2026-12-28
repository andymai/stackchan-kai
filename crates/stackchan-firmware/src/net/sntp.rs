//! `SNTPv4` client task: queries one of `time.sntp_servers` on every
//! Wi-Fi link-up, decodes the transmit-timestamp seconds, and writes
//! the result into the BM8563 RTC.
//!
//! Re-syncs hourly while the link stays up, and sooner after a failed
//! sync.
//!
//! No external SNTP crate — the wire format is small (48 bytes per
//! direction, fixed layout per RFC 4330) and a hand-rolled
//! implementation avoids a feature-tangle dep.

use alloc::string::String;
use alloc::vec::Vec;
use core::net::SocketAddrV4;

use bm8563::{Bm8563, DateTime};
use embassy_futures::select::{Either, select};
use embassy_net::Stack;
use embassy_net::dns::DnsQueryType;
use embassy_net::udp::{PacketMetadata, RecvError, UdpSocket};
use embassy_time::{Duration, Timer, with_timeout};
use embedded_hal_async::i2c::I2c as AsyncI2c;
use esp_hal::rng::Rng;
use stackchan_net::sntp::{PACKET_LEN, Query, ReplyError, next_sync_delay_secs};

use super::wifi::{WIFI_LINK_WATCH, WifiLinkState};

/// UDP port that SNTP servers listen on and reply from.
const NTP_PORT: u16 = 123;

/// Per-server timeout. Each candidate gets this long to answer before
/// we move on to the next entry in `time.sntp_servers`.
const PER_SERVER_TIMEOUT_SECS: u64 = 5;

/// Concrete shared-I²C handle the firmware threads through every async
/// I²C consumer. Mirrors the alias `board::SharedI2c` but local to the
/// module so the spawn signature stays self-contained.
type SharedI2cBus = embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice<
    'static,
    embassy_sync::blocking_mutex::raw::NoopRawMutex,
    esp_hal::i2c::master::I2c<'static, esp_hal::Async>,
>;

/// Embassy task entry. Owns the dedicated UDP socket buffers + the
/// I²C handle for the BM8563 — both threaded in by `main.rs` at
/// task-spawn time.
#[embassy_executor::task]
pub async fn sntp_task(stack: Stack<'static>, rtc_bus: SharedI2cBus, servers: Vec<String>) -> ! {
    if servers.is_empty() {
        defmt::info!("sntp: no servers configured, idle");
        park_forever().await;
    }

    // Acquire the receiver before any await. `Watch::receiver()`
    // initialises the receiver's generation counter to the watch's
    // *current* generation; if `wifi_task` ever publishes between
    // task spawn and this line, that publish becomes invisible to a
    // subsequent `.changed().await`. The first read uses `.get()`
    // which returns the stored value (or waits for the first
    // publish) regardless of when this receiver was created.
    let Some(mut link) = WIFI_LINK_WATCH.receiver() else {
        defmt::error!("sntp: WIFI_LINK_WATCH receiver slot exhausted; parking");
        park_forever().await;
    };

    let mut rx_meta = [PacketMetadata::EMPTY; 4];
    let mut rx_buf = [0u8; 256];
    let mut tx_meta = [PacketMetadata::EMPTY; 4];
    let mut tx_buf = [0u8; 256];

    let mut bus = rtc_bus;
    let mut rtc = Bm8563::new(&mut bus);
    if let Err(e) = rtc.init().await {
        defmt::warn!(
            "sntp: BM8563 init failed ({}); continuing without RTC writes",
            defmt::Debug2Format(&e)
        );
    }

    // Seed with the current value (or wait for the first publish).
    let mut state = link.get().await;
    let mut failures: u32 = 0;
    loop {
        if !matches!(state, WifiLinkState::Connected) {
            state = link.changed().await;
            failures = 0;
            continue;
        }

        // Give DHCP a moment to settle once the link is up.
        // Without an assigned address the UDP socket can't
        // route the request.
        Timer::after(Duration::from_secs(1)).await;

        let mut socket =
            UdpSocket::new(stack, &mut rx_meta, &mut rx_buf, &mut tx_meta, &mut tx_buf);
        let synced = match socket.bind(0) {
            Ok(()) => try_sync_once(&stack, &socket, &servers, &mut rtc).await,
            Err(e) => {
                defmt::warn!("sntp: bind failed ({:?})", e);
                false
            }
        };
        socket.close();
        failures = if synced {
            0
        } else {
            failures.saturating_add(1)
        };

        let delay_secs = next_sync_delay_secs(failures);
        defmt::debug!("sntp: next sync in {=u32} s", delay_secs);
        let timer = Timer::after(Duration::from_secs(u64::from(delay_secs)));
        if let Either::Second(next) = select(timer, link.changed()).await {
            state = next;
            failures = 0;
        }
    }
}

/// Try each configured server in order until one answers within the
/// per-server timeout. Returns `true` if any answer landed and was
/// applied to the RTC. A failed RTC write ends the attempt, because
/// another server's answer cannot repair the I²C bus.
async fn try_sync_once<B: AsyncI2c>(
    stack: &Stack<'static>,
    socket: &UdpSocket<'_>,
    servers: &[String],
    rtc: &mut Bm8563<&mut B>,
) -> bool {
    for server in servers {
        let Some(target) = resolve(stack, server).await else {
            continue;
        };
        let endpoint = embassy_net::IpEndpoint::new(target.into(), NTP_PORT);

        let query = Query::new(SocketAddrV4::new(target, NTP_PORT), random_nonce());
        if let Err(e) = socket.send_to(&query.request(), endpoint).await {
            defmt::warn!("sntp: send to {=str} failed ({:?})", server.as_str(), e);
            continue;
        }

        match with_timeout(
            Duration::from_secs(PER_SERVER_TIMEOUT_SECS),
            receive_answer(socket, &query),
        )
        .await
        {
            Ok(Ok(unix_secs)) => {
                let dt = DateTime::from_unix_secs(unix_secs);
                match rtc.write_datetime(dt).await {
                    Ok(()) => {
                        defmt::info!(
                            "sntp: synced via {=str} -> {=u16}-{=u8:02}-{=u8:02} {=u8:02}:{=u8:02}:{=u8:02} UTC",
                            server.as_str(),
                            dt.year,
                            dt.month,
                            dt.day,
                            dt.hours,
                            dt.minutes,
                            dt.seconds,
                        );
                        return true;
                    }
                    Err(e) => {
                        defmt::warn!("sntp: BM8563 write failed ({})", defmt::Debug2Format(&e));
                        return false;
                    }
                }
            }
            Ok(Err(e)) => defmt::warn!(
                "sntp: unusable reply from {=str} ({})",
                server.as_str(),
                defmt::Debug2Format(&e)
            ),
            Err(_) => defmt::warn!(
                "sntp: timeout from {=str} after {=u64} s",
                server.as_str(),
                PER_SERVER_TIMEOUT_SECS
            ),
        }
    }
    false
}

/// Wait for the server's answer to `query`.
///
/// Drops each packet that is not the answer and keeps listening, so the
/// caller must put a limit on the wait.
async fn receive_answer(socket: &UdpSocket<'_>, query: &Query) -> Result<u32, ReplyError> {
    let mut buf = [0u8; PACKET_LEN];
    loop {
        let (n, meta) = match socket.recv_from(&mut buf).await {
            Ok(received) => received,
            Err(RecvError::Truncated) => {
                defmt::warn!("sntp: dropped a packet over {=usize} bytes", PACKET_LEN);
                continue;
            }
        };
        let embassy_net::IpAddress::Ipv4(sender) = meta.endpoint.addr;
        match query.check_reply(SocketAddrV4::new(sender, meta.endpoint.port), &buf[..n]) {
            Err(e) if e.is_stray() => defmt::warn!(
                "sntp: dropped a packet from {} ({})",
                meta.endpoint,
                defmt::Debug2Format(&e)
            ),
            answer => return answer,
        }
    }
}

/// Draw a query nonce from the hardware RNG.
fn random_nonce() -> u64 {
    let rng = Rng::new();
    u64::from(rng.random()) | (u64::from(rng.random()) << 32)
}

/// Resolve `host` to an IPv4 address via embassy-net's DHCP-supplied
/// resolvers. Logs and returns `None` on any DNS failure.
async fn resolve(stack: &Stack<'static>, host: &str) -> Option<embassy_net::Ipv4Address> {
    match stack.dns_query(host, DnsQueryType::A).await {
        Ok(addrs) => addrs
            .iter()
            .map(|a| match a {
                embassy_net::IpAddress::Ipv4(v4) => *v4,
            })
            .next(),
        Err(e) => {
            defmt::warn!("sntp: DNS lookup for {=str} failed ({:?})", host, e);
            None
        }
    }
}

/// Idle path for the no-servers configuration.
async fn park_forever() -> ! {
    loop {
        Timer::after(Duration::from_secs(3600)).await;
    }
}
