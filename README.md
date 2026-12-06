# OpenBand

**Stream your Bluetooth headphones' built-in microphone over RFCOMM (Amazon AMA) while keeping your computer locked on stereo A2DP — no HFP/SCO telephony fallback.**

Normally on macOS, Linux, and Windows, opening a Bluetooth headset's microphone forces the OS to switch from **A2DP** (high-quality stereo) to **HFP/SCO** (low-quality 16 kHz mono call mode).

**OpenBand** keeps the host OS locked on stereo A2DP by pulling the headset's microphone over the **Amazon Mobile Accessory (AMA) RFCOMM data channel** (16 kHz / 32 kbps Opus) and feeding it into a native virtual microphone (`OpenBand Stereo Mic`).

> **Important hardware caveat (Airoha vs. Qualcomm DSPs):**
> OpenBand successfully prevents the **host OS** from dropping A2DP (verified on macOS `bluetoothd`: `44.1 kHz / 256 kbps AAC, Flow off = 0, SCO = 0`). However, whether the **headphones themselves** keep playing stereo audio while streaming the AMA mic depends on the headset's internal DSP firmware:
>
> - **Sony WH-1000XM5 (fw `2.5.1`, Airoha `ab156x` / `MT2822`) — Half-duplex only:** Live 16 kHz / 32 kbps Opus mic capture works reliably with zero HFP/SCO switch, **but** Airoha's single-slot DSP arbiter (`audio_src_srv`) locally suspends A2DP playback for the exact duration the mic encoder is active (confirmed on both AMA Opus and Google GSound SBC, including across Multipoint). Stereo resumes ~100–200 ms after capture stops. Great for zero-HFP-glitch dictation/PTT, **not** simultaneous stereo music + talking.
> - **Qualcomm `QCC514x` / `QCC304x` / `QCC517x` headsets (e.g. Bose QC45 / QC Ultra, Sennheiser Momentum 4, B&W Px7/Px8) — Untested (top full-duplex candidates):** Qualcomm's Kymera ADK (`kymera_va.c`) starts voice-assistant mic + encode chains in parallel with the A2DP playback chain rather than tearing down A2DP. **Community testers with Qualcomm AMA headsets are warmly invited to test and open an issue/PR!**
>
> See [`docs/RESEARCH.md`](docs/RESEARCH.md) for the full empirical protocol & DSP investigation (including both AMA v1 and Google GSound/Bisto wire protocols).

---

## How it works

1. OpenBand discovers any connected Bluetooth headset advertising the standard AMA SDP UUID (`931c7e8a-540f-4686-b798-e8df0a2ad9f7`).
2. It connects over Bluetooth Classic RFCOMM and initiates a speech capture session (`ProvideSpeech`) over the data channel — **never opening an HFP/SCO telephony link**.
3. The headset streams live **Opus** microphone audio (32 kbps / 16 kHz CBR, 20 ms frames) over RFCOMM while the host keeps **A2DP stereo streaming uninterrupted**.
4. OpenBand decodes the Opus stream in real time, upsamples it to 48 kHz, and feeds it into a native **virtual microphone** (`OpenBand Stereo Mic`) that Zoom, Discord, Slack, Chrome, and System Settings can use like any normal mic.

---

## Platform Support

| Platform | Bluetooth Transport | Virtual Microphone | Status |
| --- | --- | --- | --- |
| **macOS** | Native `IOBluetooth` RFCOMM | Native CoreAudio HAL plugin (`OpenBandMic.driver`, input-only) + Menu Bar app | Tested live on Sony WH-1000XM5 (fw 2.5.1, macOS 27.2 — mic works; headset DSP mutes A2DP while active) |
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

To uninstall completely:

```bash
bash scripts/uninstall-macos.sh
```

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
- `docs/RESEARCH.md` — Empirical protocol findings for Amazon AMA, Google GSound/Bisto, Sony Protocol v2, and Airoha vs. Qualcomm DSP behavior.

---

## Tested Headphones (PRs welcome!)

| Headset | Chipset | AMA Mic Capture | Host Stays Stereo A2DP | Simultaneous Audio While Mic Open | Notes |
| --- | --- | --- | --- | --- | --- |
| **Sony WH-1000XM5** (fw `2.5.1`) | Airoha `ab156x` / `MT2822` | Yes (16 kHz / 32 kbps Opus) | Yes (`44.1 kHz / 256 kbps AAC`) | **No** (headset DSP mutes A2DP locally) | Same mute on Google GSound SBC (`ch 19/20`) and across Multipoint; stereo resumes ~100 ms after stop |
| Sony WH-1000XM4 / WH-CH720N | Airoha / MediaTek | Untested | — | Untested | Likely same Airoha `audio_src_srv` behavior |
| Bose QC35 II / NC 700 / QC45 / QC Ultra | Qualcomm `QCC` | Untested | — | **Needs testing** | Qualcomm Kymera runs parallel VA + A2DP chains — top candidate for full-duplex |
| Sennheiser Momentum 3 / 4 | Qualcomm `QCC` | Untested | — | **Needs testing** | Top candidate for full-duplex |
| Jabra Elite series | Qualcomm / Bes | Untested | — | Untested | PRs welcome |

---

## License

MIT
