//! Wi-Fi station-mode task with offline-first retry + soft reconfig.
//!
//! Owns the [`WifiController`] for the duration of the firmware run.
//! On boot, checks the SSID from [`stackchan_net::WifiConfig`] — an
//! empty value means "no Wi-Fi configured", and the task parks. BLE
//! runs on such a boot, and its provisioning service restarts the
//! device after it stores an SSID. With a non-empty SSID the task
//! configures station mode, attempts to connect, and on disconnection
//! retries with exponential backoff.
//!
//! Soft reconfig: when [`WIFI_RECONFIG`] fires (from HTTP `PUT
//! /settings`), the task drops the current link, swaps creds, and
//! re-enters the connect loop, so the user sees only a brief link
//! blip.

use alloc::string::String;
use core::sync::atomic::{AtomicBool, Ordering};

use embassy_futures::select::{Either, select};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_sync::watch::Watch;
use embassy_time::{Duration, Timer};
use esp_radio::wifi::{
    ClientConfig, InternalWifiError, ModeConfig, WifiController, WifiError, WifiEvent,
};

/// Number of independent receivers the [`WIFI_LINK_WATCH`] supports.
///
/// Active consumers today: SNTP, `agent_sidecar`, `audio_debug`,
/// `voicevox` — four. The pool carries four slots of headroom so the
/// next consumer wired in doesn't silently fall through the
/// `WIFI_LINK_WATCH.receiver()` `None` branch and disable itself
/// with no diagnostic. Each slot is one generation
/// counter, so the cost of over-provisioning is bytes, not
/// behaviour. Bump again if the active count ever crosses eight.
pub const WIFI_LINK_WATCH_RECEIVERS: usize = 8;

/// Public link-state watch — downstream tasks (SNTP, `voicevox`, …)
/// take a receiver each and loop on `.changed()` to gate their own
/// work.
///
/// Was a `Signal<…, WifiLinkState>` until 2026-05; embassy's `Signal`
/// stores only one waker, so two tasks awaiting the same `Signal`
/// race — whichever registers second overwrites the first task's
/// waker, and the first task starves until something else wakes it.
/// In practice that meant either SNTP never time-synced or mDNS never
/// advertised, depending on spawn order. `Watch` is the multi-consumer
/// equivalent: each receiver tracks its own last-seen generation, so
/// every consumer wakes on every transition.
pub static WIFI_LINK_WATCH: Watch<
    CriticalSectionRawMutex,
    WifiLinkState,
    WIFI_LINK_WATCH_RECEIVERS,
> = Watch::new();

/// Latched "link has been up at least once" flag.
///
/// Set the first time [`wifi_task`] observes a [`WifiLinkState::Connected`]
/// transition; never cleared. Used by the HTTP worker pool to gate
/// each worker's first accept call without consuming a
/// [`WIFI_LINK_WATCH`] receiver slot per worker.
pub static LINK_READY: AtomicBool = AtomicBool::new(false);

/// Soft-reconfig signal — replace the active Wi-Fi credentials.
///
/// Producer: HTTP `PUT /settings` (after a successful SD writeback).
/// The wifi task is the single consumer; new values overwrite older
/// pending ones (latest-wins) before the task actually picks them up,
/// which is the right semantics if a user retries rapidly.
pub static WIFI_RECONFIG: Signal<CriticalSectionRawMutex, WifiCreds> = Signal::new();

/// Credentials handed to [`WIFI_RECONFIG`].
#[derive(Clone, Debug)]
pub struct WifiCreds {
    /// SSID. Empty string means "park; wait for a non-empty value".
    pub ssid: String,
    /// Pre-shared key. Empty for an open AP.
    pub psk: String,
}

/// Coarse-grained Wi-Fi link state. Published on every transition.
#[derive(Clone, Copy, Debug, defmt::Format)]
pub enum WifiLinkState {
    /// No SSID configured, or the controller is currently between
    /// connect attempts.
    Disconnected,
    /// Connect attempt in progress.
    Connecting,
    /// Joined the AP. The DHCP lease + IP assignment happen in the
    /// embassy-net runner task once the link is up.
    Connected,
}

/// Backoff schedule for connect retries. Saturates at the last entry.
const RETRY_BACKOFF_MS: [u64; 5] = [1_000, 2_000, 5_000, 10_000, 30_000];

/// Wait before the next `set_config` while the radio still ends a
/// connect attempt.
const SET_CONFIG_RETRY_MS: u64 = 200;

/// Wi-Fi station task entry point. Owns the [`WifiController`] for
/// the firmware lifetime. Empty SSID parks on [`WIFI_RECONFIG`] —
/// the avatar runs offline-first.
///
/// The task never returns: the embassy-net runner shares a
/// `WifiDevice` borrowed from the same controller, and dropping the
/// controller would null its backing radio state. On any setup
/// error we log and park rather than `return`.
#[embassy_executor::task]
pub async fn wifi_task(
    mut controller: WifiController<'static>,
    initial_ssid: String,
    initial_psk: String,
) -> ! {
    let mut creds = WifiCreds {
        ssid: initial_ssid,
        psk: initial_psk,
    };
    // `controller.start_async()` is one-shot per radio lifetime. Track
    // whether we've called it so a fresh boot with an empty SSID
    // doesn't start the radio until the first valid creds arrive
    // (saving idle airtime), and a re-provisioning doesn't try to
    // start it twice.
    let mut started = false;

    loop {
        if creds.ssid.trim().is_empty() {
            defmt::info!("wifi: no SSID configured, idle");
            WIFI_LINK_WATCH.sender().send(WifiLinkState::Disconnected);
            creds = WIFI_RECONFIG.wait().await;
            continue;
        }

        let client_cfg = ClientConfig::default()
            .with_ssid(creds.ssid.clone())
            .with_password(creds.psk.clone());
        match controller.set_config(&ModeConfig::Client(client_cfg)) {
            Ok(()) => {}
            Err(WifiError::InternalError(InternalWifiError::State)) => {
                defmt::warn!(
                    "wifi: radio still busy with a connect attempt; set_config again in {=u64} ms",
                    SET_CONFIG_RETRY_MS
                );
                Timer::after(Duration::from_millis(SET_CONFIG_RETRY_MS)).await;
                if let Some(newer) = WIFI_RECONFIG.try_take() {
                    creds = newer;
                }
                continue;
            }
            Err(e) => {
                defmt::error!(
                    "wifi: set_config rejected ({}); waiting for new credentials",
                    defmt::Debug2Format(&e)
                );
                WIFI_LINK_WATCH.sender().send(WifiLinkState::Disconnected);
                creds = WIFI_RECONFIG.wait().await;
                continue;
            }
        }
        if !started {
            if let Err(e) = controller.start_async().await {
                defmt::error!(
                    "wifi: start_async failed ({}); parking",
                    defmt::Debug2Format(&e)
                );
                park_forever().await;
            }
            started = true;
        }

        let next_creds = run_connect_loop(&mut controller, creds.ssid.as_str()).await;
        creds = next_creds;
    }
}

/// Sleeps forever without dropping the caller's stack — used by
/// `wifi_task`'s unrecoverable error paths (where `start_async`
/// itself failed). The embassy-net runner borrows the `WifiDevice`
/// from the controller this task owns, so returning would null the
/// runner's backing state and trip a `LoadProhibited` exception.
async fn park_forever() -> ! {
    loop {
        Timer::after(Duration::from_secs(3600)).await;
    }
}

/// Connect / reconnect loop with exponential backoff *and* reconfig
/// handling. Returns the new credentials when [`WIFI_RECONFIG`] fires;
/// the caller (`wifi_task`) re-applies them via `set_config` and
/// re-enters this loop.
async fn run_connect_loop(controller: &mut WifiController<'static>, ssid: &str) -> WifiCreds {
    let mut backoff_idx: usize = 0;
    loop {
        defmt::info!("wifi: connecting to ssid={=str}", ssid);
        WIFI_LINK_WATCH.sender().send(WifiLinkState::Connecting);

        let connect_outcome = select(controller.connect_async(), WIFI_RECONFIG.wait()).await;
        match connect_outcome {
            Either::First(Ok(())) => {
                defmt::info!("wifi: connected");
                crate::event_log::record(crate::event_log::Kind::Lifecycle, "wifi: connected");
                WIFI_LINK_WATCH.sender().send(WifiLinkState::Connected);
                LINK_READY.store(true, Ordering::Release);
                backoff_idx = 0;

                let live_outcome = select(
                    controller.wait_for_event(WifiEvent::StaDisconnected),
                    WIFI_RECONFIG.wait(),
                )
                .await;
                match live_outcome {
                    Either::First(()) => {
                        defmt::warn!("wifi: link dropped; reconnecting");
                        crate::event_log::record(
                            crate::event_log::Kind::Warn,
                            "wifi: link dropped",
                        );
                        WIFI_LINK_WATCH.sender().send(WifiLinkState::Disconnected);
                    }
                    Either::Second(new_creds) => {
                        defmt::info!(
                            "wifi: reconfig while connected (new ssid={=str})",
                            new_creds.ssid.as_str()
                        );
                        // Best-effort disconnect before returning the
                        // new creds: connect_async at the top of the
                        // outer loop will reset the controller state
                        // even if this fails, so a stuck disconnect
                        // shouldn't strand the reconfig request.
                        let _ = controller.disconnect_async().await;
                        WIFI_LINK_WATCH.sender().send(WifiLinkState::Disconnected);
                        return new_creds;
                    }
                }
            }
            Either::First(Err(e)) => {
                let backoff_ms = RETRY_BACKOFF_MS[backoff_idx];
                defmt::warn!(
                    "wifi: connect failed ({}); retry in {=u64} ms",
                    defmt::Debug2Format(&e),
                    backoff_ms
                );
                WIFI_LINK_WATCH.sender().send(WifiLinkState::Disconnected);

                let wait_outcome = select(
                    Timer::after(Duration::from_millis(backoff_ms)),
                    WIFI_RECONFIG.wait(),
                )
                .await;
                match wait_outcome {
                    Either::First(()) => {
                        if backoff_idx + 1 < RETRY_BACKOFF_MS.len() {
                            backoff_idx += 1;
                        }
                    }
                    Either::Second(new_creds) => {
                        defmt::info!(
                            "wifi: reconfig during backoff (new ssid={=str})",
                            new_creds.ssid.as_str()
                        );
                        return new_creds;
                    }
                }
            }
            Either::Second(new_creds) => {
                defmt::info!(
                    "wifi: reconfig during connect attempt (new ssid={=str})",
                    new_creds.ssid.as_str()
                );
                // The radio goes on with the connect attempt after the
                // future is dropped, and refuses `set_config` until the
                // attempt ends. `disconnect_async` returns early when
                // the link is not up, so stop the attempt with the
                // plain call.
                if let Err(e) = controller.disconnect() {
                    defmt::warn!(
                        "wifi: could not stop the connect attempt ({})",
                        defmt::Debug2Format(&e)
                    );
                }
                return new_creds;
            }
        }
    }
}
