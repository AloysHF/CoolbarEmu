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
- An optional virtual phone keypad rendered below the guest screen and driven
  by the same pointer device, for frontends without a usable overlay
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
| Touch/Pointer Input | enabled, disabled | Whether mouse/touchscreen taps reach the guest |
| Virtual Phone Keypad | disabled, enabled | Draw an interactive phone keypad below the guest screen |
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
coordinates. Use the **Touch/Pointer Input** core option to turn this off
when the frontend overlay needs the pointer instead.

Touch works the same way in the standalone frontend (mouse clicks act as
touch input).

## Virtual Keypad

Set **Virtual Phone Keypad** to `enabled` when the frontend has no suitable
on-screen overlay, for example a bare mobile build or a desktop setup that
should be mouse-only. The core then reports a taller geometry and draws a
3×7 phone keypad below the guest screen; the game pixels keep their native
size at the top. Commands that set a fixed window size may letterbox the
taller output, so prefer aspect-ratio-preserving scaling.

The dock covers all 19 guest keys: left/right soft keys, OK, four directions,
digits 0–9, `*`, and `#`. The guest ABI has no call or hang-up key codes, so
the two outer cells of the down row stay empty and the down key keeps the
same size as every other key. Buttons are hit-tested from the
same RetroArch pointer device: a press inside the dock writes the guest key
and suppresses the touch, a drag moves the press between buttons, and a
release lifts it. Pointer input over the guest screen keeps working normally
when **Touch/Pointer Input** is also enabled.

Keyboard, RetroPad and keypad states are merged into one key mask that is
written once per frame. The guest only sees a press edge when a key bit really
changes, so the keypad must not be applied as a separate pass after the
keyboard: that pass releases every key first, and a single tap would register
as a new press on every frame the button stayed down.

The option is off by default. It is independent of **Touch/Pointer Input**
and of RetroPad input, so enabling it never disables a physical gamepad or
keyboard. Turning it off restores the original geometry on the next frame;
progress and save states are unaffected.

## Keyboard Input

The core polls `RETRO_DEVICE_KEYBOARD` directly, so the full phone keypad
is reachable from a keyboard with the same layout the standalone frontend
uses:

| Phone input | Keyboard |
|---|---|
| Numeric keypad | `0`–`9` |
| Direction pad | Arrow keys or WASD |
| Confirm | Enter or F |
| Left soft key | Q |
| Right soft key | E |
| Star (`*`) key | N |
| Hash (`#`) key | M |

**Enable Game Focus first** (default: Scroll Lock). RetroArch binds the
keyboard to its own hotkeys and RetroPad by default, which captures keys
before the core sees them; Game Focus suspends those bindings so
keystrokes reach the core. Alternatively, unbind the conflicting
keyboard-to-RetroPad and hotkey bindings.

Keyboard and RetroPad combine as a logical OR per key, so either device can
hold a key at any time.

RetroArch's default keyboard-to-RetroPad bindings overlap with the direct
keyboard table on **W**, **S** and **A**: RetroArch maps them to RetroPad
R (right soft), X (left soft) and Y (right soft), while the keyboard table
maps them to up, down and left. When both routes are active, RetroPad wins
for those keys: the direct keyboard contribution is suppressed while the
matching RetroPad button is held, so one physical key never presses two guest
keys. With Game Focus enabled (or the conflicting RetroPad binds unbound) the
WASD table above applies directly.

## RetroPad Button Mapping

The layout matches the standalone physical gamepad mapping one-to-one. The
guest keys are the phone keypad ABI: directions, OK (confirm), the two soft
keys, and the star (`*`) / hash (`#`) keys.

| RetroPad Button | Guest key | Action |
|---|---|---|
| D-Pad Up / Left / Right / Down | Up / Left / Right / Down | Direction pad |
| Left or right stick | Up / Left / Right / Down | Same as the D-pad |
| A (SNES East) | OK | Confirm |
| B (SNES South) | OK | Confirm |
| Start | OK | Confirm |
| X (SNES North) | Q | Left soft key |
| L (left shoulder) | Q | Left soft key |
| Y (SNES West) | E | Right soft key |
| R (right shoulder) | E | Right soft key |
| L2 (left trigger) | N | Star (`*`) key |
| R2 (right trigger) | M | Hash (`#`) key |
| Select + D-Pad Up / Down / Left / Right | 1 / 2 / 3 / 4 | Number layer (Select held) |
| Select + A / B / X / Y | 5 / 6 / 7 / 8 | Number layer (Select held) |
| Select + Start | 9 | Number layer (Select held) |
| Select + L or R | 0 | Number layer (Select held) |

The last four rows are the **number layer**: hold **Select** as a modifier
and the chords above type the numeric keypad (guest keys 0–9). Directions
accept the D-pad and the sticks alike. While Select is held the other pad
keys are suppressed; release it to restore the normal mapping. Select
itself sends nothing, so the star key is L2 alone.

## Current Limitations

- File-based MP3 control is not implemented yet
- Compatibility is limited to a subset of CBE applications
