# OpenBand

**Use your Bluetooth headphones' built-in microphone while keeping full stereo A2DP audio — on stock firmware, with no extra hardware.**

Normally on macOS, Linux, and Windows, the instant any app opens your Bluetooth headphones' microphone, the OS switches your headphones from **A2DP** (high-quality stereo) to **HFP/SCO** (low-quality 16 kHz mono "call mode"). Everything you hear turns muffled.

**OpenBand** fixes this for non-Apple Bluetooth headphones (Sony WH-1000XM5, WH-1000XM4, Bose QC35 II/700/QC45, Jabra, Sennheiser, and any headset supporting Amazon's AMA Bluetooth profile) by streaming your headphones' microphone over the built-in **AMA RFCOMM data channel** (Opus 16 kHz / 32 kbps) instead of HFP — leaving your stereo A2DP audio stream completely untouched.

---

## How it works

1. OpenBand discovers any connected Bluetooth headset advertising the standard AMA SDP UUID (`931c7e8a-540f-4686-b798-e8df0a2ad9f7`).
2. It connects over Bluetooth Classic RFCOMM and initiates a speech capture session (`ProvideSpeech`) over the data channel — **never opening an HFP/SCO telephony link**.
3. Your headphones stream live **Opus** microphone audio (e.g. 32 kbps / 16 kHz CBR, 20 ms frames) over RFCOMM while **A2DP stereo output continues playing at 44.1/48 kHz**.
4. OpenBand decodes the Opus stream in real time, upsamples it to 48 kHz, and feeds it into a native **virtual microphone** (`OpenBand Stereo Mic`) that Zoom, Discord, Slack, Chrome, and System Settings can use like any normal mic.

> **Known quirk:** Most headphones play their brief built-in voice-assistant start chime (e.g. a ~1.5s "din don" on Sony WH-1000XM5) when a new mic session opens, then immediately resume full stereo playback while streaming the mic. Using **Keep Warm** mode keeps the channel open so you only hear the chime once.

---

## Platform Support

| Platform | Bluetooth Transport | Virtual Microphone | Status |
| --- | --- | --- | --- |
| **macOS** | Native `IOBluetooth` RFCOMM | Native CoreAudio HAL plugin (`OpenBandMic.driver`, input-only) + Menu Bar app | Tested live on Sony WH-1000XM5 (fw 2.5.1, macOS 27.2) |
| **Linux** | Native BlueZ `AF_BLUETOOTH` / `BTPROTO_RFCOMM` | Native PipeWire / PulseAudio `module-pipe-source` (no kernel driver needed) | Implemented (needs community hardware testing) |
| **Windows** | Native WinSock2 `AF_BTH` / `BTHPROTO_RFCOMM` | Outputs to free [VB-Cable](https://vb-audio.com/Cable/) (`CABLE Input` → `CABLE Output`) | Implemented (needs community hardware testing) |

---

## Quick Start

### macOS

Requirements: Xcode Command Line Tools, Rust (`cargo`), and `libopus` (`brew install opus`).

```bash
bash scripts/install-macos.sh
open /Applications/OpenBand.app
```

Then open **System Settings → Sound** (or Zoom / Discord / Slack):
- **Output:** Your Bluetooth headphones (e.g. `WH-1000XM5`) — stays in full stereo!
- **Input:** `OpenBand Stereo Mic`

Or run from the terminal directly:
```bash
cargo run --release -- scan
cargo run --release -- run --mode auto   # or --mode warm
```

### Linux

Requirements: Rust (`cargo`), `libopus0`, `bluez` (`bluetoothctl`, `sdptool`), and `pipewire-pulse` or `pulseaudio-utils` (`pactl`).

```bash
cargo build --release
./target/release/openband scan
./target/release/openband run --mode warm
```

Select **`OpenBand Stereo Mic`** as your input device in your desktop sound settings or app.

### Windows

Requirements: Rust (`cargo`), `opus.dll` next to `openband.exe` (or in `PATH`), and [VB-Cable](https://vb-audio.com/Cable/).

```powershell
cargo build --release
.\target\release\openband.exe scan
.\target\release\openband.exe run --mode warm
```

Select **`CABLE Output (VB-Audio Virtual Cable)`** as your microphone in Windows Sound Settings, Discord, Zoom, or Teams.

---

## Architecture

Zero external Rust crate dependencies — fast offline builds, easy to audit.

- `crates/openband-ama/` — Clean-room AMA v1 transport framing, minimal protobuf codec, and speech session state machine.
- `crates/openband-audio/` — Dynamic `libopus` FFI decoder + 16 kHz → 48 kHz Catmull-Rom cubic upsampler.
- `crates/openband-cli/` — Cross-platform daemon + OS-specific Bluetooth RFCOMM & virtual mic adapters.
- `drivers/macos-hal/` — Input-only macOS CoreAudio `AudioServerPlugIn` (`OpenBandMic.driver`) using CoreAudio custom property IPC (no sandbox hacks, no output clutter).
- `apps/macos-menubar/` — Native Swift macOS menu bar app (`OpenBand.app`).

---

## Tested Headphones (PRs welcome!)

- [x] **Sony WH-1000XM5** (firmware 2.5.1) — 16 kHz / 32 kbps Opus, continuous streaming, 44.1 kHz stereo preserved
- [ ] Sony WH-1000XM4 / WF-1000XM4 / WH-CH720N
- [ ] Bose QC35 II / NC 700 / QC45 / QC Ultra
- [ ] Sennheiser Momentum 3 / 4
- [ ] Jabra Elite series

---

## License

MIT
