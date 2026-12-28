//! GC0308 camera task — DVP capture into PSRAM-backed ping-pong buffers.
//!
//! Owns the ESP32-S3 `LCD_CAM` peripheral in slave mode (the camera
//! self-clocks from an on-board oscillator on the CoreS3 — XCLK is not
//! routed to a GPIO) plus the 11 DVP pins (D0..D7 + PCLK + HREF +
//! VSYNC). The camera's I²C / SCCB interface shares the existing
//! [`SharedI2c`] bus; the [`gc0308`] driver handles register-level
//! init, format selection, and stream gating.
//!
//! ## Always-on capture for tracking
//!
//! The task streams continuously from boot. The block-grid `tracker`
//! runs on every captured frame; the resulting [`TrackingObservation`]
//! is published on [`CAMERA_TRACKING_SIGNAL`] so the engine's
//! Perception/Cognition modifiers can drive head + eye motion toward
//! whatever moved.
//!
//! [`CAMERA_MODE_SIGNAL`] is **display-only** — it controls whether
//! the LCD shows the camera preview vs. the avatar; it does not gate
//! capture or tracking. Tracking observations flow regardless of
//! preview state.
//!
//! ## DMA strategy
//!
//! Two QVGA RGB565 frame buffers (320 × 240 × 2 = 150 KiB each) live in
//! PSRAM via `Box::leak`. DMA descriptors live in internal SRAM (via
//! `static mut`). The task alternates `receive(buf_a) → wait →
//! receive(buf_b) → wait`, publishing the most-recently completed
//! buffer index on [`CAMERA_FRAME_SIGNAL`] so the render task can blit
//! it to the LCD on the next render tick. There is a brief window
//! between `wait` returning and the next `receive` where incoming
//! frames are dropped — at 30 FPS the gap is small enough not to be
//! perceptible.
//!
//! ## Toggle UX
//!
//! The render task drives the visible mode change: when
//! [`CAMERA_MODE_SIGNAL`] is `true` it skips the avatar blit and instead
//! reads the latest camera buffer pointer; when `false` it resumes
//! avatar rendering. Modifiers keep ticking either way so the avatar's
//! emotion state evolves in the background.
//!
//! ## Unsafe usage
//!
//! Per the workspace policy, this module gates `unsafe` to a single
//! purpose: bridging the camera-task-owned scratch slot
//! (`&'static mut [u8]`) into the cross-task `&'static [u8]` view we
//! publish on [`CAMERA_FRAME_SIGNAL`]. The borrow checker can't
//! express "owner has mut access between frames; readers see immutable
//! access during a single frame" without a runtime mutex; we accept a
//! raw-pointer hand-off backed by `Box::leak`ed PSRAM. The two
//! ping-pong scratch slots strictly alternate, so the render task
//! never reads a slot the camera task is currently writing.

#![allow(
    unsafe_code,
    reason = "raw-pointer hand-off of leaked PSRAM scratch slots between \
              the camera and render tasks; see module docs"
)]

use core::sync::atomic::{AtomicU32, Ordering};

use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal};
use embassy_time::{Duration, Instant, Timer};
use esp_hal::{
    dma::DmaRxBuf,
    lcd_cam::{
        ByteOrder, LcdCam,
        cam::{Camera, Config as CamConfig, EofMode},
    },
    peripherals::{
        DMA_CH1, GPIO15, GPIO16, GPIO38, GPIO39, GPIO40, GPIO41, GPIO42, GPIO45, GPIO46, GPIO47,
        GPIO48, LCD_CAM,
    },
    time::Rate,
};
use stackchan_core::{TargetCandidate, TrackingMotion, TrackingObservation};
use tracker::{
    FRONTAL_FACE, Motion, Tracker, TrackerConfig,
    cascade::{CascadeScratch, FaceDetection},
};

use crate::board::SharedI2c;

/// Camera frame width — QVGA (subsampled 1/2 from VGA).
pub const FRAME_WIDTH: u32 = 320;
/// Camera frame height — QVGA.
pub const FRAME_HEIGHT: u32 = 240;
/// Bytes per RGB565 pixel.
pub const BYTES_PER_PIXEL: usize = 2;
/// Total bytes in one captured QVGA RGB565 frame (= 153 600).
pub const FRAME_BYTES: usize = (FRAME_WIDTH as usize) * (FRAME_HEIGHT as usize) * BYTES_PER_PIXEL;

/// Number of ping-pong buffers. Two is enough: while DMA fills one,
/// the render task reads the other.
pub const BUFFER_COUNT: usize = 2;

/// Per-buffer descriptor count. Each ESP32-S3 DMA descriptor covers up
/// to 4095 bytes, so a 150 KiB buffer needs `ceil(153_600 / 4095) =
/// 38`. We round up to 40 to leave headroom for alignment.
const DESCRIPTORS_PER_BUFFER: usize = 40;

/// Pixel-clock frequency target.
///
/// Matches M5Stack's reference firmware (`xclk_freq_hz = 20_000_000`
/// in `M5CoreS3::GC0308`). The CoreS3 camera self-clocks at this
/// rate from an on-board oscillator; we configure the `LCD_CAM`
/// peripheral expecting that `PCLK` rate.
pub const PIXEL_CLOCK_HZ: u32 = 20_000_000;

/// LCD preview-mode toggle published by [`crate::button`].
///
/// `true` = LCD shows the camera preview. `false` = LCD shows the
/// avatar. The camera task itself ignores this signal — capture +
/// tracking are always-on. The render task is the sole consumer.
/// `Signal` semantics (latest-wins, no backlog) are correct here: a
/// rapid double-toggle just lands on whichever value the producer
/// signalled last, matching the user's intent.
pub static CAMERA_MODE_SIGNAL: Signal<CriticalSectionRawMutex, bool> = Signal::new();

/// Capture-still trigger.
///
/// Three producers: a tap in camera-mode (render task), HTTP `POST
/// /camera/capture`, and the BLE view-service capture characteristic.
/// On each request the camera task snapshots the most recently
/// completed buffer and (a) emits a stats + thumbnail-strip log over
/// RTT, and (b) writes the raw RGB565 frame to `/sd/CAPTURE.565`.
pub static CAMERA_CAPTURE_REQUEST: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Captures that the camera task started since boot.
static CAPTURES_STARTED: AtomicU32 = AtomicU32::new(0);

/// Number of the capture in `/sd/CAPTURE.565`, or `0` when the file is
/// from an earlier boot or its write failed.
static CAPTURE_STORED: AtomicU32 = AtomicU32::new(0);

/// Ask the camera task for a still. Returns the number that
/// [`stored_capture`] shows once the photo is on the SD card.
///
/// Requests that arrive before the camera task takes the first one
/// share its photo.
pub fn request_capture() -> u32 {
    CAMERA_CAPTURE_REQUEST.signal(());
    CAPTURES_STARTED.load(Ordering::Relaxed).wrapping_add(1)
}

/// Number of the capture in `/sd/CAPTURE.565`. Read it in the same
/// [`crate::storage::with_storage`] call as the file, so the two match.
#[must_use]
pub fn stored_capture() -> u32 {
    CAPTURE_STORED.load(Ordering::Relaxed)
}

/// Listening-attention hint, render task → camera task.
///
/// Republished after every director tick: `true` while
/// `entity.mind.attention` is `Listening`. The camera task widens face
/// detection on the strength of this hint — when no motion candidate
/// is present and listening is active, it scans the cascade around the
/// frame centre instead of skipping. Without this widening a still
/// speaker (voice fires but they're not moving) leaves engagement at
/// `Idle`, so the head only does the cocked-up listening tilt and
/// never turns toward them.
///
/// `Signal` semantics (latest-wins) match the use, but `try_take`
/// *consumes* the value — and the camera task ticks independently of
/// the render task, so a fresh `try_take` between two render publishes
/// would read `None`. The camera task therefore shadows the hint in a
/// local boolean and only updates it when `try_take` returns `Some`,
/// preserving the last-known state across frames.
pub static LISTENING_HINT_SIGNAL: Signal<CriticalSectionRawMutex, bool> = Signal::new();

/// Most-recently completed camera frame as a static slice.
///
/// The camera task copies each just-filled DMA buffer into one of two
/// scratch slots (alternating per ping-pong index) and publishes the
/// resulting `&'static [u8]` here. The render task drains this every
/// tick; while in camera mode it blits the latest received slice
/// directly to the LCD. `try_take` is non-blocking and "no fresh
/// frame" is the common case at 30 FPS render / 30 FPS capture parity
/// — the mode integration falls back to the previously-cached pointer.
///
/// Slices are `153_600` bytes each (QVGA RGB565). The scratch slots are
/// PSRAM-backed; the copy from DMA buffer to scratch costs ~2 ms per
/// frame at PSRAM bandwidth, in exchange for race-free cross-task
/// reads (the DMA peripheral never writes into a slot the render
/// task is reading).
pub static CAMERA_FRAME_SIGNAL: Signal<CriticalSectionRawMutex, &'static [u8]> = Signal::new();

/// Latest tracker observation, camera task → engine.
///
/// The camera task runs `tracker::Tracker::step` on every captured
/// frame and publishes the [`TrackingObservation`] result here.
/// Latest-wins: the engine drains this once per render tick into
/// `entity.perception.tracking`. Always-on regardless of
/// [`CAMERA_MODE_SIGNAL`] — preview gating (display) is independent
/// from tracker analysis (always running).
pub static CAMERA_TRACKING_SIGNAL: Signal<CriticalSectionRawMutex, TrackingObservation> =
    Signal::new();

/// Translate the firmware-side `tracker::Motion` into the
/// engine-side `TrackingMotion` mirror enum. Pure mapping; no logic.
const fn motion_to_engine(m: Motion) -> TrackingMotion {
    match m {
        Motion::Warmup => TrackingMotion::Warmup,
        Motion::Tracking => TrackingMotion::Tracking,
        Motion::Holding => TrackingMotion::Holding,
        Motion::Returning => TrackingMotion::Returning,
        Motion::GlobalEvent => TrackingMotion::GlobalEvent,
    }
}

/// Camera task peripherals, grouped so `main.rs` spawns the task with
/// a single `Spawner::spawn` call rather than a 14-argument function.
///
/// Mirrors [`crate::audio::AudioPeripherals`].
pub struct CameraPeripherals {
    /// `LCD_CAM` peripheral (camera half).
    pub lcd_cam: LCD_CAM<'static>,
    /// DMA channel reserved for the camera RX path. Audio claimed
    /// `DMA_CH0`; we take `DMA_CH1` — the ESP32-S3 has 5 GDMA channels.
    pub dma: DMA_CH1<'static>,
    /// I²C handle to talk to the GC0308 over SCCB. Shares the internal
    /// I²C0 bus (address `0x21`).
    pub i2c: SharedI2c,
    /// PCLK input. CoreS3 schematic: `GPIO45`.
    pub pclk: GPIO45<'static>,
    /// HREF (DE) input. CoreS3 schematic: `GPIO38`.
    pub href: GPIO38<'static>,
    /// VSYNC input. CoreS3 schematic: `GPIO46`.
    pub vsync: GPIO46<'static>,
    /// DVP D0. CoreS3 schematic: `GPIO39`.
    pub d0: GPIO39<'static>,
    /// DVP D1. CoreS3 schematic: `GPIO40`.
    pub d1: GPIO40<'static>,
    /// DVP D2. CoreS3 schematic: `GPIO41`.
    pub d2: GPIO41<'static>,
    /// DVP D3. CoreS3 schematic: `GPIO42`.
    pub d3: GPIO42<'static>,
    /// DVP D4. CoreS3 schematic: `GPIO15`.
    pub d4: GPIO15<'static>,
    /// DVP D5. CoreS3 schematic: `GPIO16`.
    pub d5: GPIO16<'static>,
    /// DVP D6. CoreS3 schematic: `GPIO48`.
    pub d6: GPIO48<'static>,
    /// DVP D7. CoreS3 schematic: `GPIO47`.
    pub d7: GPIO47<'static>,
}

/// Camera task entry point.
///
/// Runs the GC0308 SCCB init + `LCD_CAM` peripheral construction once
/// at boot, lifts the SCCB stream gate, then enters the always-on
/// capture loop. Each completed frame is copied to a scratch slot,
/// published on [`CAMERA_FRAME_SIGNAL`] for the render task's preview
/// blit, and fed through `tracker::Tracker::step` — the resulting
/// [`TrackingObservation`] lands on [`CAMERA_TRACKING_SIGNAL`] for the
/// engine's Perception/Cognition modifiers.
///
/// [`CAMERA_MODE_SIGNAL`] is read by the render task only and decides
/// whether the LCD shows the camera preview vs. the avatar; it does
/// not gate capture or tracking.
///
/// Init failures (chip-id mismatch, peripheral construction error)
/// log at `error` and park the task — the avatar continues running
/// without the camera, matching the existing `audio` / `imu` failure
/// patterns. Runtime DMA errors log at `warn` and resync after a
/// brief backoff.
#[allow(
    clippy::too_many_lines,
    clippy::items_after_statements,
    reason = "single bring-up sequence — splitting into helpers fragments \
              the SCCB init → peripheral construction → capture loop ordering. \
              The CASCADE_ROI_DIM const sits next to the cascade scratch it \
              configures, after the tracker is constructed; lifting it to \
              module scope hides the wiring."
)]
pub async fn run_camera_task(p: CameraPeripherals) -> ! {
    use embassy_time::Delay;
    use gc0308::{Format, Gc0308};

    defmt::info!(
        "camera: GC0308 bring-up — QVGA {=u32}x{=u32} RGB565 @ ~30 FPS, PCLK {=u32} Hz",
        FRAME_WIDTH,
        FRAME_HEIGHT,
        PIXEL_CLOCK_HZ,
    );

    let mut sensor = Gc0308::new(p.i2c);
    if let Err(e) = sensor.init(&mut Delay).await {
        defmt::error!(
            "camera: GC0308 init failed ({:?}); camera disabled",
            defmt::Debug2Format(&e),
        );
        park_forever().await;
    }
    if let Err(e) = sensor.set_format(Format::Rgb565).await {
        defmt::error!(
            "camera: set_format(RGB565) failed ({:?}); camera disabled",
            defmt::Debug2Format(&e),
        );
        park_forever().await;
    }
    if let Err(e) = sensor.set_framesize_qvga().await {
        defmt::error!(
            "camera: set_framesize_qvga failed ({:?}); camera disabled",
            defmt::Debug2Format(&e),
        );
        park_forever().await;
    }
    // Streaming is always-on for tracking. CAMERA_MODE_SIGNAL no
    // longer gates capture (it now controls only whether the LCD
    // shows the camera preview vs the avatar — see render_task).
    if let Err(e) = sensor.set_streaming(true).await {
        defmt::error!(
            "camera: set_streaming(true) failed ({:?}); camera disabled",
            defmt::Debug2Format(&e),
        );
        park_forever().await;
    }
    defmt::info!(
        "camera: GC0308 SCCB init complete (chip ID 0x{=u8:02x}) — streaming ON for tracking",
        gc0308::CHIP_ID
    );

    // Build the LCD_CAM camera in slave mode. CoreS3 does not route
    // XCLK to a GPIO — the sensor has its own oscillator — so we omit
    // `with_master_clock(...)`. PCLK / HREF / VSYNC + 8 data lines are
    // configured exhaustively below.
    let cam_config = CamConfig::default()
        .with_frequency(Rate::from_hz(PIXEL_CLOCK_HZ))
        .with_byte_order(ByteOrder::default())
        .with_eof_mode(EofMode::VsyncSignal);

    let lcd_cam = LcdCam::new(p.lcd_cam);
    let camera = match Camera::new(lcd_cam.cam, p.dma, cam_config) {
        Ok(cam) => cam
            .with_pixel_clock(p.pclk)
            .with_h_enable(p.href)
            .with_vsync(p.vsync)
            .with_data0(p.d0)
            .with_data1(p.d1)
            .with_data2(p.d2)
            .with_data3(p.d3)
            .with_data4(p.d4)
            .with_data5(p.d5)
            .with_data6(p.d6)
            .with_data7(p.d7),
        Err(e) => {
            defmt::error!(
                "camera: LCD_CAM config rejected ({:?}); camera disabled",
                defmt::Debug2Format(&e),
            );
            park_forever().await;
        }
    };

    // Ping-pong DMA frame buffers: data lives in PSRAM via `Box::leak`,
    // descriptors live in internal SRAM via `StaticCell` so the GDMA
    // engine can chase them at full speed (PSRAM access is too slow
    // for the descriptor walk).
    let Ok((buf_a, buf_b)) = alloc_ping_pong() else {
        defmt::error!("camera: PSRAM allocation for DMA ping-pong buffers failed; camera disabled");
        park_forever().await;
    };
    // Two scratch slots for cross-task hand-off. The camera task copies
    // each just-filled DMA buffer here (alternating slot per ping-pong
    // index); the render task reads via the `&'static [u8]` slice
    // published on `CAMERA_FRAME_SIGNAL`.
    //
    // Held as raw `*mut u8` pointers because Rust's borrow checker
    // can't express the alternating-mut-access pattern across two
    // tasks without a runtime mutex. The underlying memory is leaked
    // PSRAM (always valid for `'static`) and the ping-pong invariant
    // (camera writes slot N while render reads slot N-1) is enforced
    // by `active_idx`, not the borrow checker.
    let (scratch_ptrs, scratch_len) = alloc_scratch_slots();
    defmt::info!(
        "camera: PSRAM buffers allocated — DMA: {} KiB × {}, scratch: {} KiB × {}",
        FRAME_BYTES / 1024,
        BUFFER_COUNT,
        FRAME_BYTES / 1024,
        BUFFER_COUNT,
    );

    let mut camera = camera;
    let mut buf_slot_a: Option<DmaRxBuf> = Some(buf_a);
    let mut buf_slot_b: Option<DmaRxBuf> = Some(buf_b);
    let mut active_idx: usize = 0;

    /// ROI side length in pixels for cascade scoring. Sized for a
    /// face occupying ~⅓ of the QVGA frame at the typical ~70 cm
    /// interaction distance — generous enough that the head doesn't
    /// drag the ROI off the actual face when the candidate centroid
    /// drifts a few cells.
    const CASCADE_ROI_DIM: u16 = 96;

    /// Run the cascade only every Nth frame.
    ///
    /// On-device profiling on CoreS3 puts a single ROI scan at
    /// ~80–100 ms after the `tracker::cascade::SCAN_*` tunings
    /// landed. The cascade scan is synchronous in the cooperative
    /// embassy scheduler — for the duration of a scan, no other
    /// task runs. With `N = 4` (one scan per ~132 ms) the scheduler
    /// was visibly starving the I²C polling tasks (touch, body
    /// touch, LED ring, audio DMA) because their embassy timers
    /// kept firing while their wakeups were delayed past the scan
    /// window, producing spurious `with_timeout` failures.
    ///
    /// `N = 8` (one scan per ~264 ms) drops the cascade duty cycle
    /// to ~30 % and gives the rest of the executor ~180 ms of
    /// uninterrupted runway between scans — enough headroom for
    /// every other peripheral poll under default cadences. The
    /// trade is engagement lock latency: 3 cascade hits × 8 frames
    /// × 33 ms ≈ 800 ms instead of 400 ms. Acceptable.
    const CASCADE_PERIOD: u8 = 8;

    // Tracker: block-grid motion analysis on each captured frame.
    // Algorithm tuning (P-gain, block thresholds, dead zones, ...)
    // stays compile-time in `TrackerConfig::DEFAULT`. The
    // operator-tunable subset (lens FOV, EMA smoothing, orientation
    // flips) is overlaid from the persisted `STACKCHAN.RON` so a
    // calibration change doesn't need a re-flash. Falls back to the
    // tracker crate defaults when no SD config is loaded yet.
    let tracker_config = build_tracker_config().await;
    let mut tracker = Tracker::new(tracker_config);
    let mut last_step_at = Instant::now();
    // Cascade scratch lives in PSRAM (~120 KiB) and is reused for
    // every frame. `Box::leak` hands us a `&'static mut` view that
    // matches the camera task's lifetime — the rest of the firmware
    // never touches this buffer.
    let cascade_scratch: &'static mut CascadeScratch =
        alloc::boxed::Box::leak(alloc::boxed::Box::new(CascadeScratch::new()));
    // Frame counter mod `CASCADE_PERIOD` — the cascade runs only on
    // ticks where this == 0.
    let mut cascade_phase: u8 = 0;
    // Most recent face detection — replayed on intervening frames
    // so the engagement state machine sees a stable signal across
    // the full 30 FPS cadence (otherwise face_present would flicker
    // at the cascade period and never accumulate hits).
    let mut last_face: Option<FaceDetection> = None;
    // Last observed value of `LISTENING_HINT_SIGNAL`. Updated only
    // when `try_take` returns `Some` — the camera task and render
    // task tick independently, so a `try_take` between two render
    // publishes would otherwise read `None` and silently drop the
    // hint to `false` mid-listening-session.
    let mut is_listening: bool = false;

    loop {
        // Pick the buffer to fill on this iteration; the OTHER one
        // holds the most-recently-completed frame the render task is
        // (probably) reading. We use `Option::take()` so the slot
        // briefly holds `None` while the buffer lives inside the
        // `CameraTransfer` — the next iteration finds it `Some` again
        // either via `transfer.wait()` returning the buffer (success
        // path) or via the early-return error branch.
        let next_buf = if active_idx == 0 {
            buf_slot_a.take()
        } else {
            buf_slot_b.take()
        };
        let Some(next_buf) = next_buf else {
            defmt::error!("camera: ping-pong slot was unexpectedly empty; resyncing");
            Timer::after(Duration::from_millis(20)).await;
            continue;
        };

        let transfer = match camera.receive(next_buf) {
            Ok(t) => t,
            Err((e, cam, returned)) => {
                defmt::warn!(
                    "camera: DMA receive setup failed ({:?}); resyncing",
                    defmt::Debug2Format(&e),
                );
                camera = cam;
                if active_idx == 0 {
                    buf_slot_a = Some(returned);
                } else {
                    buf_slot_b = Some(returned);
                }
                Timer::after(Duration::from_millis(20)).await;
                continue;
            }
        };

        // Wait for the DMA to fill the buffer. CAM_STOP_EN + EofMode::
        // VsyncSignal makes the peripheral stop after one frame, so
        // is_done() flips true at the VSYNC edge that ends this frame.
        // The wait loop yields to embassy so other tasks (audio,
        // touch, sensors) keep running.
        loop {
            if transfer.is_done() {
                break;
            }
            // 1 ms granularity is well below the ~33 ms inter-frame
            // period and well above the embassy timer tick — accurate
            // enough to catch the EOF without burning CPU.
            Timer::after(Duration::from_millis(1)).await;
        }

        let (result, returned_camera, completed_buf) = transfer.wait();
        camera = returned_camera;
        if let Err(e) = result {
            defmt::warn!(
                "camera: DMA wait error ({:?}) — discarding frame",
                defmt::Debug2Format(&e),
            );
        } else {
            // Copy the DMA buffer into the matching scratch slot and
            // publish a `&'static [u8]` view to the render task.
            //
            // SAFETY: `scratch_ptrs[active_idx]` is a leaked-PSRAM
            // pointer valid for `scratch_len` bytes for the lifetime
            // of the binary. The ping-pong invariant ensures the
            // render task only reads the slot whose `active_idx` was
            // most recently signalled — the slot the camera task is
            // currently writing has not yet been signalled, so no
            // reader has a live `&[u8]` into it.
            let dst_ptr = scratch_ptrs[active_idx];
            let src = completed_buf.as_slice();
            let copy_len = src.len().min(scratch_len);
            unsafe {
                core::ptr::copy_nonoverlapping(src.as_ptr(), dst_ptr, copy_len);
            }
            let view: &'static [u8] = unsafe { core::slice::from_raw_parts(dst_ptr, copy_len) };
            CAMERA_FRAME_SIGNAL.signal(view);

            // Run the block-grid tracker on this frame and publish
            // the observation. `dt_ms` is the wall-clock interval
            // since the previous step — feeds the tracker's idle /
            // return-to-centre logic.
            let now = Instant::now();
            let dt_ms =
                u32::try_from(now.duration_since(last_step_at).as_millis()).unwrap_or(u32::MAX);
            last_step_at = now;
            let outcome = tracker.step(view, dt_ms);

            // Face cascade gating. Three layers:
            //
            // 1. Pick a scan ROI centroid:
            //    - Motion candidate present → scan around the largest
            //      blob (the moving thing is the most likely face).
            //    - No motion but `listening` → scan the frame centre
            //      so a still speaker is detected during voice
            //      attention (otherwise engagement stays Idle and the
            //      head only does the cocked-up listening tilt).
            //    - Otherwise → skip; let `last_face` go stale via the
            //      cascade-period miss path.
            // 2. Run only every `CASCADE_PERIOD`-th camera frame
            //    (cooperative time-share so the cascade's ~80–120 ms
            //    cost amortises across multiple 33 ms frames).
            // 3. On intervening frames replay `last_face` so the
            //    engagement state machine sees a stable face signal
            //    across the full capture cadence.
            //
            // FRAME_WIDTH/HEIGHT are u32 const QVGA dims; they're
            // statically less than u16::MAX (320, 240), so the cast is
            // safe — `u16::try_from` would panic-or-error on values
            // that the binary's compile-time constants make impossible.
            if let Some(hint) = LISTENING_HINT_SIGNAL.try_take() {
                is_listening = hint;
            }
            let listening = is_listening;
            let scoring_frame = cascade_phase == 0;
            cascade_phase = (cascade_phase + 1) % CASCADE_PERIOD;
            let scan_centroid = outcome
                .candidates
                .first()
                .map(|c| c.centroid)
                .or_else(|| listening.then_some((0.0, 0.0)));
            match (scan_centroid, scoring_frame) {
                (Some(centroid), true) => {
                    #[allow(
                        clippy::cast_possible_truncation,
                        reason = "FRAME_WIDTH=320, FRAME_HEIGHT=240; both fit u16 trivially"
                    )]
                    let det = FRONTAL_FACE.scan_around_centroid(
                        view,
                        FRAME_WIDTH as u16,
                        FRAME_HEIGHT as u16,
                        centroid,
                        CASCADE_ROI_DIM,
                        cascade_scratch,
                    );
                    last_face = det;
                }
                (Some(_), false) => {
                    // Mid-cascade-period: keep `last_face` from the
                    // previous scoring frame so engagement hysteresis
                    // sees a stable signal.
                }
                (None, _) => {
                    // No motion and not listening → forget the last
                    // face; engagement releases through the natural
                    // miss path.
                    last_face = None;
                }
            }

            // Translate the firmware-side per-blob list into the
            // engine-side mirror type. Both are heapless::Vec with
            // the same cap so this can never overflow.
            let mut candidates = heapless::Vec::new();
            for c in &outcome.candidates {
                let _ = candidates.push(TargetCandidate {
                    centroid: c.centroid,
                    cell_count: c.cell_count,
                });
            }
            let (face_present, face_centroid) = match last_face {
                Some(FaceDetection { centroid, .. }) => (true, Some(centroid)),
                None => (false, None),
            };
            CAMERA_TRACKING_SIGNAL.signal(TrackingObservation {
                target_pose: outcome.target,
                fired_cells: outcome.fired_cells,
                motion: motion_to_engine(outcome.motion),
                candidates,
                face_present,
                face_centroid,
            });

            // Honour any pending capture request — log frame stats +
            // a 32×24 RGB565 thumbnail strip over RTT, then persist
            // the raw frame to `/sd/CAPTURE.565`. The SD write blocks
            // the executor for ~200 ms; render will skip a few frames
            // during the write, which is acceptable for an
            // operator-triggered debug action.
            if CAMERA_CAPTURE_REQUEST.try_take().is_some() {
                let seq = CAPTURES_STARTED
                    .fetch_add(1, Ordering::Relaxed)
                    .wrapping_add(1);
                log_capture_stats(active_idx, view);
                save_capture_to_sd(view, seq).await;
            }
        }

        // Park the just-filled buffer back in the slot we took it from
        // and flip to the other slot for the next iteration.
        if active_idx == 0 {
            buf_slot_a = Some(completed_buf);
        } else {
            buf_slot_b = Some(completed_buf);
        }
        active_idx = (active_idx + 1) % BUFFER_COUNT;
    }
}

/// Allocate the two ping-pong DMA buffers + their descriptor tables.
///
/// Buffers go in PSRAM via `Box::leak` (300 KiB total — fits comfortably
/// alongside the 150 KiB avatar framebuffer in 8 MiB PSRAM).
/// Descriptors live in `StaticCell`-backed arrays in internal SRAM so
/// the GDMA engine can walk them without paying PSRAM read latency on
/// every chunk.
fn alloc_ping_pong() -> Result<(DmaRxBuf, DmaRxBuf), ()> {
    use alloc::vec;
    use esp_hal::dma::DmaDescriptor;
    use static_cell::StaticCell;

    static DESCS_A: StaticCell<[DmaDescriptor; DESCRIPTORS_PER_BUFFER]> = StaticCell::new();
    static DESCS_B: StaticCell<[DmaDescriptor; DESCRIPTORS_PER_BUFFER]> = StaticCell::new();

    let descs_a = DESCS_A.init([DmaDescriptor::EMPTY; DESCRIPTORS_PER_BUFFER]);
    let descs_b = DESCS_B.init([DmaDescriptor::EMPTY; DESCRIPTORS_PER_BUFFER]);

    let buf_a_vec: alloc::vec::Vec<u8> = vec![0u8; FRAME_BYTES];
    let buf_second_vec: alloc::vec::Vec<u8> = vec![0u8; FRAME_BYTES];
    let pingpong_a: &'static mut [u8] = alloc::boxed::Box::leak(buf_a_vec.into_boxed_slice());
    let pingpong_b: &'static mut [u8] = alloc::boxed::Box::leak(buf_second_vec.into_boxed_slice());

    let buf_a = DmaRxBuf::new(descs_a, pingpong_a).map_err(|_| ())?;
    let buf_b = DmaRxBuf::new(descs_b, pingpong_b).map_err(|_| ())?;
    Ok((buf_a, buf_b))
}

/// Allocate the two cross-task scratch slots and return raw pointers
/// + length.
///
/// Each slot is a leaked PSRAM-backed `Box<[u8]>` of [`FRAME_BYTES`].
/// We return `*mut u8` pointers so the camera task can hand-off
/// immutable views (`&'static [u8]`) to the render task without
/// running into the borrow checker's "can't have `&mut` and `&` at
/// the same time" rule. The hand-off is sound because of the
/// ping-pong alternation invariant — see the camera-task SAFETY
/// comment at the publish site.
///
/// Infallible — `alloc::vec!` panics on OOM, so by reaching the
/// return statement we know the allocation succeeded.
fn alloc_scratch_slots() -> ([*mut u8; BUFFER_COUNT], usize) {
    use alloc::vec;

    let v0: alloc::vec::Vec<u8> = vec![0u8; FRAME_BYTES];
    let v1: alloc::vec::Vec<u8> = vec![0u8; FRAME_BYTES];
    let s0: &'static mut [u8] = alloc::boxed::Box::leak(v0.into_boxed_slice());
    let s1: &'static mut [u8] = alloc::boxed::Box::leak(v1.into_boxed_slice());
    let len = s0.len();
    debug_assert_eq!(len, s1.len());
    ([s0.as_mut_ptr(), s1.as_mut_ptr()], len)
}

/// Log capture-frame stats + a 32×24 RGB565 thumbnail over RTT.
///
/// Stats: mean luminance (rough proxy from RGB565 channels), min/max
/// pixel values, frame index. Thumbnail: nearest-neighbour decimation
/// of 320×240 → 32×24. Total RTT cost ~1.5 KiB hex-dumped — fits
/// comfortably in a defmt frame.
#[allow(
    clippy::cast_possible_truncation,
    reason = "luminance bytes are bounded to 0..=255 by construction (Rec. 601 \
              weights sum to 100 and per-channel maxima are 255), so the u32→u8 \
              casts cannot truncate"
)]
fn log_capture_stats(buffer_idx: usize, frame: &[u8]) {
    /// Thumbnail width — 32 columns × 24 rows = 768 pixels = 1.5 KiB.
    const THUMB_W: usize = 32;
    /// Thumbnail height — paired with [`THUMB_W`].
    const THUMB_H: usize = 24;

    if frame.len() < FRAME_BYTES {
        defmt::warn!(
            "camera: capture frame undersized ({} < {})",
            frame.len(),
            FRAME_BYTES,
        );
        return;
    }

    // Stats: parse RGB565 (big-endian on this peripheral) and compute
    // a coarse luminance estimate. We sample every 4th pixel to keep
    // the math cheap while still reflecting real frame content.
    let mut sum_lum: u32 = 0;
    let mut min_lum: u8 = u8::MAX;
    let mut max_lum: u8 = 0;
    let mut samples: u32 = 0;
    for chunk in frame.chunks_exact(8) {
        // Parse one RGB565 pixel (big-endian). The peripheral's
        // ByteOrder default emits high byte first.
        let pixel = (u16::from(chunk[0]) << 8) | u16::from(chunk[1]);
        let r = u32::from((pixel >> 11) & 0x1F) * 255 / 31;
        let g = u32::from((pixel >> 5) & 0x3F) * 255 / 63;
        let b = u32::from(pixel & 0x1F) * 255 / 31;
        // Rec. 601 luma approx: 0.30 R + 0.59 G + 0.11 B
        let lum = ((30 * r + 59 * g + 11 * b) / 100) as u8;
        sum_lum += u32::from(lum);
        if lum < min_lum {
            min_lum = lum;
        }
        if lum > max_lum {
            max_lum = lum;
        }
        samples += 1;
    }
    let mean_lum = sum_lum.checked_div(samples).unwrap_or(0) as u8;

    defmt::info!(
        "camera: capture[{}] mean_lum={=u8} min={=u8} max={=u8} samples={=u32}",
        buffer_idx,
        mean_lum,
        min_lum,
        max_lum,
        samples,
    );

    // Step: width / 32 = 10 pixels horizontally; height / 24 = 10 rows.
    let stride_x = (FRAME_WIDTH as usize) / THUMB_W;
    let stride_y = (FRAME_HEIGHT as usize) / THUMB_H;
    let mut thumb = [0u16; THUMB_W * THUMB_H];
    for ty in 0..THUMB_H {
        for tx in 0..THUMB_W {
            let src_x = tx * stride_x;
            let src_y = ty * stride_y;
            let byte_idx = (src_y * (FRAME_WIDTH as usize) + src_x) * BYTES_PER_PIXEL;
            let pixel = (u16::from(frame[byte_idx]) << 8) | u16::from(frame[byte_idx + 1]);
            thumb[ty * THUMB_W + tx] = pixel;
        }
    }
    defmt::info!("camera: thumbnail (RGB565, 32x24): {=[?]}", thumb);
}

/// Compose a runtime [`TrackerConfig`] from
/// [`TrackerConfig::DEFAULT`] plus the operator-tunable overlay
/// from `STACKCHAN.RON` (lens FOV, EMA smoothing, orientation
/// flips). Returns the bare default if no config snapshot is
/// available yet (e.g. no SD card mounted).
async fn build_tracker_config() -> TrackerConfig {
    let mut cfg = TrackerConfig::DEFAULT;
    if let Some(snap) = crate::storage::CONFIG_SNAPSHOT.lock().await.as_ref() {
        cfg.fov_h_deg = snap.tracker.fov_h_deg;
        cfg.fov_v_deg = snap.tracker.fov_v_deg;
        cfg.target_smoothing_alpha = snap.tracker.target_smoothing_alpha;
        cfg.flip_x = snap.tracker.flip_x;
        cfg.flip_y = snap.tracker.flip_y;
        defmt::info!(
            "camera: tracker overlay applied (fov_h={=f32} fov_v={=f32} alpha={=f32} flip_x={=bool} flip_y={=bool})",
            cfg.fov_h_deg,
            cfg.fov_v_deg,
            cfg.target_smoothing_alpha,
            cfg.flip_x,
            cfg.flip_y,
        );
    } else {
        defmt::info!("camera: tracker overlay skipped — no SD config snapshot");
    }
    cfg
}

/// Persist capture `seq` to `/sd/CAPTURE.565`. Logs success
/// (with byte count + filename) or the failure mode the operator
/// needs to act on (no SD mounted, SPI/FAT error). Never panics.
async fn save_capture_to_sd(frame: &[u8], seq: u32) {
    let result = crate::storage::with_storage(|s| {
        CAPTURE_STORED.store(0, Ordering::Relaxed);
        s.write_capture(frame)
            .inspect(|()| CAPTURE_STORED.store(seq, Ordering::Relaxed))
    })
    .await;
    match result {
        Some(Ok(())) => defmt::info!(
            "camera: capture saved to /sd/CAPTURE.565 ({=usize} bytes raw RGB565 BE)",
            frame.len()
        ),
        Some(Err(e)) => defmt::warn!("camera: capture write failed ({})", e),
        None => defmt::warn!("camera: capture skipped — no SD mounted"),
    }
}

/// Park the task forever. Used when init fails irrecoverably so the
/// rest of the firmware (avatar, audio, etc.) keeps running without
/// the camera. The `60 s` interval is arbitrary — the task is parked,
/// not polling.
async fn park_forever() -> ! {
    loop {
        Timer::after(Duration::from_secs(60)).await;
    }
}
