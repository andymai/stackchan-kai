//! BM8563 RTC writer for Claude Desktop time-sync messages.
//!
//! The Hardware Buddy protocol's `{"time":[epoch_secs,
//! tz_offset_secs]}` message is the desktop telling the device "set
//! your wall clock to this." The reference protocol guarantees one
//! such message per connect, and the desktop's time authority is
//! independent of SNTP — operators may choose to point the device
//! at Claude Desktop as the only time source when the LAN doesn't
//! have a routable SNTP server.
//!
//! [`desktop_time_task`] owns its own [`Bm8563`] handle off the
//! shared I²C bus and waits on [`DESKTOP_RTC_WRITE_REQUEST`];
//! producers (currently just `desktop_control`) call
//! [`Signal::signal`] with the epoch seconds and the writer pushes
//! the resulting [`DateTime`] into the chip. Two-writer coexistence
//! with the SNTP task is safe — the shared [`SharedI2cBus`] mutex
//! serialises bus access and both tasks treat the RTC as
//! overwrite-on-write with no read-back locking.
//!
//! The timezone offset that rides along with the epoch is currently
//! logged only. The BM8563 stores UTC; tz-offset is a render-time
//! detail handled by [`crate::wallclock::apply_offset`] downstream.

use bm8563::{Bm8563, DateTime};
use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;

use crate::board::SharedI2cBus;

/// Request the RTC be set to the supplied Unix epoch seconds.
///
/// Single-writer (`desktop_control`), single-reader
/// ([`desktop_time_task`]) — latest-wins semantics are acceptable
/// because the desktop sends at most one time-sync per connect and
/// retransmits would just re-write the same epoch.
pub static DESKTOP_RTC_WRITE_REQUEST: Signal<CriticalSectionRawMutex, i64> = Signal::new();

/// Embassy task: drain [`DESKTOP_RTC_WRITE_REQUEST`] forever,
/// writing each received epoch into the BM8563. `i2c_bus` is the
/// same shared handle the SNTP / chime / sensor tasks use.
#[embassy_executor::task]
pub async fn desktop_time_task(i2c_bus: &'static SharedI2cBus) -> ! {
    let mut bus = I2cDevice::new(i2c_bus);
    let mut rtc = Bm8563::new(&mut bus);
    if let Err(e) = rtc.init().await {
        defmt::warn!(
            "desktop_time: BM8563 init failed ({}); RTC writes will retry per request",
            defmt::Debug2Format(&e),
        );
    }
    loop {
        let epoch = DESKTOP_RTC_WRITE_REQUEST.wait().await;
        let Ok(unix_secs) = u32::try_from(epoch) else {
            defmt::warn!(
                "desktop_time: epoch {=i64} out of u32 range; skipping RTC write",
                epoch
            );
            continue;
        };
        let dt = DateTime::from_unix_secs(unix_secs);
        match rtc.write_datetime(dt).await {
            Ok(()) => defmt::info!(
                "desktop_time: RTC set from desktop ({=u16}-{=u8:02}-{=u8:02} {=u8:02}:{=u8:02}:{=u8:02} UTC)",
                dt.year,
                dt.month,
                dt.day,
                dt.hours,
                dt.minutes,
                dt.seconds,
            ),
            Err(e) => defmt::warn!(
                "desktop_time: BM8563 write failed ({})",
                defmt::Debug2Format(&e)
            ),
        }
    }
}
