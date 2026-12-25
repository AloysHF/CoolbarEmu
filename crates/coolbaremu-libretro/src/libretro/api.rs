// libretro API implementation for the Coolbar/CBE emulator.

#![allow(static_mut_refs)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use super::callbacks;
use super::constants::*;
use super::options;
use super::types::*;
use coolbaremu_core::{
    decode_machine, encode_machine, load_orientation_overrides,
    virtual_keypad::{self, KeypadHold, KeypadOrientation, Layout},
    CbeArchive, CoolbarMachine, AUDIO_SAMPLE_RATE, DEFAULT_INSTRUCTION_LIMIT, GUEST_FRAME_RATE,
    SERIALIZED_SIZE,
};
use std::ffi::{c_char, c_void, CStr};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};

const DISPLAY_WIDTH: u32 = 240;
const DISPLAY_HEIGHT: u32 = 400;
/// Frontend framebuffer bounds that fit both presented orientations and the
/// optional phone keypad. A portrait screen adds a dock below (bounded by
/// [`MAX_DISPLAY_HEIGHT`]); a landscape screen adds two side rails flanking
/// the 400 px wide guest view, so [`MAX_DISPLAY_WIDTH`] must cover that
/// widened canvas.
const MAX_DISPLAY_WIDTH: u32 = 720;
const MAX_DISPLAY_HEIGHT: u32 = 700;
/// Frontend pacing rate reported through the AV info.
///
/// The rate only decides how often the frontend calls `retro_run`; the
/// guest still advances its own 100 ms screen tick on every
/// [`PACING_FPS`] / [`GUEST_FRAME_RATE`] th call. It must be a rate the
/// frontend can pace on its own: RetroArch derives the automatic swap
/// interval from this value and caps it at 4, so reporting the 10 Hz
/// guest rate made silent games run at the display refresh rate
/// (issue #43). 60 Hz matches the common display refresh rates exactly,
/// and the audio stream always flows at this rate (silence-padded while
/// the guest is quiet), so audio-sync pacing keeps the speed exact
/// everywhere else.
const PACING_FPS: u32 = 60;
/// Stereo frames submitted to the frontend per `retro_run` call. The
/// guest produces `AUDIO_SAMPLE_RATE / GUEST_FRAME_RATE` frames per
/// tick, so the constant flow averages to the same 44.1 kHz stream.
const PACING_SAMPLES_PER_RUN: usize = (AUDIO_SAMPLE_RATE / PACING_FPS) as usize;
const PERFORMANCE_LEVEL: u32 = 3;
/// Optional user orientation overrides looked up below the frontend system
/// directory at `<system>/coolbaremu/coolbaremu_orientation.csv`.
const ORIENTATION_PROFILE_DIR: &str = "coolbaremu";
const ORIENTATION_PROFILE_FILE: &str = "coolbaremu_orientation.csv";

/// Converts frontend frames into guest screen ticks.
///
/// Each `retro_run` call contributes `GUEST_FRAME_RATE / PACING_FPS` of
/// a guest tick; the tick runs when the accumulated credit reaches a
/// whole tick. This keeps the guest rate exact at
/// `GUEST_FRAME_RATE` ticks per second regardless of how often the
/// frontend paces the core.
struct GuestTickPacer {
    /// Outstanding credit in 1/PACING_FPS frontend-frame units.
    credit: u32,
}

impl GuestTickPacer {
    fn new() -> Self {
        Self { credit: 0 }
    }

    /// Record one frontend frame and return the due guest tick count.
    fn advance(&mut self) -> u32 {
        self.credit += GUEST_FRAME_RATE;
        let mut ticks = 0;
        while self.credit >= PACING_FPS {
            self.credit -= PACING_FPS;
            ticks += 1;
        }
        ticks
    }
}

/// Loaded emulator state shared by the libretro entry points.
struct Emulator {
    archive: CbeArchive,
    machine: CoolbarMachine,
    instruction_limit: u64,
    stopped: bool,
    virtual_keypad: bool,
    /// Guest key currently held by the keypad, merged into each key poll.
    keypad: KeypadHold,
    /// Last pressed guest framebuffer coordinate, used to release the pointer
    /// at its last position even when the frontend reports neutral (0, 0).
    last_pointer: Option<(i32, i32)>,
    content_crc32: u32,
    /// Display size last reported to the frontend, to detect geometry changes
    /// from a live orientation override.
    presented_size: (u32, u32),
    /// Guest tick credit accumulated from the frontend pacing rate.
    tick_pacer: GuestTickPacer,
}

/// Global emulator instance.
static mut EMULATOR: Option<Emulator> = None;

/// Guest screen plus the optional keypad area, in frontend coordinates.
///
/// With the keypad enabled a portrait screen grows downward (dock below the
/// game); a landscape screen grows sideways (side rails flanking the centred
/// game view).
fn presented_size_for(
    machine: &CoolbarMachine,
    virtual_keypad: bool,
    orientation: KeypadOrientation,
) -> (u32, u32) {
    let (width, height) = machine.display_size();
    if !virtual_keypad {
        return (width, height);
    }
    Layout::with_orientation(width, height, orientation).canvas_size()
}

/// Ask the frontend which way its display is oriented.
///
/// Frontends that do not know (or do not implement the private extension)
/// leave the layout on the guest screen aspect ratio.
fn host_keypad_orientation() -> KeypadOrientation {
    let mut landscape: u32 = 0;
    if !callbacks::environment(
        RETRO_ENVIRONMENT_GET_HOST_ORIENTATION,
        &mut landscape as *mut u32 as *mut c_void,
    ) {
        return KeypadOrientation::Auto;
    }
    if landscape != 0 {
        KeypadOrientation::Landscape
    } else {
        KeypadOrientation::Portrait
    }
}

/// Presented size of the loaded content, or the portrait default before load.
fn presented_size() -> (u32, u32) {
    unsafe {
        EMULATOR
            .as_ref()
            .map(|emulator| {
                presented_size_for(
                    &emulator.machine,
                    emulator.virtual_keypad,
                    host_keypad_orientation(),
                )
            })
            .unwrap_or((DISPLAY_WIDTH, DISPLAY_HEIGHT))
    }
}

/// Run `body`, turning a panic into `fallback`.
///
/// A panic must never unwind across the C ABI: the frontend is a host process
/// (RetroArch, a mobile app) that would be torn down with us. Swallowing the
/// panic keeps the session recoverable and leaves a log entry behind.
fn guard<T>(fallback: T, body: impl FnOnce() -> T) -> T {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(body)) {
        Ok(value) => value,
        Err(payload) => {
            let detail = payload
                .downcast_ref::<&str>()
                .map(|text| (*text).to_owned())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".to_owned());
            log::error!("CoolbarEmu libretro entry point panicked: {detail}");
            fallback
        }
    }
}

// ============================================================
// Callback registration
// ============================================================

#[no_mangle]
pub extern "C" fn retro_set_environment(cb: retro_environment_t) {
    callbacks::set_environment(cb);
    // Declare core options as early as possible so the frontend can show them
    // before any content is loaded.
    options::set_core_options();
}

#[no_mangle]
pub extern "C" fn retro_set_video_refresh(cb: retro_video_refresh_t) {
    callbacks::set_video_refresh(cb);
}

#[no_mangle]
pub extern "C" fn retro_set_audio_sample(cb: retro_audio_sample_t) {
    callbacks::set_audio_sample(cb);
}

#[no_mangle]
pub extern "C" fn retro_set_audio_sample_batch(cb: retro_audio_sample_batch_t) {
    callbacks::set_audio_sample_batch(cb);
}

#[no_mangle]
pub extern "C" fn retro_set_input_poll(cb: retro_input_poll_t) {
    callbacks::set_input_poll(cb);
}

#[no_mangle]
pub extern "C" fn retro_set_input_state(cb: retro_input_state_t) {
    callbacks::set_input_state(cb);
}

#[no_mangle]
pub extern "C" fn retro_set_controller_port_device(_port: u32, _device: u32) {
    // The feature-phone keypad is exposed as a single RetroPad.
}

// ============================================================
// Lifecycle
// ============================================================

#[no_mangle]
pub extern "C" fn retro_api_version() -> u32 {
    RETRO_API_VERSION
}

#[no_mangle]
pub extern "C" fn retro_init() {
    guard((), || {
        callbacks::init_log();
        super::logger::init();
        log::info!("CoolbarEmu libretro core initialized");
    })
}

#[no_mangle]
pub extern "C" fn retro_deinit() {
    guard((), || {
        unsafe {
            EMULATOR = None;
        }
        log::info!("CoolbarEmu libretro core deinitialized");
    })
}

#[no_mangle]
pub extern "C" fn retro_get_system_info(info: *mut retro_system_info) {
    guard((), || unsafe {
        (*info) = retro_system_info {
            library_name: c"CoolbarEmu".as_ptr(),
            library_version: concat!(env!("CARGO_PKG_VERSION"), "\0").as_ptr() as *const c_char,
            valid_extensions: c"cbe".as_ptr(),
            need_fullpath: true,
            block_extract: false,
        };
    })
}

#[no_mangle]
pub extern "C" fn retro_get_system_av_info(info: *mut retro_system_av_info) {
    guard((), || {
        let (base_width, base_height) = presented_size();
        unsafe {
            (*info) = retro_system_av_info {
                geometry: retro_game_geometry {
                    base_width,
                    base_height,
                    max_width: MAX_DISPLAY_WIDTH,
                    max_height: MAX_DISPLAY_HEIGHT,
                    aspect_ratio: base_width as f32 / base_height as f32,
                },
                timing: retro_system_timing {
                    fps: PACING_FPS as f64,
                    sample_rate: AUDIO_SAMPLE_RATE as f64,
                },
            };
        }
    })
}

// ============================================================
// Content lifecycle
// ============================================================

#[no_mangle]
pub extern "C" fn retro_load_game(info: *const retro_game_info) -> bool {
    guard(false, || unsafe {
        if info.is_null() {
            return fail(MISSING_CONTENT_PATH);
        }
        let game_info = &*info;
        if game_info.path.is_null() {
            return fail(MISSING_CONTENT_PATH);
        }
        let path = match CStr::from_ptr(game_info.path).to_str() {
            Ok(path) => path,
            Err(error) => {
                return fail(&format!(
                    "Coolbar: the content path is not valid UTF-8 ({error})."
                ));
            }
        };

        let pixel_format = retro_pixel_format::RETRO_PIXEL_FORMAT_XRGB8888;
        if !callbacks::environment(
            RETRO_ENVIRONMENT_SET_PIXEL_FORMAT,
            &pixel_format as *const _ as *mut c_void,
        ) {
            return fail("Coolbar: this frontend does not support XRGB8888 video.");
        }

        register_input_descriptors();

        callbacks::environment(
            RETRO_ENVIRONMENT_SET_PERFORMANCE_LEVEL,
            &PERFORMANCE_LEVEL as *const _ as *mut c_void,
        );

        // User orientation entries must be registered before the machine is
        // created, which is where the automatic profile is resolved.
        load_user_orientation_profile();

        match load_machine(Path::new(path)) {
            Ok((archive, mut machine)) => {
                if let Err(error) = machine.boot(DEFAULT_INSTRUCTION_LIMIT) {
                    return fail(&format!(
                        "Coolbar: failed to boot this application.\n{error:#}"
                    ));
                }
                log::info!("Game loaded: {path}");
                let content_crc32 = crc32fast::hash(archive.bytes());
                let presented_size = machine.display_size();
                EMULATOR = Some(Emulator {
                    archive,
                    machine,
                    instruction_limit: DEFAULT_INSTRUCTION_LIMIT,
                    stopped: false,
                    virtual_keypad: false,
                    keypad: KeypadHold::default(),
                    last_pointer: None,
                    content_crc32,
                    presented_size,
                    tick_pacer: GuestTickPacer::new(),
                });
                if let Some(emulator) = EMULATOR.as_mut() {
                    apply_core_options(emulator);
                    emulator.presented_size = presented_size_for(
                        &emulator.machine,
                        emulator.virtual_keypad,
                        host_keypad_orientation(),
                    );
                    register_memory_maps(emulator);
                }
                true
            }
            Err(error) => fail(&format!(
                "Coolbar: failed to load this game.\n{error:#}\n\nSupported content: a .cbe application file."
            )),
        }
    })
}

const MISSING_CONTENT_PATH: &str =
    "The frontend passed no content path; this core loads content from a file path only.";

/// Report a load failure to both the log and the frontend's on-screen message.
fn fail(message: &str) -> bool {
    log::error!("{message}");
    callbacks::show_message(message, 240);
    false
}

#[no_mangle]
pub extern "C" fn retro_load_game_special(
    _type: u32,
    _info: *const retro_game_info,
    _num: usize,
) -> bool {
    false
}

#[no_mangle]
pub extern "C" fn retro_unload_game() {
    guard((), || {
        unsafe {
            EMULATOR = None;
        }
        log::info!("Game unloaded");
    })
}

#[no_mangle]
pub extern "C" fn retro_run() {
    guard((), || unsafe {
        let Some(emulator) = EMULATOR.as_mut() else {
            log::warn!("retro_run called before loading a game");
            return;
        };

        if options::core_options_changed() {
            apply_core_options(emulator);
        }

        let orientation = host_keypad_orientation();

        callbacks::input_poll();
        // Pointer first: it resolves the keypad press, then the merged key
        // pass applies keyboard + RetroPad + keypad as one logical OR.
        update_pointer(emulator, orientation);
        update_phone_keys(emulator);

        if !emulator.stopped {
            for _ in 0..emulator.tick_pacer.advance() {
                if let Err(error) = emulator.machine.run_frame(emulator.instruction_limit) {
                    log::warn!("CBE frame callback stopped: {error:#}");
                    emulator.stopped = true;
                    break;
                }
            }
        }

        // Publish geometry after guest drawing can resolve the active LCD mode.
        let (presented_width, presented_height) =
            presented_size_for(&emulator.machine, emulator.virtual_keypad, orientation);
        if (presented_width, presented_height) != emulator.presented_size {
            notify_display_geometry(presented_width, presented_height);
            emulator.presented_size = (presented_width, presented_height);
        }

        // Present the last valid guest framebuffer even after a stop. With the
        // keypad enabled the canvas grows (downwards in portrait, sideways in
        // landscape) and the guest view is copied at the layout's guest origin.
        // With the keypad disabled the canvas is the guest screen itself, so
        // the guest origin is (0, 0) even when the layout would place rails.
        let (display_width, display_height) = emulator.machine.display_size();
        let layout = Layout::with_orientation(display_width, display_height, orientation);
        let (guest_x, guest_y) = if emulator.virtual_keypad {
            (layout.guest_x() as usize, layout.guest_y() as usize)
        } else {
            (0, 0)
        };
        let mut pixels = vec![0xFF10_161C; presented_width as usize * presented_height as usize];
        let guest_pixels = emulator.machine.frame_pixels();
        for (row, guest_row) in guest_pixels.chunks(display_width as usize).enumerate() {
            let dst_start = (row + guest_y) * presented_width as usize + guest_x;
            for (dst, src) in pixels[dst_start..dst_start + display_width as usize]
                .iter_mut()
                .zip(guest_row.iter().copied())
            {
                *dst = 0xFF00_0000 | src;
            }
        }
        if emulator.virtual_keypad {
            virtual_keypad::draw_with_orientation(
                &mut pixels,
                presented_width,
                presented_height,
                display_width,
                display_height,
                orientation,
                emulator.machine.held_keys(),
            );
        }
        callbacks::video_refresh(
            pixels.as_ptr() as *const c_void,
            presented_width,
            presented_height,
            (presented_width * 4) as usize,
        );

        // Keep the sample flow at exactly the reported pacing rate: the
        // frontend paces the core by audio sync, so a silent guest must
        // still submit silence or the frontend would fall back to
        // display-rate pacing and the game would run too fast (issue #43).
        let mut samples = emulator.machine.take_audio_samples(PACING_SAMPLES_PER_RUN);
        samples.resize(PACING_SAMPLES_PER_RUN * 2, 0);
        callbacks::audio_sample_batch(samples.as_ptr(), PACING_SAMPLES_PER_RUN);
    })
}

fn load_machine(path: &Path) -> anyhow::Result<(CbeArchive, CoolbarMachine)> {
    let archive = CbeArchive::load(path)?;
    let mut machine = CoolbarMachine::new(&archive)?;
    machine.enable_install_export(&archive);
    Ok((archive, machine))
}

/// Return the entry of `dir` whose name equals `name` exactly.
///
/// Directory entries are compared instead of opening `dir/name` directly
/// because Windows would match names that differ only in case.
fn exact_child(dir: &Path, name: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .find(|entry| entry.file_name().to_str() == Some(name))
        .map(|entry| entry.path())
}

/// Resolve the optional orientation profile below the frontend system directory.
fn orientation_profile_path(system_dir: &Path) -> Option<PathBuf> {
    exact_child(system_dir, ORIENTATION_PROFILE_DIR)
        .filter(|path| path.is_dir())
        .and_then(|core_dir| exact_child(&core_dir, ORIENTATION_PROFILE_FILE))
        .filter(|path| path.is_file())
}

/// Load the optional user orientation profile once per process.
///
/// The profile is read from the fixed frontend support layout
/// `<system_dir>/coolbaremu/coolbaremu_orientation.csv`. Browser frontends
/// expose the wasm filesystem root as the system directory, so the same
/// archive path `coolbaremu/coolbaremu_orientation.csv` applies there. A
/// missing or invalid file is non-fatal because the built-in profile still
/// applies.
fn load_user_orientation_profile() {
    static LOADED: AtomicBool = AtomicBool::new(false);
    if LOADED.swap(true, Ordering::Relaxed) {
        return;
    }
    let mut system_dir: *const c_char = ptr::null();
    let ok = callbacks::environment(
        RETRO_ENVIRONMENT_GET_SYSTEM_DIRECTORY,
        &mut system_dir as *mut _ as *mut c_void,
    );
    if !ok || system_dir.is_null() {
        log::info!("No user orientation profile loaded (no system directory)");
        return;
    }
    let Ok(dir) = unsafe { CStr::from_ptr(system_dir) }.to_str() else {
        log::info!("No user orientation profile loaded (system directory is not UTF-8)");
        return;
    };
    if dir.is_empty() {
        log::info!("No user orientation profile loaded (empty system directory)");
        return;
    }
    let expected = Path::new(dir)
        .join(ORIENTATION_PROFILE_DIR)
        .join(ORIENTATION_PROFILE_FILE);
    let Some(path) = orientation_profile_path(Path::new(dir)) else {
        log::info!("No user orientation profile at {}", expected.display());
        return;
    };
    match load_orientation_overrides(&path) {
        Ok(count) => {
            log::info!(
                "Loaded {count} user orientation entries from {}",
                path.display()
            );
        }
        Err(error) => log::info!("Ignoring orientation profile {}: {error:#}", path.display()),
    }
}

fn input_descriptors() -> [retro_input_descriptor; 12] {
    [
        retro_input_descriptor {
            port: 0,
            device: RETRO_DEVICE_JOYPAD,
            index: 0,
            id: RETRO_DEVICE_ID_JOYPAD_UP,
            description: c"D-Pad Up".as_ptr(),
        },
        retro_input_descriptor {
            port: 0,
            device: RETRO_DEVICE_JOYPAD,
            index: 0,
            id: RETRO_DEVICE_ID_JOYPAD_DOWN,
            description: c"D-Pad Down".as_ptr(),
        },
        retro_input_descriptor {
            port: 0,
            device: RETRO_DEVICE_JOYPAD,
            index: 0,
            id: RETRO_DEVICE_ID_JOYPAD_LEFT,
            description: c"D-Pad Left".as_ptr(),
        },
        retro_input_descriptor {
            port: 0,
            device: RETRO_DEVICE_JOYPAD,
            index: 0,
            id: RETRO_DEVICE_ID_JOYPAD_RIGHT,
            description: c"D-Pad Right".as_ptr(),
        },
        retro_input_descriptor {
            port: 0,
            device: RETRO_DEVICE_JOYPAD,
            index: 0,
            id: RETRO_DEVICE_ID_JOYPAD_A,
            description: c"Left Soft Key".as_ptr(),
        },
        retro_input_descriptor {
            port: 0,
            device: RETRO_DEVICE_JOYPAD,
            index: 0,
            id: RETRO_DEVICE_ID_JOYPAD_B,
            description: c"Right Soft Key".as_ptr(),
        },
        retro_input_descriptor {
            port: 0,
            device: RETRO_DEVICE_JOYPAD,
            index: 0,
            id: RETRO_DEVICE_ID_JOYPAD_X,
            description: c"Star (*) Key".as_ptr(),
        },
        retro_input_descriptor {
            port: 0,
            device: RETRO_DEVICE_JOYPAD,
            index: 0,
            id: RETRO_DEVICE_ID_JOYPAD_Y,
            description: c"Hash (#) Key".as_ptr(),
        },
        retro_input_descriptor {
            port: 0,
            device: RETRO_DEVICE_JOYPAD,
            index: 0,
            id: RETRO_DEVICE_ID_JOYPAD_START,
            description: c"Confirm".as_ptr(),
        },
        retro_input_descriptor {
            port: 0,
            device: RETRO_DEVICE_JOYPAD,
            index: 0,
            id: RETRO_DEVICE_ID_JOYPAD_L3,
            description: c"Number Layer (Hold)".as_ptr(),
        },
        retro_input_descriptor {
            port: 0,
            device: RETRO_DEVICE_POINTER,
            index: 0,
            id: RETRO_DEVICE_ID_POINTER_PRESSED,
            description: c"Touch / Virtual Keypad".as_ptr(),
        },
        retro_input_descriptor {
            port: 0,
            device: RETRO_DEVICE_NONE,
            index: 0,
            id: 0,
            description: ptr::null(),
        },
    ]
}

fn register_input_descriptors() {
    let descriptors = input_descriptors();
    callbacks::environment(
        RETRO_ENVIRONMENT_SET_INPUT_DESCRIPTORS,
        descriptors.as_ptr() as *mut c_void,
    );
}

fn register_memory_maps(emulator: &mut Emulator) {
    let regions = emulator.machine.memory_regions();
    let mut descriptors: Vec<retro_memory_descriptor> = Vec::with_capacity(regions.len() + 1);
    for region in &regions {
        let Some(ptr) = emulator.machine.memory_pointer(region.base) else {
            continue;
        };
        let mut flags = 0u64;
        if region.base == CoolbarMachine::system_ram_base() {
            flags |= RETRO_MEMDESC_SYSTEM_RAM;
        }
        if region.base == CoolbarMachine::video_ram_base() {
            flags |= RETRO_MEMDESC_VIDEO_RAM;
        }
        descriptors.push(retro_memory_descriptor {
            flags,
            ptr: ptr.cast(),
            offset: 0,
            start: region.base as usize,
            select: 0,
            disconnect: 0,
            len: region.size,
            addrspace: c"Coolbar".as_ptr(),
        });
    }
    descriptors.push(retro_memory_descriptor {
        flags: 0,
        ptr: ptr::null_mut(),
        offset: 0,
        start: 0,
        select: 0,
        disconnect: 0,
        len: 0,
        addrspace: ptr::null(),
    });

    let map = retro_memory_map {
        descriptors: descriptors.as_ptr(),
        num_descriptors: descriptors.len() as u32,
    };
    if callbacks::environment(
        RETRO_ENVIRONMENT_SET_MEMORY_MAPS,
        &map as *const _ as *mut c_void,
    ) {
        log::info!("Registered guest memory descriptors");
    } else {
        log::warn!("Frontend did not accept guest memory descriptors");
    }
}

/// Apply the frontend core option selections to the running emulator.
fn apply_core_options(emulator: &mut Emulator) {
    let options = options::read_core_options(options::get_core_option);
    emulator.machine.set_volume(options.volume);
    emulator.virtual_keypad = options.virtual_keypad;
    if !emulator.virtual_keypad {
        emulator.keypad.clear();
    }
    emulator.machine.set_auto_bgm(options.auto_bgm);
    emulator.machine.set_orientation(options.orientation);
    emulator.machine.resolve_auto_orientation(&emulator.archive);
    super::logger::set_debug_logging(options.debug_logging);
    log::info!(
        "Core options applied: volume={} virtual_keypad={} auto_bgm={} debug_logging={} orientation={:?}",
        options.volume,
        options.virtual_keypad,
        options.auto_bgm,
        options.debug_logging,
        options.orientation
    );
}

/// Report a changed presented geometry (from a live orientation override) so
/// the frontend resizes instead of stretching the previous viewport.
fn notify_display_geometry(width: u32, height: u32) {
    let geometry = retro_game_geometry {
        base_width: width,
        base_height: height,
        max_width: MAX_DISPLAY_WIDTH,
        max_height: MAX_DISPLAY_HEIGHT,
        aspect_ratio: width as f32 / height as f32,
    };
    if callbacks::environment(
        RETRO_ENVIRONMENT_SET_GEOMETRY,
        &geometry as *const _ as *mut c_void,
    ) {
        log::info!("Frontend accepted display geometry {width}x{height}");
    } else {
        log::warn!("Frontend did not accept display geometry {width}x{height}");
    }
}

/// Analog stick deflection (of the 0x7fff full range) required before a
/// direction counts, matching the standalone gamepad mapper's 0.5 deadzone.
const ANALOG_DEADZONE: i16 = 0x4000;

/// Map RetroPad buttons and analog sticks onto phone keypad ABI key states.
///
/// Returns one entry per guest key so every key is written each poll and
/// releases propagate. Pure so the shared RetroPad layout can be unit-tested
/// without a frontend; kept in lockstep with the standalone `GamepadMapper`.
fn retro_pad_key_states(
    is_pressed: impl Fn(u32) -> bool,
    analog: impl Fn(u32, u32) -> i16,
) -> [(u8, bool); 19] {
    // libretro analog axes report +Y downwards; the guest D-pad does not.
    let stick_up = analog(RETRO_DEVICE_INDEX_ANALOG_LEFT, RETRO_DEVICE_ID_ANALOG_Y)
        < -ANALOG_DEADZONE
        || analog(RETRO_DEVICE_INDEX_ANALOG_RIGHT, RETRO_DEVICE_ID_ANALOG_Y) < -ANALOG_DEADZONE;
    let stick_down = analog(RETRO_DEVICE_INDEX_ANALOG_LEFT, RETRO_DEVICE_ID_ANALOG_Y)
        > ANALOG_DEADZONE
        || analog(RETRO_DEVICE_INDEX_ANALOG_RIGHT, RETRO_DEVICE_ID_ANALOG_Y) > ANALOG_DEADZONE;
    let stick_left = analog(RETRO_DEVICE_INDEX_ANALOG_LEFT, RETRO_DEVICE_ID_ANALOG_X)
        < -ANALOG_DEADZONE
        || analog(RETRO_DEVICE_INDEX_ANALOG_RIGHT, RETRO_DEVICE_ID_ANALOG_X) < -ANALOG_DEADZONE;
    let stick_right = analog(RETRO_DEVICE_INDEX_ANALOG_LEFT, RETRO_DEVICE_ID_ANALOG_X)
        > ANALOG_DEADZONE
        || analog(RETRO_DEVICE_INDEX_ANALOG_RIGHT, RETRO_DEVICE_ID_ANALOG_X) > ANALOG_DEADZONE;

    let up = is_pressed(RETRO_DEVICE_ID_JOYPAD_UP) || stick_up;
    let down = is_pressed(RETRO_DEVICE_ID_JOYPAD_DOWN) || stick_down;
    let left = is_pressed(RETRO_DEVICE_ID_JOYPAD_LEFT) || stick_left;
    let right = is_pressed(RETRO_DEVICE_ID_JOYPAD_RIGHT) || stick_right;

    // Number layer: holding L3 turns the pad into a numeric keypad. The
    // layout is grouped for easy recall — directions are 1-4 (up, down, left,
    // right), face buttons are 5-8 (A, B, X, Y), Start is 9, and L is 0.
    // Directions accept the D-pad and the sticks alike. L3 itself sends
    // nothing while the layer is engaged, and the pad's normal keys are
    // suppressed until it is released.
    if is_pressed(RETRO_DEVICE_ID_JOYPAD_L3) {
        return [
            (0, is_pressed(RETRO_DEVICE_ID_JOYPAD_L)),
            (1, up),
            (2, down),
            (3, left),
            (4, right),
            (5, is_pressed(RETRO_DEVICE_ID_JOYPAD_A)),
            (6, is_pressed(RETRO_DEVICE_ID_JOYPAD_B)),
            (7, is_pressed(RETRO_DEVICE_ID_JOYPAD_X)),
            (8, is_pressed(RETRO_DEVICE_ID_JOYPAD_Y)),
            (9, is_pressed(RETRO_DEVICE_ID_JOYPAD_START)),
            // The pad's non-digit keys stay released while the layer is on.
            (12, false),
            (13, false),
            (14, false),
            (15, false),
            (16, false),
            (17, false),
            (18, false),
            (19, false),
            (20, false),
        ];
    }

    [
        (0, false),
        (1, false),
        (2, false),
        (3, false),
        (4, false),
        (5, false),
        (6, false),
        (7, false),
        (8, false),
        (9, false),
        (12, is_pressed(RETRO_DEVICE_ID_JOYPAD_A)),
        (13, is_pressed(RETRO_DEVICE_ID_JOYPAD_B)),
        (14, is_pressed(RETRO_DEVICE_ID_JOYPAD_START)),
        (15, left),
        (16, right),
        (17, up),
        (18, down),
        (19, is_pressed(RETRO_DEVICE_ID_JOYPAD_X)),
        (20, is_pressed(RETRO_DEVICE_ID_JOYPAD_Y)),
    ]
}

/// Map polled keyboard keys onto phone keypad ABI key states.
///
/// The layout mirrors the standalone `DEFAULT_KEY_MAP` one-to-one so the
/// same physical keys drive the same guest keys in both frontends. Every
/// guest key is listed so releases propagate on each poll.
fn keyboard_key_states(is_pressed: impl Fn(u32) -> bool) -> [(u8, bool); 21] {
    let digit = |index: u32| is_pressed(RETROK_0 + index);
    [
        (0, digit(0)),
        (1, digit(1)),
        (2, digit(2)),
        (3, digit(3)),
        (4, digit(4)),
        (5, digit(5)),
        (6, digit(6)),
        (7, digit(7)),
        (8, digit(8)),
        (9, digit(9)),
        (12, is_pressed(RETROK_x)),
        (13, is_pressed(RETROK_z)),
        (14, is_pressed(RETROK_RETURN)),
        (15, is_pressed(RETROK_LEFT)),
        (16, is_pressed(RETROK_RIGHT)),
        (17, is_pressed(RETROK_UP)),
        (18, is_pressed(RETROK_DOWN)),
        (19, is_pressed(RETROK_s)),
        (20, is_pressed(RETROK_a)),
        // Unused guest codes 10/11 stay released so the mask is complete.
        (10, false),
        (11, false),
    ]
}

/// Map RetroPad buttons and the keyboard to phone keypad ABI key codes.
///
/// Keyboard, pad and the on-screen keypad combine into one bitmask that is
/// written once per frame. Writing them as separate passes would flip a key
/// twice per frame — the keyboard pass releases every key it does not see, so
/// a held on-screen button would be released and pressed again on each frame,
/// and the guest would treat one tap as a new press every frame. Digits 0-9 are
/// keyboard-only.
fn update_phone_keys(emulator: &mut Emulator) {
    let joypad = |id: u32| callbacks::input_state(0, RETRO_DEVICE_JOYPAD, 0, id) != 0;
    let analog = |index: u32, id: u32| callbacks::input_state(0, RETRO_DEVICE_ANALOG, index, id);
    let pad = retro_pad_key_states(joypad, analog);
    let keyboard =
        keyboard_key_states(|key| callbacks::input_state(0, RETRO_DEVICE_KEYBOARD, 0, key) != 0);
    let mut keys = 0u32;
    for (key, pressed) in keyboard {
        let pad_held = pad.iter().any(|(code, down)| *code == key && *down);
        if pressed || pad_held {
            keys |= 1u32 << key;
        }
    }
    if let Some(key) = emulator.keypad.held() {
        keys |= 1u32 << key;
    }
    emulator.machine.set_key_bits(keys);
}

/// Map RetroArch pointer coordinates (-0x7fff..0x7fff) to the displayed screen.
fn pointer_to_screen(value: i32, screen_size: i32) -> i32 {
    let numerator = (value.saturating_add(0x7fff)) as i64 * screen_size as i64 + 0x7fff;
    (numerator / 0xFFFF).clamp(0, (screen_size - 1).max(0) as i64) as i32
}

/// Poll the libretro pointer device (mouse or touchscreen) into the machine.
///
/// Pointer coordinates arrive in the presented display space and are mapped
/// back to guest framebuffer coordinates so taps stay correct on the rotated
/// 400x240 landscape output.
fn update_pointer(emulator: &mut Emulator, orientation: KeypadOrientation) {
    let x = callbacks::input_state(0, RETRO_DEVICE_POINTER, 0, RETRO_DEVICE_ID_POINTER_X);
    let y = callbacks::input_state(0, RETRO_DEVICE_POINTER, 0, RETRO_DEVICE_ID_POINTER_Y);
    let pressed =
        callbacks::input_state(0, RETRO_DEVICE_POINTER, 0, RETRO_DEVICE_ID_POINTER_PRESSED) != 0;

    let (display_width, display_height) = emulator.machine.display_size();
    let (canvas_width, canvas_height) =
        presented_size_for(&emulator.machine, emulator.virtual_keypad, orientation);
    let canvas_x = pointer_to_screen(x as i32, canvas_width as i32);
    let canvas_y = pointer_to_screen(y as i32, canvas_height as i32);

    let layout = Layout::with_orientation(display_width, display_height, orientation);
    let in_keypad = emulator.virtual_keypad && layout.in_keypad_area(canvas_x, canvas_y);
    let key = if in_keypad && pressed {
        layout
            .button_at(canvas_x, canvas_y)
            .map(|button| button.key)
    } else {
        None
    };
    emulator.keypad.set(key);

    if key.is_some() || in_keypad {
        // A keypad press (or a gap in the keypad area) must not leak through
        // as a guest touch, and any earlier touch must be lifted at its last
        // point.
        let (release_x, release_y) = emulator.last_pointer.take().unwrap_or((0, 0));
        emulator.machine.set_pointer(release_x, release_y, false);
        return;
    }
    if x == 0 && y == 0 && !pressed && emulator.last_pointer.is_none() {
        // No held touch and no pointer event: leave the guest pointer alone.
        return;
    }
    // Map the canvas point back into guest display coordinates. With the
    // keypad disabled the canvas is the guest screen, so there is no offset.
    let (guest_offset_x, guest_offset_y) = if emulator.virtual_keypad {
        (layout.guest_x(), layout.guest_y())
    } else {
        (0, 0)
    };
    let guest_x = canvas_x - guest_offset_x;
    let guest_y = canvas_y - guest_offset_y;
    let (frame_x, frame_y) = emulator.machine.display_to_framebuffer(guest_x, guest_y);
    if pressed {
        emulator.machine.set_pointer(frame_x, frame_y, true);
        emulator.last_pointer = Some((frame_x, frame_y));
    } else {
        let (release_x, release_y) = emulator.last_pointer.take().unwrap_or((frame_x, frame_y));
        emulator.machine.set_pointer(release_x, release_y, false);
    }
}

#[no_mangle]
pub extern "C" fn retro_reset() {
    guard((), || unsafe {
        let Some(emulator) = EMULATOR.as_mut() else {
            log::warn!("retro_reset called before loading a game");
            return;
        };
        match emulator
            .machine
            .reset(&emulator.archive, emulator.instruction_limit)
        {
            Ok(()) => {
                emulator.stopped = false;
                emulator.last_pointer = None;
                apply_core_options(emulator);
                log::info!("Game reset");
            }
            Err(error) => log::error!("Failed to reset game: {error:#}"),
        }
    })
}

#[no_mangle]
pub extern "C" fn retro_get_region() -> u32 {
    RETRO_REGION_NTSC
}

// ============================================================
// Save states
// ============================================================

/// Save-state envelope: 4-byte magic followed by a little-endian format
/// version. Bump the version whenever the core's state layout changes so stale
/// states are rejected instead of silently restoring into the wrong fields.
const SAVE_STATE_MAGIC: [u8; 4] = *b"CBAR";
const SAVE_STATE_FORMAT: u32 = 1;
const SAVE_STATE_HEADER_LEN: usize = SAVE_STATE_MAGIC.len() + std::mem::size_of::<u32>();

fn write_save_state_header(buffer: &mut [u8]) {
    buffer[..SAVE_STATE_MAGIC.len()].copy_from_slice(&SAVE_STATE_MAGIC);
    buffer[SAVE_STATE_MAGIC.len()..SAVE_STATE_HEADER_LEN]
        .copy_from_slice(&SAVE_STATE_FORMAT.to_le_bytes());
}

/// Returns `Some(payload)` when the envelope matches this build's format.
fn read_save_state_payload(data: &[u8]) -> Option<&[u8]> {
    if data.len() < SAVE_STATE_HEADER_LEN || data[..SAVE_STATE_MAGIC.len()] != SAVE_STATE_MAGIC {
        return None;
    }
    let version = u32::from_le_bytes(
        data[SAVE_STATE_MAGIC.len()..SAVE_STATE_HEADER_LEN]
            .try_into()
            .ok()?,
    );
    (version == SAVE_STATE_FORMAT).then(|| &data[SAVE_STATE_HEADER_LEN..])
}

#[no_mangle]
pub extern "C" fn retro_serialize_size() -> usize {
    guard(0, || unsafe {
        if EMULATOR.is_none() {
            0
        } else {
            SERIALIZED_SIZE + SAVE_STATE_HEADER_LEN
        }
    })
}

#[no_mangle]
pub extern "C" fn retro_serialize(data: *mut c_void, size: usize) -> bool {
    guard(false, || unsafe {
        let Some(emulator) = EMULATOR.as_ref() else {
            return false;
        };
        if data.is_null() || size < SERIALIZED_SIZE + SAVE_STATE_HEADER_LEN {
            return false;
        }
        let buffer = std::slice::from_raw_parts_mut(
            data as *mut u8,
            SAVE_STATE_HEADER_LEN + SERIALIZED_SIZE,
        );
        write_save_state_header(buffer);
        match encode_machine(
            &emulator.machine,
            emulator.content_crc32,
            &mut buffer[SAVE_STATE_HEADER_LEN..],
        ) {
            Ok(()) => true,
            Err(error) => {
                log::error!("Failed to serialize game state: {error:#}");
                false
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn retro_unserialize(data: *const c_void, size: usize) -> bool {
    guard(false, || unsafe {
        let Some(emulator) = EMULATOR.as_mut() else {
            return false;
        };
        if data.is_null() || size == 0 {
            return false;
        }
        let buffer = std::slice::from_raw_parts(data as *const u8, size);
        let Some(payload) = read_save_state_payload(buffer) else {
            log::warn!("Rejecting save state with an unknown format or version");
            return false;
        };
        match decode_machine(payload, emulator.content_crc32) {
            Ok(mut machine) => {
                machine.mount_companions(&emulator.archive);
                emulator.machine = machine;
                emulator.stopped = false;
                // apply_core_options re-resolves the display orientation: it is
                // presentation state skipped by the save-state codec.
                apply_core_options(emulator);
                emulator.presented_size = presented_size_for(
                    &emulator.machine,
                    emulator.virtual_keypad,
                    host_keypad_orientation(),
                );
                log::info!("Game state restored");
                true
            }
            Err(error) => {
                log::error!("Failed to restore game state: {error:#}");
                false
            }
        }
    })
}

// ============================================================
// Optional API stubs required for frontend symbol resolution
// ============================================================

#[no_mangle]
pub extern "C" fn retro_cheat_reset() {
    // Cheat slots arrive in a later milestone.
}

#[no_mangle]
pub extern "C" fn retro_cheat_set(_index: u32, _enabled: bool, _code: *const c_char) {
    // Cheat slots arrive in a later milestone.
}

#[no_mangle]
pub extern "C" fn retro_get_memory_data(id: u32) -> *mut c_void {
    guard(ptr::null_mut(), || unsafe {
        let Some(emulator) = EMULATOR.as_mut() else {
            return ptr::null_mut();
        };
        match id & RETRO_MEMORY_MASK {
            RETRO_MEMORY_SYSTEM_RAM => emulator
                .machine
                .system_ram_pointer()
                .unwrap_or(ptr::null_mut())
                .cast(),
            RETRO_MEMORY_VIDEO_RAM => emulator
                .machine
                .video_ram_pointer()
                .unwrap_or(ptr::null_mut())
                .cast(),
            _ => ptr::null_mut(),
        }
    })
}

#[no_mangle]
pub extern "C" fn retro_get_memory_size(id: u32) -> usize {
    guard(0, || unsafe {
        if EMULATOR.is_none() {
            return 0;
        }
        match id & RETRO_MEMORY_MASK {
            RETRO_MEMORY_SYSTEM_RAM => CoolbarMachine::system_ram_size(),
            RETRO_MEMORY_VIDEO_RAM => CoolbarMachine::video_ram_size(),
            _ => 0,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::sync::Mutex;

    /// Captured video frame: width, height, pitch, and raw XRGB8888 bytes.
    type VideoFrame = (u32, u32, usize, Vec<u8>);

    static LAST_VIDEO: Mutex<Option<VideoFrame>> = Mutex::new(None);
    static AUDIO_FRAMES: Mutex<usize> = Mutex::new(0);
    /// Stereo frames received with nonzero content. The core pads silent
    /// stretches with zeros to keep the sample flow constant, so guest
    /// audio delivery must be judged on nonzero samples.
    static AUDIO_NONZERO_FRAMES: Mutex<usize> = Mutex::new(0);
    /// Serializes the real-content tests: the libretro core is a process-wide
    /// singleton, so concurrent content loads would clobber each other.
    static CONTENT_LOCK: Mutex<()> = Mutex::new(());

    unsafe extern "C" fn test_environment(cmd: u32, _data: *mut c_void) -> bool {
        matches!(
            cmd,
            RETRO_ENVIRONMENT_SET_PIXEL_FORMAT
                | RETRO_ENVIRONMENT_SET_INPUT_DESCRIPTORS
                | RETRO_ENVIRONMENT_SET_PERFORMANCE_LEVEL
                | RETRO_ENVIRONMENT_SET_MEMORY_MAPS
                | RETRO_ENVIRONMENT_SET_VARIABLES
        )
    }

    unsafe extern "C" fn test_video_refresh(
        data: *const c_void,
        width: u32,
        height: u32,
        pitch: usize,
    ) {
        let bytes = if data.is_null() {
            Vec::new()
        } else {
            let len = pitch.saturating_mul(height as usize).min(240 * 400 * 4);
            std::slice::from_raw_parts(data as *const u8, len).to_vec()
        };
        *LAST_VIDEO.lock().unwrap() = Some((width, height, pitch, bytes));
    }

    unsafe extern "C" fn test_input_poll() {}

    unsafe extern "C" fn test_input_state(_port: u32, _device: u32, _index: u32, _id: u32) -> i16 {
        0
    }

    unsafe extern "C" fn test_audio_batch(data: *const i16, frames: usize) -> usize {
        *AUDIO_FRAMES.lock().unwrap() += frames;
        if !data.is_null() {
            let samples = std::slice::from_raw_parts(data, frames * 2);
            let nonzero = samples.iter().filter(|&&sample| sample != 0).count();
            *AUDIO_NONZERO_FRAMES.lock().unwrap() += nonzero;
        }
        frames
    }

    #[test]
    fn system_info_reports_metadata_and_cbe_extensions() {
        let mut info = std::mem::MaybeUninit::<retro_system_info>::zeroed();
        retro_get_system_info(info.as_mut_ptr());
        let info = unsafe { info.assume_init() };
        assert_eq!(
            unsafe { CStr::from_ptr(info.library_name) }
                .to_str()
                .unwrap(),
            "CoolbarEmu"
        );
        assert_eq!(
            unsafe { CStr::from_ptr(info.valid_extensions) }
                .to_str()
                .unwrap(),
            "cbe"
        );
        assert_eq!(
            unsafe { CStr::from_ptr(info.library_version) }
                .to_str()
                .unwrap(),
            env!("CARGO_PKG_VERSION")
        );
        assert!(info.need_fullpath);
        assert!(!info.block_extract);
    }

    #[test]
    fn av_info_defaults_to_portrait_display_without_content() {
        let mut av = std::mem::MaybeUninit::<retro_system_av_info>::zeroed();
        retro_get_system_av_info(av.as_mut_ptr());
        let av = unsafe { av.assume_init() };
        assert_eq!(av.geometry.base_width, DISPLAY_WIDTH);
        assert_eq!(av.geometry.base_height, DISPLAY_HEIGHT);
        // The bounds must also fit the rotated landscape output.
        assert_eq!(av.geometry.max_width, MAX_DISPLAY_WIDTH);
        assert_eq!(av.geometry.max_height, MAX_DISPLAY_HEIGHT);
        assert!(
            (av.geometry.aspect_ratio - DISPLAY_WIDTH as f32 / DISPLAY_HEIGHT as f32).abs() < 1e-6
        );
        assert_eq!(av.timing.fps, PACING_FPS as f64);
        assert_eq!(av.timing.sample_rate, AUDIO_SAMPLE_RATE as f64);
    }

    #[test]
    fn orientation_profile_requires_the_exact_case_sensitive_layout() {
        let root = std::env::temp_dir().join(format!(
            "coolbaremu-libretro-profile-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);

        // Windows resolves paths case-insensitively, so only an exact entry
        // listing match may satisfy the fixed layout.
        let wrong_dir = root.join("wrong-dir");
        std::fs::create_dir_all(wrong_dir.join(ORIENTATION_PROFILE_DIR.to_uppercase())).unwrap();
        std::fs::write(
            wrong_dir
                .join(ORIENTATION_PROFILE_DIR.to_uppercase())
                .join(ORIENTATION_PROFILE_FILE),
            "",
        )
        .unwrap();
        assert_eq!(orientation_profile_path(&wrong_dir), None);

        let wrong_file = root.join("wrong-file");
        std::fs::create_dir_all(wrong_file.join(ORIENTATION_PROFILE_DIR)).unwrap();
        std::fs::write(
            wrong_file
                .join(ORIENTATION_PROFILE_DIR)
                .join(ORIENTATION_PROFILE_FILE.to_uppercase()),
            "",
        )
        .unwrap();
        assert_eq!(orientation_profile_path(&wrong_file), None);

        let expected = root.join("exact");
        std::fs::create_dir_all(expected.join(ORIENTATION_PROFILE_DIR)).unwrap();
        let profile = expected
            .join(ORIENTATION_PROFILE_DIR)
            .join(ORIENTATION_PROFILE_FILE);
        std::fs::write(&profile, "282fe73d,1143317,landscape\n").unwrap();
        assert_eq!(orientation_profile_path(&expected), Some(profile));

        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Regression for issue #43: the guest must advance its 10 Hz screen
    /// tick on every sixth frontend frame while the core reports a 60 Hz
    /// pacing rate the frontend can actually pace (RetroArch caps the
    /// automatic swap interval at 4, so a reported 10 Hz rate made silent
    /// games run at the display refresh rate).
    #[test]
    fn pacer_advances_guest_ticks_at_the_guest_frame_rate() {
        let mut pacer = GuestTickPacer::new();
        let pattern: Vec<u32> = (0..12).map(|_| pacer.advance()).collect();
        assert_eq!(pattern, [0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1]);

        let mut pacer = GuestTickPacer::new();
        let ticks: u32 = (0..600).map(|_| pacer.advance()).sum();
        assert_eq!(ticks, 100);
    }

    #[test]
    fn input_descriptors_cover_retropad_mapping() {
        let descriptors = input_descriptors();
        let ids: Vec<u32> = descriptors[..10]
            .iter()
            .map(|descriptor| descriptor.id)
            .collect();
        assert_eq!(
            ids,
            [
                RETRO_DEVICE_ID_JOYPAD_UP,
                RETRO_DEVICE_ID_JOYPAD_DOWN,
                RETRO_DEVICE_ID_JOYPAD_LEFT,
                RETRO_DEVICE_ID_JOYPAD_RIGHT,
                RETRO_DEVICE_ID_JOYPAD_A,
                RETRO_DEVICE_ID_JOYPAD_B,
                RETRO_DEVICE_ID_JOYPAD_X,
                RETRO_DEVICE_ID_JOYPAD_Y,
                RETRO_DEVICE_ID_JOYPAD_START,
                RETRO_DEVICE_ID_JOYPAD_L3,
            ]
        );
        let labels: std::collections::HashSet<&str> = descriptors[..10]
            .iter()
            .map(|descriptor| {
                // SAFETY: every non-terminator descriptor points at a literal.
                unsafe { CStr::from_ptr(descriptor.description) }
                    .to_str()
                    .unwrap()
            })
            .collect();
        assert_eq!(labels.len(), 10, "descriptor labels must be unique");
        assert_eq!(descriptors[10].device, RETRO_DEVICE_POINTER);
        assert_eq!(descriptors[10].id, RETRO_DEVICE_ID_POINTER_PRESSED);
        assert_eq!(
            // SAFETY: non-terminator descriptor points at a literal.
            unsafe { CStr::from_ptr(descriptors[10].description) }
                .to_str()
                .unwrap(),
            "Touch / Virtual Keypad"
        );
        assert_eq!(descriptors[11].device, RETRO_DEVICE_NONE);
        assert!(descriptors[11].description.is_null());
    }

    /// The shared RetroPad layout must expose every guest key exactly once:
    /// non-digits on the base buttons and digits on the L3 layer.
    #[test]
    fn retro_pad_mapping_reaches_every_guest_key() {
        let zero = |_index: u32, _id: u32| 0;
        let mut reached = std::collections::HashSet::new();
        for button in [
            RETRO_DEVICE_ID_JOYPAD_UP,
            RETRO_DEVICE_ID_JOYPAD_DOWN,
            RETRO_DEVICE_ID_JOYPAD_LEFT,
            RETRO_DEVICE_ID_JOYPAD_RIGHT,
            RETRO_DEVICE_ID_JOYPAD_A,
            RETRO_DEVICE_ID_JOYPAD_B,
            RETRO_DEVICE_ID_JOYPAD_X,
            RETRO_DEVICE_ID_JOYPAD_Y,
            RETRO_DEVICE_ID_JOYPAD_START,
        ] {
            let states = retro_pad_key_states(|id| id == button, zero);
            let pressed: Vec<u8> = states
                .iter()
                .copied()
                .filter(|(_, down)| *down)
                .map(|(key, _)| key)
                .collect();
            assert_eq!(pressed.len(), 1, "button {button} must map once");
            reached.insert(pressed[0]);
        }
        for (button, digit) in [
            (RETRO_DEVICE_ID_JOYPAD_UP, 1u8),
            (RETRO_DEVICE_ID_JOYPAD_DOWN, 2),
            (RETRO_DEVICE_ID_JOYPAD_LEFT, 3),
            (RETRO_DEVICE_ID_JOYPAD_RIGHT, 4),
            (RETRO_DEVICE_ID_JOYPAD_A, 5),
            (RETRO_DEVICE_ID_JOYPAD_B, 6),
            (RETRO_DEVICE_ID_JOYPAD_X, 7),
            (RETRO_DEVICE_ID_JOYPAD_Y, 8),
            (RETRO_DEVICE_ID_JOYPAD_START, 9),
            (RETRO_DEVICE_ID_JOYPAD_L, 0),
        ] {
            let states =
                retro_pad_key_states(|id| id == RETRO_DEVICE_ID_JOYPAD_L3 || id == button, zero);
            let pressed: Vec<u8> = states
                .iter()
                .copied()
                .filter(|(_, down)| *down)
                .map(|(key, _)| key)
                .collect();
            assert_eq!(pressed, [digit], "L3 + button {button}");
            reached.insert(digit);
        }
        assert_eq!(
            reached,
            (0u8..=20).filter(|key| *key != 10 && *key != 11).collect(),
            "all 19 guest keys must be reachable exactly once"
        );
    }

    #[test]
    fn retro_pad_mapping_matches_the_shared_layout() {
        for (button, guest) in [
            (RETRO_DEVICE_ID_JOYPAD_START, 14u8),
            (RETRO_DEVICE_ID_JOYPAD_A, 12),
            (RETRO_DEVICE_ID_JOYPAD_B, 13),
            (RETRO_DEVICE_ID_JOYPAD_X, 19),
            (RETRO_DEVICE_ID_JOYPAD_Y, 20),
        ] {
            let states = retro_pad_key_states(|id| id == button, |_index, _id| 0);
            assert_eq!(
                states
                    .iter()
                    .copied()
                    .filter(|(_, pressed)| *pressed)
                    .collect::<Vec<_>>(),
                [(guest, true)],
                "button {button}"
            );
        }

        for button in [
            RETRO_DEVICE_ID_JOYPAD_SELECT,
            RETRO_DEVICE_ID_JOYPAD_L,
            RETRO_DEVICE_ID_JOYPAD_R,
            RETRO_DEVICE_ID_JOYPAD_L2,
            RETRO_DEVICE_ID_JOYPAD_R2,
            RETRO_DEVICE_ID_JOYPAD_R3,
        ] {
            let states = retro_pad_key_states(|id| id == button, |_index, _id| 0);
            assert!(
                states.iter().all(|(_, pressed)| !pressed),
                "unused button {button} must emit nothing"
            );
        }
    }

    #[test]
    fn retro_pad_analog_sticks_drive_directions() {
        let none = |_id: u32| false;
        // libretro +Y is downwards: full up deflection reaches only guest 17.
        let states = retro_pad_key_states(none, |index, id| {
            if index == RETRO_DEVICE_INDEX_ANALOG_LEFT && id == RETRO_DEVICE_ID_ANALOG_Y {
                -i16::MAX
            } else {
                0
            }
        });
        assert_eq!(
            states
                .iter()
                .copied()
                .filter(|(_, pressed)| *pressed)
                .collect::<Vec<_>>(),
            [(17, true)]
        );

        // Full +X deflection reaches only guest 16 (right).
        let states = retro_pad_key_states(none, |index, id| {
            if index == RETRO_DEVICE_INDEX_ANALOG_RIGHT && id == RETRO_DEVICE_ID_ANALOG_X {
                i16::MAX
            } else {
                0
            }
        });
        assert_eq!(
            states
                .iter()
                .copied()
                .filter(|(_, pressed)| *pressed)
                .collect::<Vec<_>>(),
            [(16, true)]
        );

        // Values inside the deadzone report nothing.
        let states = retro_pad_key_states(none, |_index, _id| ANALOG_DEADZONE - 1);
        assert!(states.iter().all(|(_, pressed)| !pressed));
    }

    /// The keyboard layout must mirror the standalone DEFAULT_KEY_MAP and
    /// reach every one of the 19 guest keys exactly once.
    #[test]
    fn keyboard_mapping_reaches_every_guest_key() {
        let none = |_key: u32| false;
        let idle = keyboard_key_states(none);
        assert!(idle.iter().all(|(_, pressed)| !pressed));

        let mut reached = std::collections::HashSet::new();
        let digits = (RETROK_0..=RETROK_9).collect::<Vec<u32>>();
        for keysym in digits.iter().copied().chain([
            RETROK_x,
            RETROK_z,
            RETROK_RETURN,
            RETROK_UP,
            RETROK_DOWN,
            RETROK_LEFT,
            RETROK_RIGHT,
            RETROK_s,
            RETROK_a,
        ]) {
            let states: Vec<(u8, bool)> = keyboard_key_states(|key| key == keysym)
                .into_iter()
                .filter(|(_, pressed)| *pressed)
                .collect();
            assert_eq!(states.len(), 1, "keysym {keysym} must map to one key");
            reached.insert(states[0].0);
        }
        assert_eq!(
            reached,
            (0u8..=20).filter(|key| *key != 10 && *key != 11).collect()
        );
    }

    #[test]
    fn keyboard_mapping_matches_the_standalone_layout() {
        let press = |key: u32| key == RETROK_0 + 5;
        let states = keyboard_key_states(press);
        assert_eq!(
            states
                .iter()
                .copied()
                .filter(|(_, pressed)| *pressed)
                .collect::<Vec<_>>(),
            [(5, true)]
        );

        for (keysym, guest) in [
            (RETROK_x, 12u8),
            (RETROK_z, 13),
            (RETROK_RETURN, 14),
            (RETROK_LEFT, 15),
            (RETROK_RIGHT, 16),
            (RETROK_UP, 17),
            (RETROK_DOWN, 18),
            (RETROK_s, 19),
            (RETROK_a, 20),
        ] {
            let states = keyboard_key_states(|key| key == keysym);
            assert_eq!(
                states
                    .iter()
                    .copied()
                    .filter(|(_, pressed)| *pressed)
                    .collect::<Vec<_>>(),
                [(guest, true)]
            );
        }

        for keysym in [RETROK_q, RETROK_w, RETROK_RSHIFT] {
            let states = keyboard_key_states(|key| key == keysym);
            assert!(states.iter().all(|(_, pressed)| !pressed));
        }
    }

    /// RetroArch's default keyboard-to-RetroPad bindings and the core's direct
    /// keyboard table must yield the same guest key for the same physical key.
    #[test]
    fn keyboard_and_retropad_match_retroarch_defaults() {
        let keyboard_guest = |keysym: u32| -> Vec<u8> {
            keyboard_key_states(|key| key == keysym)
                .into_iter()
                .filter(|(_, pressed)| *pressed)
                .map(|(key, _)| key)
                .collect()
        };
        let pad_guest = |button: u32| -> Vec<u8> {
            retro_pad_key_states(|id| id == button, |_, _| 0)
                .into_iter()
                .filter(|(_, pressed)| *pressed)
                .map(|(key, _)| key)
                .collect()
        };

        for (keysym, button) in [
            (RETROK_UP, RETRO_DEVICE_ID_JOYPAD_UP),
            (RETROK_DOWN, RETRO_DEVICE_ID_JOYPAD_DOWN),
            (RETROK_LEFT, RETRO_DEVICE_ID_JOYPAD_LEFT),
            (RETROK_RIGHT, RETRO_DEVICE_ID_JOYPAD_RIGHT),
            (RETROK_x, RETRO_DEVICE_ID_JOYPAD_A),
            (RETROK_z, RETRO_DEVICE_ID_JOYPAD_B),
            (RETROK_s, RETRO_DEVICE_ID_JOYPAD_X),
            (RETROK_a, RETRO_DEVICE_ID_JOYPAD_Y),
            (RETROK_RETURN, RETRO_DEVICE_ID_JOYPAD_START),
            // RetroArch defaults that the core intentionally leaves unused.
            (RETROK_q, RETRO_DEVICE_ID_JOYPAD_L),
            (RETROK_w, RETRO_DEVICE_ID_JOYPAD_R),
            (RETROK_RSHIFT, RETRO_DEVICE_ID_JOYPAD_SELECT),
        ] {
            assert_eq!(
                keyboard_guest(keysym),
                pad_guest(button),
                "keysym {keysym} vs RetroPad button {button}"
            );
        }
    }

    /// Keyboard and pad must combine as a logical OR per guest key, the same
    /// merge the standalone frontend applies.
    #[test]
    fn keyboard_and_pad_combine_per_key() {
        // Digit 5 held on the keyboard while pad holds Start (OK): both down.
        let keyboard = keyboard_key_states(|key| key == RETROK_0 + 5);
        let pad = retro_pad_key_states(|id| id == RETRO_DEVICE_ID_JOYPAD_START, |_, _| 0);
        let mut merged = std::collections::HashMap::new();
        for (key, pressed) in keyboard.into_iter().chain(pad) {
            *merged.entry(key).or_insert(false) |= pressed;
        }
        assert!(merged[&5]);
        assert!(merged[&14]);
        assert!(!merged[&12]);

        // The same guest key pressed on both devices stays a single press.
        let keyboard = keyboard_key_states(|key| key == RETROK_x);
        let pad = retro_pad_key_states(|id| id == RETRO_DEVICE_ID_JOYPAD_A, |_, _| 0);
        let mut merged = std::collections::HashMap::new();
        for (key, pressed) in keyboard.into_iter().chain(pad) {
            *merged.entry(key).or_insert(false) |= pressed;
        }
        assert!(merged[&12]);
    }

    /// Holding L3 turns the pad into a grouped digit layer — directions
    /// 1-4, face buttons 5-8, Start 9, L 0 — so digits are reachable from a
    /// pad in both frontends.
    #[test]
    fn number_layer_maps_digits_in_grouped_order() {
        let layer = |id: u32| id == RETRO_DEVICE_ID_JOYPAD_L3;
        let chords = [
            (RETRO_DEVICE_ID_JOYPAD_UP, 1u8),
            (RETRO_DEVICE_ID_JOYPAD_DOWN, 2),
            (RETRO_DEVICE_ID_JOYPAD_LEFT, 3),
            (RETRO_DEVICE_ID_JOYPAD_RIGHT, 4),
            (RETRO_DEVICE_ID_JOYPAD_A, 5),
            (RETRO_DEVICE_ID_JOYPAD_B, 6),
            (RETRO_DEVICE_ID_JOYPAD_X, 7),
            (RETRO_DEVICE_ID_JOYPAD_Y, 8),
            (RETRO_DEVICE_ID_JOYPAD_START, 9),
            (RETRO_DEVICE_ID_JOYPAD_L, 0),
        ];
        for (button, digit) in chords {
            let states = retro_pad_key_states(|id| layer(id) || id == button, |_, _| 0);
            let pressed: Vec<(u8, bool)> =
                states.iter().copied().filter(|(_, down)| *down).collect();
            assert_eq!(pressed, [(digit, true)], "button {button} -> digit {digit}");
        }
    }

    #[test]
    fn number_layer_suppresses_the_normal_pad_keys() {
        // L3 + X (the star chord) must emit digit 7 only, never the star key.
        let states = retro_pad_key_states(
            |id| id == RETRO_DEVICE_ID_JOYPAD_L3 || id == RETRO_DEVICE_ID_JOYPAD_X,
            |_, _| 0,
        );
        let pressed: Vec<(u8, bool)> = states.iter().copied().filter(|(_, down)| *down).collect();
        assert_eq!(pressed, [(7, true)]);

        // L3 alone sends nothing (it is a pure modifier).
        let states = retro_pad_key_states(|id| id == RETRO_DEVICE_ID_JOYPAD_L3, |_, _| 0);
        assert!(states.iter().all(|(_, down)| !down));
    }

    #[test]
    fn number_layer_direction_chords_accept_the_sticks() {
        // Stick up past the deadzone while L3 is held produces digit 1.
        let states = retro_pad_key_states(
            |id| id == RETRO_DEVICE_ID_JOYPAD_L3,
            |index, id| {
                if index == RETRO_DEVICE_INDEX_ANALOG_LEFT && id == RETRO_DEVICE_ID_ANALOG_Y {
                    -i16::MAX
                } else {
                    0
                }
            },
        );
        let pressed: Vec<(u8, bool)> = states.iter().copied().filter(|(_, down)| *down).collect();
        assert_eq!(pressed, [(1, true)]);
    }

    #[test]
    fn pointer_coordinates_map_to_the_screen() {
        assert_eq!(pointer_to_screen(0, 240), 120);
        assert_eq!(pointer_to_screen(-0x7fff, 240), 0);
        assert_eq!(pointer_to_screen(0x7fff, 240), 239);
        assert_eq!(pointer_to_screen(0, 400), 200);
        assert_eq!(pointer_to_screen(0x7fff, 400), 399);
    }

    #[test]
    fn load_game_rejects_null_and_missing_paths() {
        retro_set_environment(test_environment);
        assert!(!retro_load_game(ptr::null()));

        let missing = CString::new("does-not-exist.CBE").unwrap();
        let info = retro_game_info {
            path: missing.as_ptr(),
            data: ptr::null(),
            size: 0,
            meta: ptr::null(),
        };
        assert!(!retro_load_game(&info));
        unsafe {
            assert!(EMULATOR.is_none());
        }
    }

    #[test]
    fn lifecycle_without_content_is_safe() {
        retro_set_environment(test_environment);
        retro_set_video_refresh(test_video_refresh);
        retro_set_input_poll(test_input_poll);
        retro_set_input_state(test_input_state);
        retro_init();
        retro_run();
        retro_reset();
        assert_eq!(retro_serialize_size(), 0);
        assert!(!retro_serialize(ptr::null_mut(), 0));
        assert!(!retro_unserialize(ptr::null(), 0));
        retro_deinit();
    }

    #[test]
    fn save_state_envelope_rejects_other_versions() {
        let mut buffer = [0_u8; SAVE_STATE_HEADER_LEN + 3];
        buffer[SAVE_STATE_HEADER_LEN..].copy_from_slice(&[1, 2, 3]);
        write_save_state_header(&mut buffer);
        assert_eq!(
            read_save_state_payload(&buffer),
            Some(&[1_u8, 2, 3][..]),
            "a freshly written envelope must be accepted"
        );

        buffer[SAVE_STATE_MAGIC.len()] = 0xFF;
        assert_eq!(
            read_save_state_payload(&buffer),
            None,
            "a state from another format version must be rejected"
        );

        let truncated = [0_u8; SAVE_STATE_HEADER_LEN - 1];
        assert_eq!(
            read_save_state_payload(&truncated),
            None,
            "a buffer shorter than the envelope must be rejected"
        );
    }

    #[test]
    fn android_profile_matches_the_core_identity() {
        let profile = include_str!("../../android.json");

        // The cdylib is named after the [lib] target, and the profile must
        // install exactly that file so the frontend can dlopen it.
        assert!(profile.contains("\"so_name\": \"libcoolbaremu.so\""));
        // Keep the profile in step with retro_get_system_info() and the state
        // envelope; both are checked above and in the save-state tests.
        assert!(profile.contains("\"supported_extensions\": [\"cbe\"]"));
        assert!(profile.contains(&format!("\"save_state_format\": {SAVE_STATE_FORMAT}")));
    }

    #[test]
    fn metadata_manifests_match_implemented_features() {
        let core_info = include_str!("../../coolbaremu_libretro.info");
        let libretro_manifest = include_str!("../../Cargo.toml");
        let workspace_manifest = include_str!("../../../../Cargo.toml");
        let buildbot_config = include_str!("../../../../.gitlab-ci.yml");

        assert!(libretro_manifest.contains("name = \"coolbaremu-libretro\""));
        assert!(libretro_manifest.contains("name = \"coolbaremu\""));
        assert!(workspace_manifest.contains("\"crates/coolbaremu-libretro\""));
        assert!(buildbot_config.contains("CORENAME: coolbaremu"));
        assert!(core_info.contains("corename = \"coolbaremu\""));
        assert!(core_info.contains("savestate = \"true\""));
        assert!(core_info.contains("cheats = \"false\""));
        assert!(core_info.contains("input_descriptors = \"true\""));
        assert!(core_info.contains("memory_descriptors = \"true\""));
        assert!(core_info.contains("core_options = \"true\""));
    }

    #[test]
    #[ignore = "requires local CBE game assets (set COOLBAR_GAME_DIR)"]
    fn real_content_boots_and_renders_frames() {
        let _content_lock = CONTENT_LOCK.lock().unwrap();
        let game_dir = std::env::var_os("COOLBAR_GAME_DIR").expect("COOLBAR_GAME_DIR is not set");
        let game_path = std::path::PathBuf::from(game_dir).join("激情砖块.CBE");
        assert!(game_path.is_file(), "missing {}", game_path.display());
        let game_path = CString::new(game_path.to_string_lossy().as_bytes()).unwrap();

        retro_set_environment(test_environment);
        retro_set_video_refresh(test_video_refresh);
        retro_set_audio_sample_batch(test_audio_batch);
        retro_set_input_poll(test_input_poll);
        retro_set_input_state(test_input_state);
        retro_init();

        let info = retro_game_info {
            path: game_path.as_ptr(),
            data: ptr::null(),
            size: 0,
            meta: ptr::null(),
        };
        assert!(
            retro_load_game(&info),
            "failed to load {}",
            game_path.to_string_lossy()
        );
        assert_eq!(
            retro_get_memory_size(RETRO_MEMORY_SYSTEM_RAM),
            CoolbarMachine::system_ram_size()
        );
        assert_eq!(
            retro_get_memory_size(RETRO_MEMORY_VIDEO_RAM),
            CoolbarMachine::video_ram_size()
        );
        assert!(!retro_get_memory_data(RETRO_MEMORY_SYSTEM_RAM).is_null());
        assert!(!retro_get_memory_data(RETRO_MEMORY_VIDEO_RAM).is_null());

        for _ in 0..30 {
            retro_run();
        }

        let last = LAST_VIDEO.lock().unwrap();
        let (width, height, _, bytes) = last.as_ref().expect("video refresh was never called");
        assert_eq!(*width, DISPLAY_WIDTH);
        assert_eq!(*height, DISPLAY_HEIGHT);
        assert_eq!(bytes.len(), (DISPLAY_WIDTH * DISPLAY_HEIGHT * 4) as usize);
        drop(last);

        retro_reset();
        for _ in 0..5 {
            retro_run();
        }
        assert!(LAST_VIDEO.lock().unwrap().is_some());

        let state_size = retro_serialize_size();
        assert_eq!(state_size, SERIALIZED_SIZE + SAVE_STATE_HEADER_LEN);
        let mut state = vec![0u8; state_size];
        assert!(retro_serialize(state.as_mut_ptr().cast(), state.len()));
        assert!(retro_unserialize(state.as_ptr().cast(), state.len()));
        for _ in 0..5 {
            retro_run();
        }
        assert!(LAST_VIDEO.lock().unwrap().is_some());
        assert!(
            *AUDIO_NONZERO_FRAMES.lock().unwrap() > 0,
            "guest audio never reached the libretro sample callback"
        );

        retro_unload_game();
        assert!(retro_get_memory_data(RETRO_MEMORY_SYSTEM_RAM).is_null());
        assert_eq!(retro_get_memory_size(RETRO_MEMORY_SYSTEM_RAM), 0);
        retro_deinit();
    }

    /// Regression for issue #40: landscape titles present rotated 400x240
    /// frames, so the core must report the swapped geometry and matching
    /// frame dimensions instead of the fixed portrait 240x400 layout.
    #[test]
    #[ignore = "requires local CBE game assets (set COOLBAR_GAME_DIR)"]
    fn real_content_landscape_content_presents_rotated_frames() {
        let _content_lock = CONTENT_LOCK.lock().unwrap();
        let game_dir = std::env::var_os("COOLBAR_GAME_DIR").expect("COOLBAR_GAME_DIR is not set");
        let game_path = std::path::PathBuf::from(game_dir).join("三国群殴传.CBE");
        assert!(game_path.is_file(), "missing {}", game_path.display());
        let game_path = CString::new(game_path.to_string_lossy().as_bytes()).unwrap();

        retro_set_environment(test_environment);
        retro_set_video_refresh(test_video_refresh);
        retro_set_audio_sample_batch(test_audio_batch);
        retro_set_input_poll(test_input_poll);
        retro_set_input_state(test_input_state);
        retro_init();

        let info = retro_game_info {
            path: game_path.as_ptr(),
            data: ptr::null(),
            size: 0,
            meta: ptr::null(),
        };
        assert!(
            retro_load_game(&info),
            "failed to load {}",
            game_path.to_string_lossy()
        );

        let mut av = std::mem::MaybeUninit::<retro_system_av_info>::zeroed();
        retro_get_system_av_info(av.as_mut_ptr());
        let av = unsafe { av.assume_init() };
        assert_eq!(av.geometry.base_width, 400);
        assert_eq!(av.geometry.base_height, 240);
        assert_eq!(av.geometry.max_width, MAX_DISPLAY_WIDTH);
        assert_eq!(av.geometry.max_height, MAX_DISPLAY_HEIGHT);
        assert!((av.geometry.aspect_ratio - 400.0 / 240.0).abs() < 1e-6);

        *LAST_VIDEO.lock().unwrap() = None;
        for _ in 0..30 {
            retro_run();
        }
        {
            let last = LAST_VIDEO.lock().unwrap();
            let (width, height, pitch, bytes) =
                last.as_ref().expect("video refresh was never called");
            assert_eq!(*width, 400);
            assert_eq!(*height, 240);
            assert_eq!(*pitch, (400 * 4) as usize);
            assert_eq!(bytes.len(), (240 * 400 * 4) as usize);
        }

        // The orientation is presentation state skipped by the save-state codec;
        // restoring a save state must keep presenting rotated frames.
        let state_size = retro_serialize_size();
        assert_eq!(state_size, SERIALIZED_SIZE + SAVE_STATE_HEADER_LEN);
        let mut state = vec![0u8; state_size];
        assert!(retro_serialize(state.as_mut_ptr().cast(), state.len()));
        assert!(retro_unserialize(state.as_ptr().cast(), state.len()));
        *LAST_VIDEO.lock().unwrap() = None;
        for _ in 0..5 {
            retro_run();
        }
        let last = LAST_VIDEO.lock().unwrap();
        let (width, height, _, _) = last.as_ref().expect("video refresh was never called");
        assert_eq!(*width, 400);
        assert_eq!(*height, 240);

        retro_unload_game();
        retro_deinit();
    }

    /// Regression for issue #43: the frontend paces `retro_run` at the
    /// reported 60 Hz rate, so sixty calls must advance exactly ten guest
    /// screen ticks while the sample callback keeps receiving a constant
    /// 735-frame flow (silence included) for audio-sync pacing.
    #[test]
    #[ignore = "requires local CBE game assets (set COOLBAR_GAME_DIR)"]
    fn real_content_guest_ticks_track_the_pacing_rate() {
        let _content_lock = CONTENT_LOCK.lock().unwrap();
        let game_dir = std::env::var_os("COOLBAR_GAME_DIR").expect("COOLBAR_GAME_DIR is not set");
        let game_path = std::path::PathBuf::from(game_dir).join("孤岛.CBE");
        assert!(game_path.is_file(), "missing {}", game_path.display());
        let game_path = CString::new(game_path.to_string_lossy().as_bytes()).unwrap();

        retro_set_environment(test_environment);
        retro_set_video_refresh(test_video_refresh);
        retro_set_audio_sample_batch(test_audio_batch);
        retro_set_input_poll(test_input_poll);
        retro_set_input_state(test_input_state);
        retro_init();

        let info = retro_game_info {
            path: game_path.as_ptr(),
            data: ptr::null(),
            size: 0,
            meta: ptr::null(),
        };
        assert!(
            retro_load_game(&info),
            "failed to load {}",
            game_path.to_string_lossy()
        );

        *AUDIO_FRAMES.lock().unwrap() = 0;
        let ticks_before = unsafe { EMULATOR.as_ref().unwrap().machine.frame_count() };
        for _ in 0..60 {
            retro_run();
        }
        let ticks_after = unsafe { EMULATOR.as_ref().unwrap().machine.frame_count() };
        assert_eq!(ticks_after - ticks_before, 10);
        assert_eq!(
            *AUDIO_FRAMES.lock().unwrap(),
            60 * PACING_SAMPLES_PER_RUN,
            "sample flow must stay at the reported pacing rate"
        );
        assert!(LAST_VIDEO.lock().unwrap().is_some());

        retro_unload_game();
        retro_deinit();
    }
}
