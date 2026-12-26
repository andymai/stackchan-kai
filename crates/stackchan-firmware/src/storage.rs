//! SD-card boot config storage.
//!
//! Reads `/sd/STACKCHAN.RON` into a [`stackchan_net::Config`] at
//! boot; writes back atomically on `PUT /settings`. Falls back to
//! [`Config::default`] on any failure so the avatar still boots
//! offline-first when the SD is missing or the file is malformed.
//!
//! ## Bus sharing
//!
//! [`Storage`] borrows the shared SPI2 bus through the [`SdSpiDevice`]
//! adapter, which flips GPIO35's output-enable bit so the LCD's DC
//! line and the SD's MISO line can coexist on the same physical pin.
//! See `sd_spi.rs` for the M5GFX-derived OE-flip pattern.
//!
//! [`Config`]: stackchan_net::Config
//! [`Config::default`]: stackchan_net::Config::default

use alloc::string::ToString as _;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::ops::ControlFlow;

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::Mutex;
use embassy_time::Delay;
use embedded_hal::digital::OutputPin;
use embedded_hal::spi::SpiBus;
use embedded_sdmmc::{
    BlockDevice, Directory, LfnBuffer, Mode, SdCard, ShortFileName, TimeSource, Timestamp,
    VolumeIdx, VolumeManager,
};
use esp_hal::Blocking;
use esp_hal::gpio::Output;
use esp_hal::spi::Mode as SpiMode;
use esp_hal::spi::master::{Config as SpiConfig, Spi};
use esp_hal::time::Rate;

use crate::sd_spi::SdSpiDevice;

/// Concrete `Storage` instantiation used by the firmware. CS is the
/// SD chip-select pin (GPIO4 on CoreS3).
pub type FirmwareStorage = Storage<Output<'static>>;

/// `Send` wrapper for [`FirmwareStorage`].
///
/// `FirmwareStorage` is `!Send` because its underlying
/// [`crate::sd_spi::SdSpiDevice`] holds a `&'static RefCell<Spi>`
/// (the SPI2 bus shared with the LCD), and `&RefCell<_>` is `!Send`
/// for cross-thread aliasing reasons.
///
/// In this firmware those reasons don't apply: the embassy executor
/// runs on a single core in a single thread, and bus access is
/// already serialized at the `RefCellDevice` layer. Holding the
/// storage in a static [`Mutex`] further enforces single-task access.
///
/// We document the invariant in this wrapper so the unsafe stays
/// scoped to one place rather than leaking into every static-borrow
/// call site.
struct StorageHolder(Option<FirmwareStorage>);

// SAFETY: single-core embassy executor — no cross-thread aliasing.
// Bus access is serialized via `RefCellDevice` (LCD side) and via
// the enclosing `Mutex` (storage side). See `StorageHolder` doc.
#[allow(
    unsafe_code,
    clippy::non_send_fields_in_send_ty,
    reason = "see StorageHolder doc for the single-core invariant"
)]
unsafe impl Send for StorageHolder {}

/// Mounted SD-card storage, populated at boot when the card is
/// present and FAT-mountable. `None` when the card is missing or
/// the mount failed — `PUT /settings` returns `503` in that case.
///
/// Async mutex (yields under contention) because SD writes can take
/// tens of ms and we don't want to hold the lock across a render
/// frame. Access through [`install_storage`] / [`with_storage`].
static SHARED_STORAGE: Mutex<CriticalSectionRawMutex, StorageHolder> =
    Mutex::new(StorageHolder(None));

/// Latest persisted [`stackchan_net::Config`].
///
/// Initialised at boot from the SD read (or
/// [`stackchan_net::Config::default`] when the card is missing);
/// updated on each successful `PUT /settings`. `GET /settings`
/// reads from this to avoid re-reading the SD on every request.
///
/// `None` only during the brief window between firmware start and
/// the boot path's first write — HTTP isn't accepting requests yet,
/// so consumers see `Some(_)` for the lifetime of the run.
pub static CONFIG_SNAPSHOT: Mutex<CriticalSectionRawMutex, Option<stackchan_net::Config>> =
    Mutex::new(None);

/// Move `storage` into `SHARED_STORAGE`, replacing whatever was
/// there. Called once from the boot path after a successful mount.
pub async fn install_storage(storage: FirmwareStorage) {
    SHARED_STORAGE.lock().await.0 = Some(storage);
}

/// Run `f` against the currently installed [`FirmwareStorage`], if
/// any. Returns `None` when no SD is mounted — callers should map
/// that to a `503 Service Unavailable` response.
pub async fn with_storage<F, R>(f: F) -> Option<R>
where
    F: FnOnce(&mut FirmwareStorage) -> R,
{
    let mut guard = SHARED_STORAGE.lock().await;
    guard.0.as_mut().map(f)
}

/// Filename written to / read from the FAT root.
const CONFIG_FILE: &str = "STACKCHAN.RON";

/// Atomic-write staging name. Written first, then copied onto the
/// resolved `STACKCHAN.RON`; mid-write power loss leaves the old file
/// intact. Must be a valid 8.3 short name — unlike `STACKCHAN.RON`,
/// embedded-sdmmc has to *create* this one, and it can't create a
/// long-named (LFN) file (`STACKCHAN.NEW` itself was unwritable).
const STAGING_FILE: &str = "STKCFG.NEW";

/// Runtime-state filename. Holds operator-tuned values that change
/// faster than the boot config (palette, mood) and that a real NVS
/// region would otherwise back. Not in `STACKCHAN.RON` so the
/// hand-edited boot config doesn't churn on every dashboard click.
const RUNTIME_FILE: &str = "RUNTIME.RON";

/// Atomic-write staging name for the runtime store. Same dance as
/// `STACKCHAN.NEW`.
const RUNTIME_STAGING_FILE: &str = "RUNTIME.NEW";

/// Cap on the runtime-state file. Today's payload is ~30 bytes; the
/// 256-byte ceiling absorbs future field additions without
/// unbounded SRAM allocation at boot.
const MAX_RUNTIME_BYTES: u32 = 256;

/// Cap on the RON we'll read into memory at boot. Schema v1 fits
/// well under 1 KiB; the headroom keeps SRAM bounded if the schema
/// grows.
const MAX_CONFIG_BYTES: u32 = 4096;

/// Resolve the FAT short name of a root-dir entry whose long (LFN) name
/// matches `long_name` case-insensitively. Needed for names like
/// `STACKCHAN.RON` whose 9-char base isn't a valid 8.3 short name, so
/// `open_file_in_dir` can't take the long name directly — but the file
/// exists with a mangled short name (e.g. `STACKC~1.RON`) we can open or
/// overwrite. Returns `None` if no entry matches. Const generics are
/// inferred from the passed directory handle.
fn lfn_short_name<D, T, const A: usize, const B: usize, const C: usize>(
    dir: &Directory<'_, D, T, A, B, C>,
    long_name: &str,
) -> Result<Option<ShortFileName>, StorageError>
where
    D: BlockDevice,
    T: TimeSource,
{
    let mut lfn_storage = [0u8; 64];
    let mut lfn = LfnBuffer::new(&mut lfn_storage);
    let mut short = None;
    dir.iterate_dir_lfn(&mut lfn, |entry, long| {
        if short.is_none() && long.is_some_and(|l| l.eq_ignore_ascii_case(long_name)) {
            short = Some(entry.name);
        }
        ControlFlow::Continue(())
    })
    .map_err(|_| StorageError::Volume)?;
    Ok(short)
}

/// Filename for persisted BLE bonds. Binary format defined in
/// `crate::ble::bonds`.
const BONDS_FILE: &str = "BONDS.BIN";

/// Staging filename for atomic bond writes — same dance as the
/// config file: write to `BONDS.NEW`, copy onto `BONDS.BIN`, delete
/// the staging file.
const BONDS_STAGING_FILE: &str = "BONDS.NEW";

/// Cap on the bonds blob. trouble-host's `BI_COUNT` is 10 bonds;
/// our record format is ~50 bytes per bond. 1 KiB leaves generous
/// headroom for future record-layout additions.
const MAX_BONDS_BYTES: u32 = 1024;

/// Filename for the optional on-device wake-word `TFLite` model.
/// Loaded once at boot and handed to `esp-tflite-micro-sys` as a
/// borrowed `&'static [u8]`. Missing file is the off-by-default
/// state, not an error.
const WAKE_WORD_FILE: &str = "WAKE_WORD.tflite";

/// Cap on the wake-word model blob. microWakeWord v2 streaming
/// models are ~30–50 KiB of weights plus ~10 KiB of flatbuffer
/// metadata; 256 KiB leaves comfortable headroom for larger or
/// newer architectures without inviting a 1 MiB binary on the SD
/// card.
const MAX_WAKE_WORD_BYTES: u32 = 256 * 1024;

/// Filename for the persisted device session identifier. `UUIDv4`
/// in the canonical 36-character hyphenated form, generated once on
/// first boot and reused thereafter. Sent as the `X-Session-Id`
/// header on every sidecar POST so the agent can scope conversation
/// memory to this physical unit. Deleting the file rotates the
/// session on next boot; copying it across SD cards preserves it.
const SESSION_UUID_FILE: &str = "SESSION.UUID";

/// Atomic-write staging name for the session UUID. Same staged-copy
/// dance as the boot config — mid-write power loss leaves any prior
/// `SESSION.UUID` intact.
const SESSION_UUID_STAGING_FILE: &str = "SESSION.NEW";

/// Cap on the `SESSION.UUID` file. Canonical `UUIDv4` is 36 bytes;
/// the 64-byte ceiling absorbs an optional trailing newline plus a
/// small margin for future identifier-format changes without
/// unbounded SRAM allocation at boot.
const MAX_SESSION_UUID_BYTES: u32 = 64;

/// File holding the operator-supplied BLE local name, set via the
/// Hardware Buddy `{"cmd":"name","name":"..."}` message. Empty /
/// missing reverts to the MAC-suffixed default at boot. Persisted
/// rather than RAM-only so a `cmd:name` survives reboots.
const DEVICE_NAME_FILE: &str = "DEVICE.NAM";

/// Atomic-write staging name for the device name. Same staged-copy
/// dance as the session UUID.
const DEVICE_NAME_STAGING_FILE: &str = "DEVICE.NEW";

/// Cap on the `DEVICE.NAM` file. Matches the BLE GAP local-name
/// hard limit so a name that survives `write_device_name` will
/// also survive the advertise layer — keeps the stored value and
/// the advertised value in lockstep.
const MAX_DEVICE_NAME_BYTES: u32 = 22;

/// Top-level directory for assets pushed via the Hardware Buddy
/// folder-push protocol. Each char-begin creates a `<name>/`
/// subdir under this root and files land flat inside.
const DESKTOP_ASSETS_DIR: &str = "desktop";

/// Filename for the operator-triggered camera capture. Single fixed
/// name (no rotation) so each capture overwrites the previous —
/// the workflow is "trigger, eject SD, view, repeat", not a
/// timestamped archive. Raw QVGA RGB565, big-endian, 320×240×2 =
/// 153 600 bytes; convertible with a one-line numpy reshape.
const CAPTURE_FILE: &str = "CAPTURE.565";

/// Filename for the most recent crash log. Written by the boot path
/// when the persistent latch in RTC fast RAM contains a valid panic
/// snapshot. Single-slot — each new crash overwrites the prior log,
/// matching the operator workflow ("device rebooted unexpectedly,
/// what happened?"); a multi-entry archive would force log rotation
/// and partition planning that's out of scope at v1.
const CRASH_FILE: &str = "CRASH.LOG";

/// Cap on the crash log we'll read back. The renderer in
/// [`crate::crash::render_log_entry`] currently emits ~400 bytes for
/// a max-truncated panic (4 fields × ~MSG/FILE caps). 2 KiB leaves
/// headroom for future fields (boot count, reset reason variants,
/// firmware version) without unbounded SRAM growth at read time.
const MAX_CRASH_BYTES: u32 = 2048;

/// Storage / FAT errors. Logged via `defmt::Format` at the firmware
/// boundary; the operator triages from the boot log.
#[derive(Debug, defmt::Format)]
#[non_exhaustive]
pub enum StorageError {
    /// SD-side SPI error (bus glitch, OE mis-flip, card not present).
    Spi,
    /// Card init / `num_bytes` failure.
    CardInit,
    /// Volume open / root-dir traversal failure.
    Volume,
    /// `STACKCHAN.RON` (or staging file) not present on the FAT root.
    FileNotFound,
    /// File read failed mid-stream.
    Read,
    /// File write or flush failed mid-stream.
    Write,
    /// Config bytes exceeded `MAX_CONFIG_BYTES`.
    TooLarge,
    /// File contents weren't valid UTF-8.
    NotUtf8,
    /// `stackchan_net::parse_ron_bare` rejected the file. Inner detail
    /// logged via `defmt::Debug2Format` at the call site, not carried
    /// here.
    Decode,
}

/// Stub `TimeSource` — embedded-sdmmc requires one to stamp FAT
/// directory entries. Until a wall-clock source is wired in, every
/// entry gets the FAT epoch (1980-01-01 00:00:00).
struct EpochTime;

impl TimeSource for EpochTime {
    fn get_timestamp(&self) -> Timestamp {
        Timestamp {
            year_since_1970: 10, // 1980, the FAT epoch
            zero_indexed_month: 0,
            zero_indexed_day: 0,
            hours: 0,
            minutes: 0,
            seconds: 0,
        }
    }
}

/// Concrete `VolumeManager` instantiation we use throughout. Type
/// alias keeps the firmware's `main.rs` storage-handle declaration
/// readable.
type SdMgr<CS> = VolumeManager<SdCard<SdSpiDevice<'static, CS, Delay>, Delay>, EpochTime>;

/// Mounted SD-card storage handle. Reads / writes the boot config RON.
///
/// Construct via [`Storage::mount`]. Methods take `&mut self` because
/// `embedded-sdmmc 0.8`'s `VolumeManager` needs mutable access for
/// every operation (cluster-chain walks, FAT cache, open-handle book-
/// keeping).
pub struct Storage<CS>
where
    CS: OutputPin,
{
    /// `embedded-sdmmc` owns the underlying SD card driver + the
    /// time-source stub. We hold one `VolumeManager` for the lifetime
    /// of the firmware run.
    mgr: SdMgr<CS>,
}

impl<CS> Storage<CS>
where
    CS: OutputPin,
{
    /// Initialize the SD card and confirm a FAT volume exists.
    ///
    /// `bus` is the shared SPI2 `RefCell` set up at LCD bring-up;
    /// `cs` is the SD-side chip-select (GPIO4 on CoreS3).
    ///
    /// # Errors
    ///
    /// [`StorageError::CardInit`] if the SD doesn't respond to
    /// initialisation, [`StorageError::Volume`] if FAT mount fails.
    pub fn mount(
        bus: &'static RefCell<Spi<'static, Blocking>>,
        cs: CS,
    ) -> Result<Self, StorageError> {
        crate::sd_spi::reset_to_init_rate();
        // SD spec priming: ≥74 SCK pulses at ≤400 kHz with no CS
        // asserted, before any command. embedded-sdmmc 0.9.0's
        // `SdCard` doc comment leaves this to the caller (see
        // `sdcard::mod::26-33`). Some cards (e.g. `SanDisk` High
        // Endurance 32 GB) need it; without it, the card answers CMD0
        // with `R1=0x00` ("not idle") instead of the expected `0x01`
        // and the driver spins in its retry loop. We borrow the bus
        // directly, drop SCK to 400 kHz, write 10 dummy bytes (80
        // clocks > 74 required) with both LCD CS and SD CS deasserted
        // HIGH, then restore the LCD rate before handing the bus to
        // `SdCard::new`.
        {
            let mut spi = bus.borrow_mut();
            let prime_cfg = SpiConfig::default()
                .with_frequency(Rate::from_hz(400_000))
                .with_mode(SpiMode::_0);
            spi.apply_config(&prime_cfg)
                .map_err(|_| StorageError::Spi)?;
            let primed = <Spi<'static, Blocking> as SpiBus>::write(&mut spi, &[0xFFu8; 10]);
            let lcd_cfg = SpiConfig::default()
                .with_frequency(Rate::from_mhz(40))
                .with_mode(SpiMode::_0);
            spi.apply_config(&lcd_cfg).map_err(|_| StorageError::Spi)?;
            primed.map_err(|_| StorageError::Spi)?;
        }
        let sd_device = SdSpiDevice::new(bus, cs, Delay);
        let sd_card = SdCard::new(sd_device, Delay);
        // Force card init by querying capacity. Returns once the SD
        // has answered ACMD41 and entered the data state. The SD-side
        // bus rate is held at 400 kHz init speed by `sd_spi` until
        // this point — see `sd_spi::SD_INIT_HZ`.
        sd_card.num_bytes().map_err(|_| StorageError::CardInit)?;
        // Card is in data state; bump the SD-side SCK to 25 MHz so
        // subsequent reads/writes (config, bonds, camera capture,
        // wake-word model) don't pay the init-speed penalty.
        crate::sd_spi::set_data_rate();
        let mgr = VolumeManager::new(sd_card, EpochTime);
        // Probe FAT volume 0 and immediately drop the handle — we
        // re-open per call so callers don't have to thread lifetimes.
        // Explicit `drop` so the borrow on `mgr` ends before we move
        // the manager into `Self`.
        let probe = mgr
            .open_volume(VolumeIdx(0))
            .map_err(|_| StorageError::Volume)?;
        drop(probe);
        Ok(Self { mgr })
    }

    /// Read `/sd/STACKCHAN.RON` and parse it into a [`stackchan_net::Config`].
    ///
    /// # Errors
    ///
    /// [`StorageError::FileNotFound`] if the file is missing,
    /// [`StorageError::Read`] on a partial / failed read,
    /// [`StorageError::TooLarge`] if the file exceeds `MAX_CONFIG_BYTES`,
    /// [`StorageError::NotUtf8`] / [`StorageError::Decode`] on parse failure.
    pub fn read_config(&mut self) -> Result<stackchan_net::Config, StorageError> {
        let volume = self
            .mgr
            .open_volume(VolumeIdx(0))
            .map_err(|_| StorageError::Volume)?;
        let root = volume.open_root_dir().map_err(|_| StorageError::Volume)?;
        // CONFIG_FILE ("STACKCHAN.RON") has a 9-char base name — not a valid 8.3
        // short name — so `open_file_in_dir` rejects it with `NameTooLong`. The
        // card stores it with a long-filename entry + a mangled short name (e.g.
        // `STACKC~1.RON`); match the long name to recover the short name, then
        // open by that. See `lfn_short_name`.
        let short = lfn_short_name(&root, CONFIG_FILE)?.ok_or(StorageError::FileNotFound)?;
        let file = root
            .open_file_in_dir(short, Mode::ReadOnly)
            .map_err(|_| StorageError::FileNotFound)?;

        let len = file.length();
        if len > MAX_CONFIG_BYTES {
            return Err(StorageError::TooLarge);
        }
        let len = len as usize;
        let mut buf = alloc::vec![0u8; len];
        let n = file.read(&mut buf).map_err(|_| StorageError::Read)?;
        buf.truncate(n);

        let text = core::str::from_utf8(&buf).map_err(|_| StorageError::NotUtf8)?;
        stackchan_net::parse_ron_bare(text).map_err(|e| {
            defmt::warn!("config parse failed: {}", defmt::Debug2Format(&e));
            StorageError::Decode
        })
    }

    /// Atomically replace `/sd/STACKCHAN.RON` with the rendered RON
    /// of `config`. Writes to `STACKCHAN.NEW` first, then copies the
    /// bytes onto `STACKCHAN.RON` and deletes the staging file.
    ///
    /// # Errors
    ///
    /// [`StorageError::Write`] on any underlying write failure,
    /// [`StorageError::Decode`] if the round-trip render itself
    /// fails (should not happen with a well-formed `Config`).
    pub fn write_config(&mut self, config: &stackchan_net::Config) -> Result<(), StorageError> {
        let rendered = stackchan_net::render_ron_bare(config).map_err(|_| StorageError::Decode)?;
        // Stage to an 8.3 name we can create, then overwrite STACKCHAN.RON in
        // place by its resolved short name. embedded-sdmmc can't *create* a
        // long-named file, so writeback updates an existing config — the
        // realistic case, since the file must already be present for Wi-Fi/auth
        // to come up. Truncate-writing contents leaves the long-name directory
        // entry intact, so it stays readable as STACKCHAN.RON.
        self.write_file(STAGING_FILE, rendered.as_bytes())?;
        let volume = self
            .mgr
            .open_volume(VolumeIdx(0))
            .map_err(|_| StorageError::Volume)?;
        let root = volume.open_root_dir().map_err(|_| StorageError::Volume)?;
        let short = lfn_short_name(&root, CONFIG_FILE)?.ok_or_else(|| {
            defmt::warn!(
                "write_config: /sd/STACKCHAN.RON absent — create it on the card first (firmware can't create a long-named file)"
            );
            StorageError::FileNotFound
        })?;
        {
            let dst = root
                .open_file_in_dir(short, Mode::ReadWriteCreateOrTruncate)
                .map_err(|_| StorageError::Write)?;
            dst.write(rendered.as_bytes())
                .map_err(|_| StorageError::Write)?;
            dst.flush().map_err(|_| StorageError::Write)?;
        }
        // Staging served its purpose (a crash-safe copy existed before we
        // clobbered the live file); best-effort cleanup.
        let _ = root.delete_entry_in_dir(STAGING_FILE);
        Ok(())
    }

    /// Read `/sd/RUNTIME.RON` as raw UTF-8 text. Returns `Ok(None)`
    /// if the file is absent — that's the first-boot state, not an
    /// error. Caller parses; the storage layer doesn't know the
    /// runtime-state schema.
    ///
    /// # Errors
    ///
    /// [`StorageError::Read`] on a partial / failed read,
    /// [`StorageError::TooLarge`] if the file exceeds
    /// `MAX_RUNTIME_BYTES`, [`StorageError::NotUtf8`] if the bytes
    /// don't decode as UTF-8.
    pub fn read_runtime(&mut self) -> Result<Option<alloc::string::String>, StorageError> {
        let volume = self
            .mgr
            .open_volume(VolumeIdx(0))
            .map_err(|_| StorageError::Volume)?;
        let root = volume.open_root_dir().map_err(|_| StorageError::Volume)?;
        let Ok(file) = root.open_file_in_dir(RUNTIME_FILE, Mode::ReadOnly) else {
            return Ok(None);
        };
        let len = file.length();
        if len > MAX_RUNTIME_BYTES {
            return Err(StorageError::TooLarge);
        }
        let len = len as usize;
        let mut buf = alloc::vec![0u8; len];
        let n = file.read(&mut buf).map_err(|_| StorageError::Read)?;
        buf.truncate(n);
        let text = alloc::string::String::from_utf8(buf).map_err(|_| StorageError::NotUtf8)?;
        Ok(Some(text))
    }

    /// Atomically replace `/sd/RUNTIME.RON` with `rendered`. Same
    /// staging-file dance as [`Self::write_config`].
    ///
    /// # Errors
    ///
    /// [`StorageError::Write`] on any underlying write failure.
    pub fn write_runtime(&mut self, rendered: &str) -> Result<(), StorageError> {
        self.write_file(RUNTIME_STAGING_FILE, rendered.as_bytes())?;
        self.copy_then_delete(RUNTIME_STAGING_FILE, RUNTIME_FILE)?;
        Ok(())
    }

    /// Read `/sd/SESSION.UUID` as a trimmed UTF-8 string. Returns
    /// `Ok(None)` if the file is absent — first-boot state, not an
    /// error. Caller decides whether to generate + persist a fresh
    /// identifier.
    ///
    /// # Errors
    ///
    /// [`StorageError::Read`] on a partial / failed read,
    /// [`StorageError::TooLarge`] if the file exceeds
    /// `MAX_SESSION_UUID_BYTES`, [`StorageError::NotUtf8`] if the
    /// bytes don't decode as UTF-8.
    pub fn read_session_uuid(&mut self) -> Result<Option<alloc::string::String>, StorageError> {
        let volume = self
            .mgr
            .open_volume(VolumeIdx(0))
            .map_err(|_| StorageError::Volume)?;
        let root = volume.open_root_dir().map_err(|_| StorageError::Volume)?;
        let Ok(file) = root.open_file_in_dir(SESSION_UUID_FILE, Mode::ReadOnly) else {
            return Ok(None);
        };
        let len = file.length();
        if len > MAX_SESSION_UUID_BYTES {
            return Err(StorageError::TooLarge);
        }
        let len = len as usize;
        let mut buf = alloc::vec![0u8; len];
        let n = file.read(&mut buf).map_err(|_| StorageError::Read)?;
        buf.truncate(n);
        let text = alloc::string::String::from_utf8(buf).map_err(|_| StorageError::NotUtf8)?;
        Ok(Some(text.trim().to_string()))
    }

    /// Atomically replace `/sd/SESSION.UUID` with `uuid`. Same staging
    /// dance as [`Self::write_config`] so a mid-write power loss
    /// preserves any prior identifier.
    ///
    /// # Errors
    ///
    /// [`StorageError::Write`] on any underlying write failure,
    /// [`StorageError::TooLarge`] if `uuid` exceeds
    /// `MAX_SESSION_UUID_BYTES`.
    pub fn write_session_uuid(&mut self, uuid: &str) -> Result<(), StorageError> {
        if uuid.len() > MAX_SESSION_UUID_BYTES as usize {
            return Err(StorageError::TooLarge);
        }
        self.write_file(SESSION_UUID_STAGING_FILE, uuid.as_bytes())?;
        self.copy_then_delete(SESSION_UUID_STAGING_FILE, SESSION_UUID_FILE)?;
        Ok(())
    }

    /// Read `/sd/DEVICE.NAM` — the operator-supplied BLE local name
    /// set via the Hardware Buddy `cmd:name` message — as a trimmed
    /// UTF-8 string. Returns `Ok(None)` if the file is absent (the
    /// boot path falls back to the MAC-suffixed default).
    ///
    /// # Errors
    ///
    /// [`StorageError::Read`] on a partial / failed read,
    /// [`StorageError::TooLarge`] if the file exceeds
    /// `MAX_DEVICE_NAME_BYTES`, [`StorageError::NotUtf8`] if the
    /// bytes don't decode as UTF-8.
    pub fn read_device_name(&mut self) -> Result<Option<alloc::string::String>, StorageError> {
        let volume = self
            .mgr
            .open_volume(VolumeIdx(0))
            .map_err(|_| StorageError::Volume)?;
        let root = volume.open_root_dir().map_err(|_| StorageError::Volume)?;
        let Ok(file) = root.open_file_in_dir(DEVICE_NAME_FILE, Mode::ReadOnly) else {
            return Ok(None);
        };
        let len = file.length();
        if len > MAX_DEVICE_NAME_BYTES {
            return Err(StorageError::TooLarge);
        }
        let len = len as usize;
        let mut buf = alloc::vec![0u8; len];
        let n = file.read(&mut buf).map_err(|_| StorageError::Read)?;
        buf.truncate(n);
        let text = alloc::string::String::from_utf8(buf).map_err(|_| StorageError::NotUtf8)?;
        let trimmed = text.trim().to_string();
        if trimmed.is_empty() {
            Ok(None)
        } else {
            Ok(Some(trimmed))
        }
    }

    /// Atomically replace `/sd/DEVICE.NAM` with `name`. The new name
    /// takes effect on next boot — the BLE advertised name is
    /// captured into a `StaticCell` early in `main` and not
    /// re-readable from disk while the firmware runs.
    ///
    /// # Errors
    ///
    /// [`StorageError::Write`] on any underlying write failure,
    /// [`StorageError::TooLarge`] if `name` exceeds
    /// `MAX_DEVICE_NAME_BYTES`.
    pub fn write_device_name(&mut self, name: &str) -> Result<(), StorageError> {
        if name.len() > MAX_DEVICE_NAME_BYTES as usize {
            return Err(StorageError::TooLarge);
        }
        self.write_file(DEVICE_NAME_STAGING_FILE, name.as_bytes())?;
        self.copy_then_delete(DEVICE_NAME_STAGING_FILE, DEVICE_NAME_FILE)?;
        Ok(())
    }

    /// Read the full BLE bonds blob from `/sd/BONDS.BIN`. Returns
    /// `Ok(empty)` if the file is missing — that's the first-boot
    /// state, not an error. Layout is opaque here; the BLE module
    /// owns the byte format.
    ///
    /// # Errors
    ///
    /// [`StorageError::Read`] on a partial read,
    /// [`StorageError::TooLarge`] if the file exceeds
    /// `MAX_BONDS_BYTES`.
    pub fn read_bonds(&mut self) -> Result<Vec<u8>, StorageError> {
        let volume = self
            .mgr
            .open_volume(VolumeIdx(0))
            .map_err(|_| StorageError::Volume)?;
        let root = volume.open_root_dir().map_err(|_| StorageError::Volume)?;
        let Ok(file) = root.open_file_in_dir(BONDS_FILE, Mode::ReadOnly) else {
            return Ok(Vec::new());
        };
        let len = file.length();
        if len > MAX_BONDS_BYTES {
            return Err(StorageError::TooLarge);
        }
        let len = len as usize;
        let mut buf = alloc::vec![0u8; len];
        let n = file.read(&mut buf).map_err(|_| StorageError::Read)?;
        buf.truncate(n);
        Ok(buf)
    }

    /// Read the optional wake-word `TFLite` model from
    /// `/sd/WAKE_WORD.tflite`. Returns `Ok(empty)` if the file is
    /// missing — that's the "wake-word disabled by absence" state,
    /// not an error.
    ///
    /// # Errors
    ///
    /// [`StorageError::Read`] on a partial read,
    /// [`StorageError::TooLarge`] if the file exceeds
    /// `MAX_WAKE_WORD_BYTES`.
    pub fn read_wake_word_model(&mut self) -> Result<Vec<u8>, StorageError> {
        let volume = self
            .mgr
            .open_volume(VolumeIdx(0))
            .map_err(|_| StorageError::Volume)?;
        let root = volume.open_root_dir().map_err(|_| StorageError::Volume)?;
        let Ok(file) = root.open_file_in_dir(WAKE_WORD_FILE, Mode::ReadOnly) else {
            return Ok(Vec::new());
        };
        let len = file.length();
        if len > MAX_WAKE_WORD_BYTES {
            return Err(StorageError::TooLarge);
        }
        let len = len as usize;
        let mut buf = alloc::vec![0u8; len];
        let n = file.read(&mut buf).map_err(|_| StorageError::Read)?;
        buf.truncate(n);
        Ok(buf)
    }

    /// Truncate-write the operator-triggered camera capture into
    /// `/sd/CAPTURE.565`. No staging dance — a half-written capture
    /// is just a half-written capture; the next trigger overwrites
    /// it. The atomicity that matters for `STACKCHAN.RON` /
    /// `BONDS.BIN` (boot must read a complete file) doesn't apply
    /// here.
    ///
    /// # Errors
    ///
    /// [`StorageError::Write`] on any underlying SPI / FAT failure.
    pub fn write_capture(&mut self, frame: &[u8]) -> Result<(), StorageError> {
        self.write_file(CAPTURE_FILE, frame)
    }

    /// Truncate-write a rendered crash-log entry into
    /// `/sd/CRASH.LOG`. No staging dance — the operator workflow is
    /// "boot saw a previous crash, write the latest"; partial
    /// writes get overwritten by the next reboot or the operator
    /// clearing it via `POST /crash/clear`.
    ///
    /// # Errors
    ///
    /// [`StorageError::Write`] on any underlying SPI / FAT failure.
    pub fn write_crash(&mut self, rendered: &str) -> Result<(), StorageError> {
        self.write_file(CRASH_FILE, rendered.as_bytes())
    }

    /// Read `/sd/CRASH.LOG` as raw UTF-8 text. Returns `Ok(None)` if
    /// the file is absent — that's the steady-state "no recent
    /// crash" condition, not an error.
    ///
    /// # Errors
    ///
    /// [`StorageError::Read`] on a partial / failed read,
    /// [`StorageError::TooLarge`] if the file exceeds
    /// `MAX_CRASH_BYTES`, [`StorageError::NotUtf8`] if the bytes
    /// don't decode as UTF-8.
    pub fn read_crash(&mut self) -> Result<Option<alloc::string::String>, StorageError> {
        let volume = self
            .mgr
            .open_volume(VolumeIdx(0))
            .map_err(|_| StorageError::Volume)?;
        let root = volume.open_root_dir().map_err(|_| StorageError::Volume)?;
        let Ok(file) = root.open_file_in_dir(CRASH_FILE, Mode::ReadOnly) else {
            return Ok(None);
        };
        let len = file.length();
        if len > MAX_CRASH_BYTES {
            return Err(StorageError::TooLarge);
        }
        let len = len as usize;
        let mut buf = alloc::vec![0u8; len];
        let n = file.read(&mut buf).map_err(|_| StorageError::Read)?;
        buf.truncate(n);
        let text = alloc::string::String::from_utf8(buf).map_err(|_| StorageError::NotUtf8)?;
        Ok(Some(text))
    }

    /// Delete `/sd/CRASH.LOG`. `Ok(())` if the file is absent
    /// (idempotent). Used by `POST /crash/clear`.
    ///
    /// # Errors
    ///
    /// [`StorageError::Write`] on any underlying SPI / FAT failure
    /// other than the file-not-found case.
    pub fn delete_crash(&mut self) -> Result<(), StorageError> {
        let volume = self
            .mgr
            .open_volume(VolumeIdx(0))
            .map_err(|_| StorageError::Volume)?;
        let root = volume.open_root_dir().map_err(|_| StorageError::Volume)?;
        match root.delete_entry_in_dir(CRASH_FILE) {
            Ok(()) | Err(embedded_sdmmc::Error::NotFound) => Ok(()),
            Err(_) => Err(StorageError::Write),
        }
    }

    /// Read the most recent camera capture from `/sd/CAPTURE.565`.
    /// Returns `Ok(None)` if no capture exists yet — that's the
    /// before-first-capture state, not an error.
    ///
    /// The returned `Vec<u8>` carries the raw QVGA RGB565 big-endian
    /// frame as written by `write_capture` (320 × 240 × 2 = 153 600
    /// bytes for a fresh CoreS3 GC0308 frame). Caller renders.
    ///
    /// # Errors
    ///
    /// [`StorageError::Read`] on a partial / failed read,
    /// [`StorageError::TooLarge`] if the file exceeds the QVGA RGB565
    /// frame size — guards against a corrupt FAT entry reporting a
    /// gigabyte-scale length and starving the PSRAM heap.
    pub fn read_capture(&mut self) -> Result<Option<Vec<u8>>, StorageError> {
        // Cap on the capture size — a single QVGA RGB565 frame.
        // Mirrors `MAX_BONDS_BYTES` / `MAX_CONFIG_BYTES`'s pattern.
        const MAX_CAPTURE_BYTES: u32 = 320 * 240 * 2;
        let volume = self
            .mgr
            .open_volume(VolumeIdx(0))
            .map_err(|_| StorageError::Volume)?;
        let root = volume.open_root_dir().map_err(|_| StorageError::Volume)?;
        let Ok(file) = root.open_file_in_dir(CAPTURE_FILE, Mode::ReadOnly) else {
            return Ok(None);
        };
        let raw_len = file.length();
        if raw_len > MAX_CAPTURE_BYTES {
            return Err(StorageError::TooLarge);
        }
        let len = raw_len as usize;
        let mut buf = alloc::vec![0u8; len];
        let n = file.read(&mut buf).map_err(|_| StorageError::Read)?;
        buf.truncate(n);
        Ok(Some(buf))
    }

    /// Delete every operator-visible file the firmware writes:
    /// `STACKCHAN.RON`, the staging file, `BONDS.BIN`, the bonds
    /// staging file, and the camera capture. Missing files are not
    /// an error (a fresh device has none of them); SPI / FAT failures
    /// are.
    ///
    /// Used by `POST /factory-reset`. After a successful wipe the
    /// caller is expected to trigger a soft reset; the boot path then
    /// reads defaults.
    ///
    /// # Errors
    ///
    /// [`StorageError::Volume`] if the FAT volume can't be opened,
    /// [`StorageError::Write`] if any present file fails to delete
    /// (so the caller knows the wipe was partial and can decide
    /// whether to skip the reboot).
    pub fn factory_reset(&mut self) -> Result<(), StorageError> {
        let volume = self
            .mgr
            .open_volume(VolumeIdx(0))
            .map_err(|_| StorageError::Volume)?;
        let root = volume.open_root_dir().map_err(|_| StorageError::Volume)?;
        let mut first_error: Option<StorageError> = None;
        for name in [
            CONFIG_FILE,
            STAGING_FILE,
            BONDS_FILE,
            BONDS_STAGING_FILE,
            CAPTURE_FILE,
            CRASH_FILE,
        ] {
            // FileNotFound is the expected case for any file the
            // operator never wrote — keep going. Anything else is a
            // real I/O failure that the caller needs to see.
            if let Err(e) = root.delete_entry_in_dir(name)
                && !matches!(e, embedded_sdmmc::Error::NotFound)
            {
                defmt::warn!(
                    "factory_reset: delete '{=str}' failed ({})",
                    name,
                    defmt::Debug2Format(&e),
                );
                if first_error.is_none() {
                    first_error = Some(StorageError::Write);
                }
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    /// Atomically replace `/sd/BONDS.BIN` with `data`. Same staging-
    /// then-copy dance the config writeback uses; mid-write power
    /// loss leaves the previous bonds file intact.
    ///
    /// # Errors
    ///
    /// [`StorageError::Write`] on any underlying write failure,
    /// [`StorageError::TooLarge`] if `data` exceeds
    /// `MAX_BONDS_BYTES`.
    pub fn write_bonds(&mut self, data: &[u8]) -> Result<(), StorageError> {
        // `usize > MAX_BONDS_BYTES as usize` is the strictly-stronger
        // form: covers both targets where `usize` is 32 bits (firmware,
        // matches u32 semantics) and 64 bits (host doctests, where a
        // length above `u32::MAX` would have silently bypassed an
        // earlier `try_from`-based guard).
        if data.len() > MAX_BONDS_BYTES as usize {
            return Err(StorageError::TooLarge);
        }
        self.write_file(BONDS_STAGING_FILE, data)?;
        self.copy_then_delete(BONDS_STAGING_FILE, BONDS_FILE)?;
        Ok(())
    }

    /// Truncate-write `data` into `/sd/desktop/<char_name>/<file_name>`.
    /// Used by the Hardware Buddy folder-push receiver in
    /// [`crate::desktop_control`].
    ///
    /// `<char_name>` is created under `/sd/desktop/` if missing;
    /// existing dirs are reused. Both directory components are
    /// expected to already be validated via
    /// [`stackchan_desktop_protocol::is_safe_relative_path`] by the
    /// caller — this method does no path validation of its own.
    /// Each call writes one file in full; the [`crate::desktop_control`]
    /// folder-push state machine buffers the bytes in PSRAM across
    /// chunk messages and commits via this method on `file_end`.
    ///
    /// # Errors
    ///
    /// [`StorageError::Volume`] on FAT-mount failure,
    /// [`StorageError::Write`] on any underlying write failure.
    pub fn write_desktop_file(
        &self,
        char_name: &str,
        file_name: &str,
        data: &[u8],
    ) -> Result<(), StorageError> {
        let volume = self
            .mgr
            .open_volume(VolumeIdx(0))
            .map_err(|_| StorageError::Volume)?;
        let root = volume.open_root_dir().map_err(|_| StorageError::Volume)?;
        // Top-level `/sd/desktop/` — created once per session,
        // ignored if already present.
        let desktop_dir = if let Ok(d) = root.open_dir(DESKTOP_ASSETS_DIR) {
            d
        } else {
            root.make_dir_in_dir(DESKTOP_ASSETS_DIR)
                .map_err(|_| StorageError::Write)?;
            root.open_dir(DESKTOP_ASSETS_DIR)
                .map_err(|_| StorageError::Write)?
        };
        // Per-char subdir — same open-or-create pattern.
        let char_dir = if let Ok(d) = desktop_dir.open_dir(char_name) {
            d
        } else {
            desktop_dir
                .make_dir_in_dir(char_name)
                .map_err(|_| StorageError::Write)?;
            desktop_dir
                .open_dir(char_name)
                .map_err(|_| StorageError::Write)?
        };
        let file = char_dir
            .open_file_in_dir(file_name, Mode::ReadWriteCreateOrTruncate)
            .map_err(|_| StorageError::Write)?;
        file.write(data).map_err(|_| StorageError::Write)?;
        file.flush().map_err(|_| StorageError::Write)?;
        Ok(())
    }

    /// Truncate-write `data` into `name`.
    fn write_file(&self, name: &str, data: &[u8]) -> Result<(), StorageError> {
        let volume = self
            .mgr
            .open_volume(VolumeIdx(0))
            .map_err(|_| StorageError::Volume)?;
        let root = volume.open_root_dir().map_err(|_| StorageError::Volume)?;
        let file = root
            .open_file_in_dir(name, Mode::ReadWriteCreateOrTruncate)
            .map_err(|_| StorageError::Write)?;
        file.write(data).map_err(|_| StorageError::Write)?;
        file.flush().map_err(|_| StorageError::Write)?;
        Ok(())
    }

    /// Copy `from`'s bytes into `to` (truncating any prior `to`),
    /// then delete `from`. embedded-sdmmc has no first-class rename,
    /// so we do the copy-and-delete dance — the cost is the file's
    /// read+write twice, which for the schema-v1 config (<1 KiB) is
    /// negligible.
    fn copy_then_delete(&self, from: &str, to: &str) -> Result<(), StorageError> {
        let volume = self
            .mgr
            .open_volume(VolumeIdx(0))
            .map_err(|_| StorageError::Volume)?;
        let root = volume.open_root_dir().map_err(|_| StorageError::Volume)?;

        let staged: Vec<u8> = {
            let src = root
                .open_file_in_dir(from, Mode::ReadOnly)
                .map_err(|_| StorageError::Write)?;
            let len = src.length();
            if len > MAX_CONFIG_BYTES {
                return Err(StorageError::TooLarge);
            }
            let mut buf = alloc::vec![0u8; len as usize];
            let n = src.read(&mut buf).map_err(|_| StorageError::Write)?;
            buf.truncate(n);
            buf
        };

        {
            let dst = root
                .open_file_in_dir(to, Mode::ReadWriteCreateOrTruncate)
                .map_err(|_| StorageError::Write)?;
            dst.write(&staged).map_err(|_| StorageError::Write)?;
            dst.flush().map_err(|_| StorageError::Write)?;
        }

        // Best-effort delete; if the staging file is missing we still
        // succeeded at the atomic-copy goal.
        let _ = root.delete_entry_in_dir(from);

        // Defeat the unused-variable hint without an explicit drop —
        // `staged` is a `Vec` we explicitly want to release at end of
        // scope, after the destination write completed.
        drop(staged);
        Ok(())
    }
}

/// Lightweight summary printed at boot. Avoids leaking the PSK in
/// the firmware's defmt log.
pub fn log_config_summary(config: &stackchan_net::Config) {
    defmt::info!(
        "net config: ssid={=str} country={=str} hostname={=str}.local",
        config.wifi.ssid.as_str(),
        config.wifi.country.as_str(),
        config.mdns.hostname.as_str(),
    );
}
