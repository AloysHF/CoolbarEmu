# Standalone Emulator

This guide covers installing and running the standalone `coolbaremu` binary,
loading games, keyboard/mouse and physical gamepad controls, the virtual
phone keypad, headless mode, and all command-line options.

## Supported Platforms

| Platform | Architecture | Status |
|----------|-------------|--------|
| Windows | x86_64 | ✅ |
| macOS | x86_64, aarch64 | ✅ |
| Linux | x86_64, aarch64 | ✅ |

## Installation

Download the latest standalone binary for your platform from the
[Releases](https://github.com/AloysHF/CoolbarEmu/releases) page.

You can also build it from source:

```bash
cargo build -p coolbaremu --release
```

The binary is produced at `target/release/coolbaremu` (`.exe` on Windows).

## GUI launcher

Starting `coolbaremu` with **no arguments** opens a launcher window instead of
printing a CLI error. It lets you pick a `.CBE` game file and the optional
system directory, and spawns the same executable with explicit CLI arguments.
Dropping a file sets the game, dropping a folder sets the system directory.

The system directory is optional: it is scanned for the user orientation
profile `coolbaremu/coolbaremu_orientation.csv` (see
[Screen Orientation](#screen-orientation)). Leaving the field empty uses the
CLI default `system` directory; a non-empty path that does not exist blocks
launching until corrected.

The launcher shows the equivalent command line (`coolbaremu.exe …`) live as
you edit the form, with a copy button for pasting into a terminal. An optional
extra-arguments field appends additional CLI flags (for example `--fullscreen`)
to both the preview and the launched process. The `添加参数` list is generated
from the real `coolbaremu` CLI definition, so every available option is listed
with its Chinese description, value placeholder and default; clicking an entry
inserts it. Typing `--` shows matching completions, and the field checks the
input live: unknown options, missing values, options already set by the form
(`--system-dir`), duplicates and stray positional arguments are reported and
block launching until fixed.

Passing **any** argument — including `--help`, `--version`, a game path, or a
headless flag — bypasses the launcher and keeps the command-line behaviour
described below. The launcher remembers the last system directory and recent
games in the platform config directory (`%APPDATA%\coolbaremu` on Windows,
`~/Library/Application Support/coolbaremu` on macOS,
`$XDG_CONFIG_HOME/coolbaremu` or `~/.config/coolbaremu` on Linux). Child
output goes to `%TEMP%\coolbaremu-last-launch.log` and its tail is shown if the
emulator exits with an error. When started by double-click on Windows, the
short-lived console window is hidden; a terminal you opened yourself stays
open.

The launcher UI lives in the shared [`emu-shell`](https://github.com/AloysHF/emu-shell)
crate so future emulator projects can reuse the same shell instead of copying
the window code.

## Synopsis

```text
coolbaremu [OPTIONS] <GAME_PATH>
```

## Options

| Option | Value | Default | Description |
|---|---|---|---|
| `<GAME_PATH>` | path | *required* | Path to the CBE game file. |
| `-l, --list` | flag | off | List packaged resources and exit. |
| `--scale <SCALE>` | integer 1–8 | `1` | Integer window scale factor. Default 1 matches the active guest LCD dimensions and orientation. |
| `--filter <FILTER>` | `nearest` \| `bilinear` \| `bicubic` \| `xbrz` | `nearest` | Pixel scaling filter for display output. |
| `--orientation <ORIENTATION>` | `auto` \| `landscape` \| `portrait` | `auto` | Present the game in landscape or portrait. `auto` uses the built-in landscape-game profile; explicit values override it. |
| `--system-dir <DIR>` | path | `system` | System directory scanned for `coolbaremu/coolbaremu_orientation.csv` (see [Screen orientation](#screen-orientation)). |
| `--remap <GUEST_KEY:KEY>` | `GUEST_KEY:KEY` | — | Remap a guest key to a host key. Repeatable. |
| `--virtual-keypad` | flag | off | Show an interactive phone keypad around the game screen (see [Virtual Keypad](#virtual-keypad)). |
| `--fullscreen` | flag | off | Run in borderless fullscreen. |
| `--window-backend <BACKEND>` | `auto` \| `x11` \| `wayland` | `auto` | Window backend on Linux/BSD (see [Window backend](#window-backend)). Ignored on Windows and macOS. |
| `--volume <VOLUME>` | 0–100 | `100` | Audio volume. |
| `--headless` | flag | off | Run without opening a window. |
| `--frames <COUNT>` | integer | `60` | Frames to run in headless mode. |
| `--instruction-limit <COUNT>` | integer | `100000000` | Maximum guest instructions per callback. |
| `-S, --screenshot <PATH>` | path | — | Run headlessly, save a PNG screenshot, and exit. |
| `--screenshot-frames <COUNT>` | integer | `30` | Frames to run before capture. |
| `--save-state <PATH>` | path | — | Write a save state to this path when the emulator exits. |
| `--load-state <PATH>` | path | — | Load a save state from this path before running. |
| `-V, --version` | flag | — | Print the emulator version and exit. |
| `-v, --verbose` | flag | off | Enable debug logging. |

## Loading Games

The standalone emulator accepts `.CBE` files:

```bash
# Load a game directly
coolbaremu path/to/game.CBE

# Open a 2x window (480×800 for portrait, 800×480 for landscape)
coolbaremu path/to/game.CBE --scale 2

# Run fullscreen with the xbrz pixel-art scaler
coolbaremu path/to/game.CBE --fullscreen --filter xbrz

# List resources in the archive
coolbaremu path/to/game.CBE --list
```

### Automatic resource installation

Launch the original CBE as usual and let the first installation finish. For
supported installers, CoolbarEmu creates the game's resource directory beside
the CBE. Subsequent launches read those resources directly. This also works
in headless mode. Keep the directory with the CBE when moving the game.

The original CBE and existing directories are left untouched. Keep versions
that use the same directory name in separate folders. If the content folder
is read-only, the game can still install in memory and may repeat installation
at the next launch. Quitting before installation finishes leaves no completed
directory. Ordinary guest writes such as progress updates stay in memory.

## Default Key Mappings

The keyboard and mouse are the primary PC input and work the same way as in
the RetroArch core for touch: mouse clicks act as touch input. The keyboard
covers the entire phone keypad.

| Phone Input | Keyboard |
| --- | --- |
| Direction pad | Arrow keys |
| Confirm | Enter |
| Left soft key | X |
| Right soft key | Z |
| Numeric keypad | 0–9 |
| Star (`*`) key | S |
| Hash (`#`) key | A |
| Exit | Escape |

Each phone key has exactly one default host key; unused keys such as `W`,
`Q`, `F`, `N`, `M` and `RightShift` do nothing.

The window also accepts mouse clicks as touch input on the active guest screen,
which touch-driven games (such as 魔塔, 孤岛, 大家来数钱, and 魔鬼理发师) use
for menus and in-game controls. 孤岛's main menu uses one click to select an
item and a second click to activate it.

The `--remap` option rebinds a guest key to any host key using
`GUEST_KEY:KEY` syntax. Guest key names are `0`–`9`, `q`, `e`, `enter`,
`left`, `right`, `up`, `down`, `n`, and `m`; host keys use names such as
`space`, `x`, `f1`, or `backspace`. Escape is always reserved for exiting:

```bash
# Confirm with Space instead of Enter
coolbaremu path/to/game.CBE --remap enter:space

# Put the dpad on WASD and confirm on Space
coolbaremu path/to/game.CBE --remap up:w --remap down:s --remap left:a --remap right:d --remap enter:space
```

## Physical Gamepads

Physical controllers (Xbox-style pads, DualShock/DualSense, generic USB or
Bluetooth gamepads) are polled each frame in addition to the keyboard. The
first connected pad is used; keyboard and gamepad inputs combine as a logical
OR.

Default mapping (RetroPad-compatible, matching the libretro core one-to-one;
every guest key is reachable exactly once):

| Control | Phone input |
| --- | --- |
| D-pad or left/right stick (0.5 deadzone) | Direction pad |
| Start | Confirm |
| A / South (Xbox A / PS Cross) | Left soft key |
| B / East (Xbox B / PS Circle) | Right soft key |
| X / North (Xbox Y / PS Triangle) | Star key (`*`) |
| Y / West (Xbox X / PS Square) | Hash key (`#`) |
| L3 + D-pad ↑ / ↓ / ← / → | Number layer: 1 / 2 / 3 / 4 |
| L3 + A / B / X / Y | Number layer: 5 / 6 / 7 / 8 |
| L3 + Start | Number layer: 9 |
| L3 + L (left bumper) | Number layer: 0 |

The last four rows are the **number layer**: hold **L3** (left stick click)
as a modifier and the chords above type digits. Directions accept the
D-pad and the sticks alike, and face-button letters follow the RetroPad
convention used everywhere else in this table. While L3 is held the pad's
other keys are suppressed; release it to restore the normal mapping. L3
itself sends nothing. R, L2, R2, L3 without a chord, and Select are unused.

```bash
# Show the clickable phone keypad below the game
coolbaremu path/to/game.CBE --virtual-keypad
```

## Virtual Keypad

`--virtual-keypad` draws a phone-shaped keypad around the guest screen: a
3×7 dock below in portrait, or two 3×4 side rails flanking the centred game
in landscape. The standalone frontend follows the guest screen orientation;
the libretro core follows the host display orientation reported by the
frontend. The game view keeps its native size and stays clickable as touch
input; the keypad is a separate band beside it. The keypad replaces the
earlier read-only gamepad overlay.

The portrait grid covers every guest key the Coolbar ABI defines:

| Row | Left | Middle | Right |
| --- | --- | --- | --- |
| 1 | `L` (left soft key, guest 12) | `^` (up, 17) | `R` (right soft key, 13) |
| 2 | `<` (left, 15) | `OK` (14) | `>` (right, 16) |
| 3 | answer | `v` (down, 18) | hang-up |
| 4 | `1` | `2` | `3` |
| 5 | `4` | `5` | `6` |
| 6 | `7` | `8` | `9` |
| 7 | `*` (19) | `0` | `#` (20) |

The two outer cells of row 3 render green answer and red hang-up handset
keys for visual parity. The guest has no call or hang-up key codes, so they
are decorative and never emit a key. Pressing a button calls the same guest
key path as the keyboard; holding it keeps the key down, dragging to another
button releases the first and presses the second, and releasing the mouse
releases the key. Clicks inside the keypad are consumed by it and are never
forwarded as guest touches.

Keyboard, gamepad and keypad states are merged into one key mask and written
once per frame. The guest only receives a press edge when a key bit actually
changes, so the keypad cannot be written as a second pass after the keyboard:
that pass would release every key first and turn a single tap into a fresh
press on every frame the button stayed down.

Every button is a sculpted glass keycap on a dark panel: a per-group outline,
a vertical keycap gradient, a top highlight and a darker lower lip. Labels
use a 5×7 dot-matrix face, and the T9 keys 2–9 carry 3×5 letter captions
(`ABC` … `WXYZ`) under the digit. OK is an emphasised accent key, drawn as a
capsule in the portrait dock and a circle in the side rails. A held key
flattens and lights up in its group colour with dark ink. Chip width is
capped at a 3.5:1 ratio, and side rails are vertically centred. The keypad is
rendered at native resolution before scaling, so it stays crisp at any window
size and is included in `--screenshot` output.

The keypad is off by default; keyboard and physical gamepad input keep
working while it is open.

## Headless Mode

Run the emulator without a window — useful for automated testing and batch
processing:

```bash
# Run 120 frames silently and exit
coolbaremu path/to/game.CBE --headless --frames 120

# Older-style screenshot-only headless run
coolbaremu path/to/game.CBE --screenshot /dev/null --screenshot-frames 120
```

New save states use format version 4 and preserve scene script state. The
emulator also loads version 3 snapshots.

## Display Scaling

The core resolves the active guest LCD dimensions during startup, using screen
clips, clears, and background layout. Supported portrait sizes are 176×220,
240×320, 240×352, and 240×400, with matching landscape variants. Unresolved
content uses 240×400. By default the window matches the active display (1:1). Use `--scale` for an integer upscale (1–8); the window is
then `resolution × scale` with no letterboxing. Inside that window the frame
is centered with black bars while preserving the aspect ratio, and the
`--filter` option selects the upscaler:

- `nearest` keeps hard pixel edges (best for pixel art);
- `bilinear` smooths pixels with 2×2 interpolation;
- `bicubic` applies separable Catmull-Rom interpolation;
- `xbrz` smooths pixel-art diagonals while retaining sharp edges.

## Screen Orientation

Games packaged for the original phone's rotated landscape LCD are presented
at the rotated active LCD dimensions automatically through a built-in content
profile keyed by archive CRC-32 and size. Use `--orientation landscape|portrait` to override the
detection for a single run. When the presentation swaps dimensions, the
default desktop window is also landscape so the frame fills the window
instead of sitting in a portrait shell with large black bars. Pass `--scale`
to open a larger window.

For a landscape game outside the built-in profile, place extra entries in
`<system-dir>/coolbaremu/coolbaremu_orientation.csv` instead of waiting for a
core update. The default system directory is `system`, so the file is
`system/coolbaremu/coolbaremu_orientation.csv`; use `--system-dir` to point at
another directory. The path components and the file name are matched
case-sensitively. The file is CSV text with one `crc32,length,orientation`
entry per line (`crc32` in hex with an optional `0x` prefix, `length` in
decimal bytes, `orientation` one of `landscape`, `portrait`; blank lines and
`#` comments are ignored). Compute the identity of a game file with any CRC-32
tool:

```text
# crc32,length,orientation
282fe73d,1143317,landscape
0x9c5e0674,958874,landscape
```

User entries win over built-in ones with the same identity, so they can also
force `portrait` to un-rotate a misprofiled game.

## Window Backend

On Linux/BSD the standalone talks to the desktop through either X11 (XWayland
on Wayland sessions) or the native Wayland protocol. X11 windows receive the
standard title bar with minimize/maximize/close buttons from the window
manager. minifb's Wayland backend only gets those decorations on compositors
that implement the xdg-decoration protocol, so on GNOME the window otherwise
opens with no title bar and no buttons.

`--window-backend` selects the backend:

- `auto` (default) prefers X11 whenever `DISPLAY` is set and falls back to
  Wayland otherwise;
- `x11` forces X11 and fails when `DISPLAY` is not set;
- `wayland` forces native Wayland and fails outside a Wayland session.

Windows and macOS builds only have their native windowing system and ignore
the option.

On a scaled Wayland session, XWayland's X11 coordinate space is denser than
logical pixels: a 125 % desktop with a 1536×864 logical size exposes a
3072×1728 X screen, i.e. one logical pixel spans 2 X11 pixels. The X11
backend multiplies the requested window size by that density factor — read
from the session's XSETTINGS `Gdk/WindowScalingFactor`, falling back to
`Xft.dpi ÷ 96` — so the window keeps the same on-screen size it would have
under the Wayland backend. Without either signal the factor is 1, and native
X11 sessions (where X11 pixels already *are* the desktop pixels) are never
rescaled. A `XWayland X11 density 2x: opening 480x800 window ...` log line
reports the adjustment when it applies.

## Audio

`--volume` sets the playback volume from 0 to 100. The emulator plays guest
WAV/MP3/MIDI audio at 44.1 kHz stereo through the default system output device.
If no device is available the emulator continues silently and logs a warning.

`--auto-bgm` plays the first packaged MIDI resource as background music when a
game never calls the audio manager on its own. Some games (for example the
local 魔塔 build) ship `.mid` soundtrack resources but never issue audio-manager
calls, so the music stays silent without this option. The layer restarts the
MIDI after each pass and hands audio back to the game as soon as the guest
issues its own audio call.

## Input Timing

The guest screen scheduler runs every 100ms. A pressed key produces one
`KeyDown` edge, while `KeyHold` remains active on every guest tick until the
physical key is released. This preserves continuous movement and walking
animation without synthesizing host-side repeat pulses.

## Screenshot Mode

Capture a PNG screenshot after a number of frames, then exit:

```bash
# Take a screenshot after 120 frames
coolbaremu path/to/game.CBE --screenshot screenshot.png --screenshot-frames 120
```

This is used by the batch screenshot script (`scripts/batch-screenshots.ps1`)
to generate screenshots for all games at once. Screenshots always use the
native framebuffer resolution.

## Headless Validation Tool

The `cbe_boot` tool runs the same machine core without opening a window. A key
event uses `FRAME:PHONE_KEY` syntax. A held range uses
`START_FRAME:END_FRAME:PHONE_KEY`, with the end frame excluded.

Touch input uses raw framebuffer coordinates (counter-rotate landscape
presentations). A tap uses `--pointer-event FRAME:X:Y`, pressing and releasing
around that frame's callbacks. Games that react to presses and drags need the
held forms: `--pointer-hold START:END:X:Y` keeps the pointer down from the
start frame to the end frame, and `--pointer-drag
START:END:X1:Y1:X2:Y2` presses at `X1:Y1`, moves to `X2:Y2` at the midpoint
and releases at the end frame.

```bash
cargo run --release -p coolbaremu-tools --bin cbe_boot -- \
  path/to/game.CBE --frames 120 --key-event 1:14 --screenshot frame.png

cargo run --release -p coolbaremu-tools --bin cbe_boot -- \
  path/to/game.CBE --frames 120 --key-hold 30:60:16 --screenshot held.png

cargo run --release -p coolbaremu-tools --bin cbe_boot -- \
  path/to/game.CBE --frames 240 --pointer-drag 150:180:139:200:100:160 \
  --pointer-hold 185:215:24:370 --screenshot shot.png
```

Set `CBE_TRACE=all` to trace every bridged service, or provide comma-separated
service filters such as `CBE_TRACE=4:24,6:3`. Tracing is disabled by default.

## Batch Screenshots

To capture every CBE application in the local validation directory, run:

```powershell
pwsh scripts/batch-screenshots.ps1 -GameDirectory path/to/games
```

The script builds the standalone `coolbaremu` executable, runs each application
with default or application-specific capture timing, and writes PNG captures
to `docs/images`. Headless capture keeps the last guest-rendered frame if a
later callback stops. Blank frames and applications that stop before drawing
are reported as failures. Use `-Frames`, `-Binary`, `-GameDirectory`, or
`-OutputDirectory` to override the script defaults where applicable.

## Examples

```bash
# Basic usage
coolbaremu path/to/game.CBE

# 2x integer window scale
coolbaremu path/to/game.CBE --scale 2

# Fullscreen with the xbrz filter and virtual keypad
coolbaremu path/to/game.CBE --fullscreen --filter xbrz --virtual-keypad

# Take a screenshot and exit
coolbaremu path/to/game.CBE --screenshot shot.png --screenshot-frames 120

# Run and write a save state when the window closes
coolbaremu path/to/game.CBE --save-state game.sav

# Resume from a save state
coolbaremu path/to/game.CBE --load-state game.sav

# List archive contents
coolbaremu path/to/game.CBE --list

# Run 120 frames without a window
coolbaremu path/to/game.CBE --headless --frames 120

# Verbose logging
coolbaremu path/to/game.CBE --verbose
```
