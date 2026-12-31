# CoolbarEmu (formerly NicaiEmu) — A Coolbar/CBE application emulator written in Rust

<p align="center">
  <img src="res/logo-banner.png" alt="CoolbarEmu" width="600">
</p>

<p align="center">
  <a href="https://aloyshf.github.io/CoolbarEmu/"><img src="https://img.shields.io/badge/Website-CoolbarEmu-E8553A?logo=githubpages&logoColor=white" alt="Website"></a>
  <a href="https://github.com/AloysHF/CoolbarEmu/actions/workflows/ci.yml"><img src="https://github.com/AloysHF/CoolbarEmu/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://git.libretro.com/libretro/coolbaremu/-/pipelines"><img src="https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Fgit.libretro.com%2Fapi%2Fv4%2Fprojects%2Flibretro%252Fcoolbaremu%2Fpipelines%3Fref%3Dmaster%26per_page%3D1&query=%24%5B0%5D.status&label=Pipeline%20Status&logo=gitlab&cacheSeconds=300" alt="Gitlab Pipeline Status" ></a>
  <a href="https://github.com/AloysHF/CoolbarEmu/releases/latest"><img src="https://img.shields.io/github/v/release/AloysHF/CoolbarEmu" alt="Release"></a>
  <a href="https://github.com/AloysHF/CoolbarEmu/releases"><img src="https://img.shields.io/github/downloads/AloysHF/CoolbarEmu/total" alt="Downloads"></a>
  <a href="https://sonarcloud.io/dashboard?id=AloysHF_CoolbarEmu"><img src="https://sonarcloud.io/api/project_badges/measure?project=AloysHF_CoolbarEmu&metric=alert_status" alt="Quality Gate Status"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-BSD%203--Clause-blue.svg" alt="License: BSD 3-Clause"></a>
  <a href="https://discord.gg/E4SQjXUkZy"><img src="https://img.shields.io/badge/Discord-Join%20Us-5865F2?logo=discord&logoColor=white" alt="Discord"></a>
  <a href="https://qm.qq.com/q/LAO7DKAWUC"><img src="https://img.shields.io/badge/QQ%E7%BE%A4-Join%20Us-12B7F5?logo=tencent-qq&logoColor=white" alt="QQ Group"></a>
</p>

CoolbarEmu is a Rust emulator for Coolbar/CBE applications on feature phones. It loads the executable and packaged resources directly, runs guest code through a pure-Rust ARM core, and bridges the phone services needed by supported games. Save states use the `CBARSTAT` signature; it runs on the desktop, in RetroArch, and in the browser via EmulatorJS.

## Features

- **CBE format support** — section parsing, installed-package extraction, resource lookup and image decoding
- **ARM/Thumb CPU emulation** — little- and big-endian execution with interworking branches
- **Service bridge and XSE scripts** — firmware-style API for memory, resources, display, input, text and state, plus supported XSE 0.8 region events
- **Graphics and text rendering** — RGB565 framebuffer with GIF/PNG reconstruction, sprite alpha, screen composition and GBK/UCS-2 text with an embedded Unicode font
- **Display options** — application-resolved LCD dimensions, automatic landscape rotation, nearest/bilinear/bicubic/xbrz scaling and `--scale`
- **Input** — touch, keyboard + mouse, virtual phone keypad and RetroPad-compatible gamepad, with key remapping
- **Audio and save states** — WAV/MP3/MIDI decoding and stereo mixing, plus versioned, checksummed snapshots and reset
- **Three frontends** — standalone desktop window, libretro core and WebAssembly browser core with a built-in [online player](https://AloysHF.github.io/CoolbarEmu/play.html)
- **Developer tools** — headless mode, PNG screenshots and archive analysis tools

## Quick Start

Requires [Rust](https://www.rust-lang.org/tools/install) (stable). Game files are not included; supply legally obtained CBE applications separately.

```bash
cargo build -p coolbaremu --release
target/release/coolbaremu path/to/game.CBE
```

- **Desktop**: [Standalone Emulator](docs/Standalone-Emulator.md) — input modes, options, scaling and headless mode
- **RetroArch**: [RetroArch Core](docs/RetroArch-Core.md) — installation, core options and RetroPad mapping
- **Browser**: [EmulatorJS Core](docs/EmulatorJS-Core.md) — online player and self-hosting

## Documentation

- [Architecture](docs/architecture.md) — crate structure, naming, service bridge, rendering and boot flow
- [Standalone Emulator](docs/Standalone-Emulator.md) — input modes, all CLI options and controls
- [RetroArch Core](docs/RetroArch-Core.md) and [Android](docs/Android-Libretro-Core.md) / [iOS](docs/iOS-Libretro-Core.md) / [PS Vita](docs/PSV-Libretro-Core.md) / [Switch](docs/Switch-Libretro-Core.md) / [EmulatorJS](docs/EmulatorJS-Core.md) cores
- [Game File Formats](docs/Game-File-Formats.md) — CBE container structure
- [Game Compatibility](docs/Game-Compatibility.md) — tested applications, screenshots and known limitations
- [Contributing](docs/CONTRIBUTING.md) — code style, testing and PR process

## License

This project is licensed under the [BSD 3-Clause License](LICENSE).
