# RetroArch Core

This guide covers installing and running the CoolbarEmu libretro core for
RetroArch, loading content, supported features, and controls.

## Supported Platforms

| Platform | Architecture | Standalone | Libretro |
|----------|-------------|------------|----------|
| Windows | x86_64 | ✅ | ✅ |
| macOS | x86_64, aarch64 | ✅ | ✅ |
| Linux | x86_64, aarch64 | ✅ | ✅ |
| Switch 1 | aarch64 (libnx) | — | ✅ (see [Switch Libretro Core](Switch-Libretro-Core.md)) |
| Switch 2 | aarch64 (libounce) | — | ✅ (see [Switch Libretro Core](Switch-Libretro-Core.md)) |
| PS Vita | armv7 | — | ✅ (see [PS Vita Libretro Core](PSV-Libretro-Core.md)) |

## Installation

### Manual Installation

Build the libretro core:

```bash
cargo build -p coolbaremu-libretro --release
```

Cargo names the cdylib after its lib target, so this produces
`coolbaremu.dll` on Windows (`libcoolbaremu.so` on Linux,
`libcoolbaremu.dylib` on macOS) under `target/release/`.

RetroArch expects the core file to be named `coolbaremu_libretro.<ext>`, so
rename it accordingly before placing it into RetroArch's `cores/` directory.
Copy `coolbaremu_libretro.info` into RetroArch's `info/` directory so the
frontend can display the core metadata and supported features.

## Loading Games

1. Open RetroArch and select **Load Core > Coolbar/CBE (CoolbarEmu)**.
2. Select **Load Content**.
3. Choose a `.CBE` file.

The native core automatically exports supported resource installations beside
the CBE after the first installation completes. Keep that directory with the
game. Existing directories remain untouched. Read-only locations fall back to
in-memory installation. See [automatic resource installation](Standalone-Emulator.md#automatic-resource-installation).

## Supported Features

New save states use format version 4 and preserve scene script state. The core
also loads version 3 snapshots. Active LCD geometry and image transparency
survive save/load.

- Video output using the RGB888 pixel format
- Automatic landscape rotation: games packaged for the original phone's
  rotated landscape LCD use the rotated active LCD dimensions (the same content-identity
  profile the standalone frontend uses). The core reports the matching
  geometry and aspect ratio to the frontend, so RetroArch opens a landscape
  viewport without large letterbox bars; pointer taps are mapped back to
  guest coordinates
- RetroPad input handling
- Keyboard input through `RETRO_DEVICE_KEYBOARD`: the full phone keypad
  (enable RetroArch's Game Focus so keys reach the core)
- `.CBE` content loading
- Reset support that rebuilds the emulator state
- Input descriptors for frontend button labeling
- Save states with content-identity and checksum validation
- Guest memory exposure: the heap is reported as system RAM and the screen
  framebuffer as video RAM
- Audio output at 44.1 kHz stereo through the sample batch callback
- Touch and pointer input through the RetroArch pointer device, which covers
  both mouse and touchscreen input
- An optional virtual phone keypad rendered around the guest screen (a dock
  below in portrait, side rails in landscape) and driven by the same pointer
  device, for frontends without a usable overlay
- Core options for volume, touch input, virtual keypad, auto BGM, and debug
  logging, applied live while a game is running
- Platform-accurate 10 Hz guest screen timing with continuous held-key state

## Timing and Speed

The guest advances its screen logic at the platform's native 10 Hz rate; the
core reports a 60 Hz frontend pacing rate and advances one guest tick on every
sixth frame, so games run at real-time speed regardless of the display refresh
rate. The audio stream flows constantly at the reported rate (silence-padded
while the guest is quiet) so frontends that pace by audio sync stay exact too.
No user configuration is needed; do not compensate with the fast-forward or
slow-motion settings.

## Core Options

Open **Settings > Core Options** in RetroArch to configure the core. Changes
apply immediately while a game is running and survive resets.

| Option | Choices (default first) | Description |
|---|---|---|
| Audio Volume (%) | 100 to 0 in steps of 10 | Master playback volume |
| Virtual Phone Keypad | disabled, enabled | Draw an interactive phone keypad around the guest screen (dock in portrait, side rails in landscape) |
| CPU/HLE Debug Logging | disabled, enabled | Forward debug-level core logs to the frontend log |
| Auto BGM (packaged MIDI) | disabled, enabled | Play the first packaged MIDI resource when the game never calls the audio manager |
| Screen Orientation | auto, landscape, portrait | Override the automatic landscape rotation (see below) |

## Screen Orientation

Games packaged for the original phone's rotated landscape LCD are presented
at the rotated active LCD dimensions automatically through a built-in
content profile, matching the standalone frontend. For a landscape game outside the profile (sideways
picture), set **Screen Orientation** to `landscape` in the core options.

Prefer the core option over RetroArch's **Settings > Video > Rotation**
override: the core rotates the pixels itself, so a frontend rotation stacks
on top of it and turns profiled games sideways again. Pointer input is mapped
back through the active orientation, so taps stay correct in every mode.

Additional titles can be covered without a core update by placing a
`coolbaremu_orientation.csv` file at
`<system>/coolbaremu/coolbaremu_orientation.csv`, where `<system>` is
RetroArch's **system directory** (Settings > Directory > System/BIOS). The
directory name and file name are matched case-sensitively; there is no search
outside that path. The format is one `crc32,length,orientation` entry per line
(`crc32` hex, `length` decimal bytes, `orientation` one of `landscape`,
`portrait`), matching the standalone layout; user entries win over built-in
ones and are loaded once per run.

## Touch Input

These games were designed for touchscreens, so touch is the natural way to
play them on phones and tablets. Taps and drags reach the guest as phone
touch events through the RetroArch pointer device, covering both touchscreen
and mouse input. Landscape titles stay correct automatically: pointer
coordinates are mapped through the presented display back to guest
coordinates.

Touch works the same way in the standalone frontend (mouse clicks act as
touch input).

## Virtual Keypad

Set **Virtual Phone Keypad** to `enabled` when the frontend has no suitable
on-screen overlay, for example a bare mobile build or a desktop setup that
should be mouse-only. The core then grows the presented geometry to fit a
phone keypad around the guest screen; the game pixels keep their native size.
The layout follows the **host display orientation** when the frontend reports
it through the private libretro environment command
`RETRO_ENVIRONMENT_GET_HOST_ORIENTATION` (`0x20001`, data points to a `u32`:
`0` portrait, `1` landscape): a portrait host gets a 3×7 dock below the game,
a landscape host gets two 3×4 side rails flanking the centred game. Without
that report the core falls back to the guest screen orientation. Commands
that set a fixed window size may letterbox the taller or wider output, so
prefer aspect-ratio-preserving scaling.

The keypad covers all 19 guest keys: left/right soft keys, OK, four
directions, digits 0–9, `*`, and `#`. The two outer cells of the down row
render a green answer and a red hang-up handset key for visual parity; the
guest ABI has no call or hang-up key codes, so both are decorative and never
emit a guest key. Buttons are hit-tested from the same RetroArch pointer
device: a press inside the keypad writes the guest key and suppresses the
touch, a drag moves the press between buttons, and a release lifts it.
Pointer input over the guest screen keeps working normally.

Keyboard, RetroPad and keypad states are merged into one key mask that is
written once per frame. The guest only sees a press edge when a key bit really
changes, so the keypad must not be applied as a separate pass after the
keyboard: that pass releases every key first, and a single tap would register
as a new press on every frame the button stayed down.

The option is off by default. It is independent of RetroPad input, so
enabling it never disables a physical gamepad or keyboard. Turning it off restores the original geometry on the next frame;
progress and save states are unaffected.

## Keyboard Input

The core polls `RETRO_DEVICE_KEYBOARD` directly, so the full phone keypad
is reachable from a keyboard with the same layout the standalone frontend
uses:

| Phone input | Keyboard |
|---|---|
| Numeric keypad | `0`–`9` |
| Direction pad | Arrow keys |
| Confirm | Enter |
| Left soft key | X |
| Right soft key | Z |
| Star (`*`) key | S |
| Hash (`#`) key | A |

Every guest key has exactly one keyboard key. These physical keys agree with
RetroArch's default keyboard-to-RetroPad mapping and the core's RetroPad
layout below: `X`→A→left soft, `Z`→B→right soft, `S`→X→`*`, `A`→Y→`#`,
`Enter`→Start→confirm, and the arrow keys→D-pad. RetroArch's other default
bindings (`Q`→L, `W`→R, `RShift`→Select) are intentionally unused by the
core, so one physical key never triggers two different guest keys. The digit
keys `0`–`9` are unbound in RetroArch's default RetroPad map and are read
directly by the core.

**Enable Game Focus first** (default: Scroll Lock) when using keyboard input.
RetroArch uses some keys for its own hotkeys by default; Game Focus suspends
those bindings so keystrokes reach the core, while the mapping above still
matches RetroArch's RetroPad defaults. Keyboard and RetroPad combine as a
logical OR per key.

## RetroPad Button Mapping

The layout matches the standalone physical gamepad mapping one-to-one. The
guest keys are the phone keypad ABI: directions, OK (confirm), the two soft
keys, and the star (`*`) / hash (`#`) keys.

| RetroPad Button | Guest key | Action |
|---|---|---|
| D-Pad Up / Left / Right / Down | Up / Left / Right / Down | Direction pad |
| Left or right stick | Up / Left / Right / Down | Same as the D-pad |
| Start | OK | Confirm |
| A (SNES East) | Q | Left soft key |
| B (SNES South) | E | Right soft key |
| X (SNES North) | N | Star (`*`) key |
| Y (SNES West) | M | Hash (`#`) key |
| L3 + D-Pad Up / Down / Left / Right | 1 / 2 / 3 / 4 | Number layer (L3 held) |
| L3 + A / B / X / Y | 5 / 6 / 7 / 8 | Number layer (L3 held) |
| L3 + Start | 9 | Number layer (L3 held) |
| L3 + L | 0 | Number layer (L3 held) |

The last four rows are the **number layer**: hold **L3** (left stick click)
as a modifier and the chords above type the numeric keypad (guest keys 0–9).
Directions accept the D-pad and the sticks alike. While L3 is held the other
pad keys are suppressed; release it to restore the normal mapping. L3 itself
sends nothing. R, Select, L2, R2 and R3 are unused.

## Current Limitations

- File-based MP3 control is not implemented yet
- Compatibility is limited to a subset of CBE applications
