//! CoolbarEmu Libretro Core.
//!
//! A libretro-compatible core for the Coolbar/CBE game emulator, usable
//! from RetroArch and other libretro frontends.

#[cfg(feature = "libnx")]
mod newlib;
// Used by newlib.rs, and tested on the host
#[cfg_attr(not(feature = "libnx"), allow(dead_code))]
mod switch_dirent;
#[cfg(all(
    feature = "libnx",
    not(all(target_arch = "aarch64", target_os = "linux"))
))]
compile_error!("the libnx feature is only for the Switch build (aarch64-unknown-linux-gnu, see .gitlab-ci.yml)");

pub mod libretro;
