// libretro constants used by the CoolbarEmu core.
//
// Keyboard keysym names mirror libretro.h (RETROK_a, RETROK_q, ...) so they
// stay greppable against the C header, hence the module-level lint allow.
#![allow(non_upper_case_globals)]

/// libretro API version implemented by this core.
pub const RETRO_API_VERSION: u32 = 1;

/// Device types.
pub const RETRO_DEVICE_NONE: u32 = 0;
pub const RETRO_DEVICE_JOYPAD: u32 = 1;
pub const RETRO_DEVICE_KEYBOARD: u32 = 3;
pub const RETRO_DEVICE_ANALOG: u32 = 5;
pub const RETRO_DEVICE_POINTER: u32 = 6;

/// RetroPad button identifiers.
pub const RETRO_DEVICE_ID_JOYPAD_B: u32 = 0;
pub const RETRO_DEVICE_ID_JOYPAD_Y: u32 = 1;
pub const RETRO_DEVICE_ID_JOYPAD_SELECT: u32 = 2;
pub const RETRO_DEVICE_ID_JOYPAD_START: u32 = 3;
pub const RETRO_DEVICE_ID_JOYPAD_UP: u32 = 4;
pub const RETRO_DEVICE_ID_JOYPAD_DOWN: u32 = 5;
pub const RETRO_DEVICE_ID_JOYPAD_LEFT: u32 = 6;
pub const RETRO_DEVICE_ID_JOYPAD_RIGHT: u32 = 7;
pub const RETRO_DEVICE_ID_JOYPAD_A: u32 = 8;
pub const RETRO_DEVICE_ID_JOYPAD_X: u32 = 9;
pub const RETRO_DEVICE_ID_JOYPAD_L: u32 = 10;
pub const RETRO_DEVICE_ID_JOYPAD_R: u32 = 11;
pub const RETRO_DEVICE_ID_JOYPAD_L2: u32 = 12;
pub const RETRO_DEVICE_ID_JOYPAD_R2: u32 = 13;
pub const RETRO_DEVICE_ID_JOYPAD_L3: u32 = 14;
pub const RETRO_DEVICE_ID_JOYPAD_R3: u32 = 15;

/// Keyboard keysyms used by RETRO_DEVICE_KEYBOARD (SDL 1.2-compatible).
pub const RETROK_0: u32 = 48;
pub const RETROK_9: u32 = 57;
pub const RETROK_RETURN: u32 = 13;
pub const RETROK_a: u32 = 97;
pub const RETROK_q: u32 = 113;
pub const RETROK_s: u32 = 115;
pub const RETROK_w: u32 = 119;
pub const RETROK_x: u32 = 120;
pub const RETROK_z: u32 = 122;
pub const RETROK_RSHIFT: u32 = 303;
pub const RETROK_UP: u32 = 273;
pub const RETROK_DOWN: u32 = 274;
pub const RETROK_RIGHT: u32 = 275;
pub const RETROK_LEFT: u32 = 276;

/// Analog stick identifiers (index selects the stick, id selects the axis).
pub const RETRO_DEVICE_INDEX_ANALOG_LEFT: u32 = 0;
pub const RETRO_DEVICE_INDEX_ANALOG_RIGHT: u32 = 1;
pub const RETRO_DEVICE_ID_ANALOG_X: u32 = 0;
pub const RETRO_DEVICE_ID_ANALOG_Y: u32 = 1;

/// Pointer device identifiers.
pub const RETRO_DEVICE_ID_POINTER_X: u32 = 0;
pub const RETRO_DEVICE_ID_POINTER_Y: u32 = 1;
pub const RETRO_DEVICE_ID_POINTER_PRESSED: u32 = 2;
pub const RETRO_DEVICE_ID_POINTER_RELEASED: u32 = 3;

/// Environment callback commands used by this core.
/// Show a transient on-screen message.
pub const RETRO_ENVIRONMENT_SET_MESSAGE: u32 = 6;
pub const RETRO_ENVIRONMENT_SET_PERFORMANCE_LEVEL: u32 = 8;
pub const RETRO_ENVIRONMENT_SET_PIXEL_FORMAT: u32 = 10;
pub const RETRO_ENVIRONMENT_SET_INPUT_DESCRIPTORS: u32 = 11;
pub const RETRO_ENVIRONMENT_GET_VARIABLE: u32 = 15;
pub const RETRO_ENVIRONMENT_SET_VARIABLES: u32 = 16;
pub const RETRO_ENVIRONMENT_GET_VARIABLE_UPDATE: u32 = 17;
pub const RETRO_ENVIRONMENT_GET_LOG_INTERFACE: u32 = 27;
/// Query the frontend's system directory for core support files.
pub const RETRO_ENVIRONMENT_GET_SYSTEM_DIRECTORY: u32 = 9;
pub const RETRO_ENVIRONMENT_SET_MEMORY_MAPS: u32 = 36 | 0x1_0000;
/// Notification that the presented game geometry (base size or aspect)
/// changed while content is running.
pub const RETRO_ENVIRONMENT_SET_GEOMETRY: u32 = 37;
/// Private extension shared with frontends: ask which way the host display is
/// oriented. `data` points to a `u32` filled with 0 for portrait and 1 for
/// landscape. Frontends without support return false, leaving the layout on
/// the guest screen aspect ratio.
pub const RETRO_ENVIRONMENT_GET_HOST_ORIENTATION: u32 = 0x2_0000 | 1;

/// Region identifiers.
pub const RETRO_REGION_NTSC: u32 = 0;

/// Memory types.
pub const RETRO_MEMORY_MASK: u32 = 0xFF;
pub const RETRO_MEMORY_SAVE_RAM: u32 = 0;
pub const RETRO_MEMORY_SYSTEM_RAM: u32 = 2;
pub const RETRO_MEMORY_VIDEO_RAM: u32 = 3;

/// Memory descriptor flags.
pub const RETRO_MEMDESC_SYSTEM_RAM: u64 = 1 << 2;
pub const RETRO_MEMDESC_VIDEO_RAM: u64 = 1 << 4;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_match_libretro_h() {
        assert_eq!(RETRO_ENVIRONMENT_SET_MESSAGE, 6);
        assert_eq!(RETRO_ENVIRONMENT_GET_SYSTEM_DIRECTORY, 9);
        assert_eq!(RETRO_ENVIRONMENT_SET_GEOMETRY, 37);
        assert_eq!(RETROK_x, 120);
        assert_eq!(RETROK_z, 122);
        assert_eq!(RETROK_RSHIFT, 303);
        assert_eq!(RETROK_UP, 273);
        assert_eq!(RETROK_DOWN, 274);
        assert_eq!(RETROK_RIGHT, 275);
        assert_eq!(RETROK_LEFT, 276);
    }
}
