# Bluetooth RFCOMM Mic + A2DP Coexistence Research Notes

Empirical hardware investigation conducted on **Sony WH-1000XM5** (VID `0x054C`, PID `0x0DF0`, model `YY2954`, firmware `2.5.1`, Airoha `ab156x` / `MT2822` + Sony `QN1`) paired with macOS `27.2.1` (`BCM_4388C2`).

---

## Summary of Findings

1. **Both hidden Bluetooth Classic voice-assistant mic channels work on stock firmware without triggering HFP/SCO:**
   - **Amazon AMA v1 (`RFCOMM ch 22`, UUID `931c7e8a-540f-4686-b798-e8df0a2ad9f7`):** Streams continuous 16 kHz / 32 kbps Opus CBR (80 B / 20 ms frame; 2 frames = 160 B per `0x10 0x80` voice packet) indefinitely with zero timeout.
   - **Google GSound / Bisto (`RFCOMM ch 19` control `f8d1fbe4-...` + `ch 20` audio `81c2e72a-...`):** Streams continuous 16 kHz / bitpool-24 headerless SBC (~51 kbps; ~676 B per `0x01 0x04` audio frame) on demand.
2. **macOS stays locked in full stereo A2DP (`44.1 kHz / 256 kbps AAC, Flow off = 0, SCO = 0`) during both.**
3. **Yet the WH-1000XM5 locally mutes A2DP playback for the entire duration of either mic stream**, unmuting ~100–200 ms after capture stops.
4. **Root cause (Airoha DSP architecture):** MediaTek/Airoha's audio manager (`audio_src_srv`) uses a single global `ctx->running` pseudo-device slot. When a higher-priority voice pseudo-device (HFP, AMA, or GSound) starts, `audio_src_srv_psedev_interrupt_handle` invokes `bt_sink_srv_a2dp_suspend()` → `bt_sink_srv_a2dp_clear_codec()`, tearing down the local A2DP decoder without sending `AVDTP_SUSPEND` over Bluetooth.
5. **Contrast with Qualcomm QCC514x / QCC304x / QCC517x:** Qualcomm's Kymera ADK (`kymera_va.c`) starts voice-assistant mic and encode chains in parallel (`Kymera_CreateMicChainForLiveCapture`, `Kymera_CreateEncodeChainForLiveCapture`) while boosting DSP clock rather than suspending A2DP. Qualcomm-based AMA/GSound headphones are therefore the primary target for true simultaneous full-duplex stereo + mic via OpenBand.

---

## Wire Protocols Verified Live

### 1. Amazon AMA v1 (`RFCOMM ch 22`)
- **Version Exchange (20 bytes):** `FE 03 01 00 00 F3 00 F3` + 12 zero bytes.
- **Control framing:** `[0x10][0x00][len_u8][ControlEnvelope protobuf]` (or `[0x10][0x01][len_u16_be]` for extended length).
- **Setup sequence:** `GET_DEVICE_INFORMATION` (20) → `GET_DEVICE_CONFIGURATION` (21) → `START_SETUP` (23) → `OVERRIDE_ASSISTANT` (22) → `COMPLETE_SETUP` (24).
- **Start speech:** `PROVIDE_SPEECH` (10) with host-initiated `dialog.id = 0x80000000` (headset returns `0x7FFFFFFF`, which must be passed to `STOP_SPEECH`).
- **Voice stream packets:** `[0x10][0x80][0xA0]` followed by two 80-byte 20 ms 16 kHz / 32 kbps Opus CBR frames.
- **Stop speech:** `STOP_SPEECH` (12) with `dialog.id = 0x7FFFFFFF`.
- **Supported `GET_STATE` feature IDs on WH-1000XM5:** `0x0130` (`A2DP_ENABLED`), `0x0131` (`HFP_ENABLED`), `0x0132` (`A2DP_CONNECTED`), `0x0133` (`HFP_CONNECTED`), `0x0134` (`DISCOVERABLE`), `0x0204` (`PRIVACY_MODE`), `0x0210`/`0x0211` (writable; mapped by Sony to ANC/Ambient Sound toggles).

### 2. Google GSound / Bisto (`RFCOMM ch 19` + `ch 20`)
- **Framing:** `[group: u8][command: u8][length: u16 BE][protobuf payload]`.
- **Opening handshake (ch 19):**
  - Device/status queries: `050c`, `0402`, `0404`, `0411`, `0413`, `0415`, `0e04`.
  - Host info (`0301`): protobuf `field 1 = 418`, `field 2 = uptime_ms`, `field 3 = timezone`.
  - Voice format (`0107`): `08 80 7d 10 30 18 b0 09 20 02 28 02 30 02` (16 kHz).
  - Hotword model query/pick (`0205`, `020b`): XM5 reports `ab156x` with models `400c` / `4004`; selecting `400c` returns `0206` ACK.
  - Session ready: `0902 [38 00]`, `0108`.
- **Start remote mic (ch 19):** `08 06 00 02 08 01` → headset sends codec header `01 02` on ch 20 (`16000 Hz`, mono, 8 subbands, 16 blocks, bitpool 24, loudness allocation, headerless SBC) followed by continuous `01 04` audio packets (~676 B SBC payload each).
- **Stop remote mic (ch 19):** `08 06 00 04 08 00 10 01`.

---

## Complete WH-1000XM5 (`fw 2.5.1`) Bypass Matrix

Every one of the following was tested live on WH-1000XM5 (`2.5.1`) and confirmed **not** to keep A2DP audible while mic capture runs:

- AMA `NOTIFY_SPEECH_STATE` (`PROCESSING=2`, `SPEAKING=3`) both during and *before* `PROVIDE_SPEECH` (barge-in order)
- AMA `ISSUE_MEDIA_CONTROL` (`PAUSE` → `PLAY`) and `SYNCHRONIZE_SETTINGS`
- AMA `SET_STATE` on `0x0210` / `0x0211`
- AVRCP volume bumps and Sony MDR `PLAY_SET_PARAM` (`0xA8 0x20`) writes during active mic capture
- Starting fresh A2DP (`AVDTP_START`) *after* AMA or GSound mic capture is already streaming
- Disabling all Sony DSP features simultaneously via Sony Protocol v2 (`ch 9`): DSEE OFF (`e8 01 00`), EQ OFF (`58 00 00 00`), NC/Ambient OFF (`68 17 01 00 00 00 00`)
- Enabling Sony Alexa Wake Word (`f8 05 00`) prior to capture
- Sony "Prioritize Stable Connection" (`e8 00 01`) — still negotiates AAC-LC (`192 kbps` VBR) with macOS
- GSound `08 06` payload variants (`f1=1/2`, `f2=1`, `f3=1`, `f4=1`, `f5=1`, `08 11 ACCEPT`, minimal handshake without `0107`/`0902`)
- **Cross-device Multipoint split:** Phone playing stereo A2DP while Mac pulls GSound (`ch 20`) or AMA (`ch 22`, normal & barge-in) — A2DP still mutes globally until Mac stops mic capture
- **BLE AMA (`0xFE03`):** Does not stream voice over BLE notifications (`0` packets)
- **Other hardware interfaces verified absent/locked on WH-1000XM5 (`2.5.1`):**
  - **LE Audio (`LC3`):** Absent (all 34 Table-1 + 6 Table-2 Sony `CONNECT_GET_SUPPORT_FUNCTION` entries and all 10 BLE GATT services audited; no `0x184E`/`0x1850`/`0x1853`).
  - **HFP Super Wideband (`LC3-SWB`):** Absent (SDP reports HFP v1.8 `0x0108`, `SupportedFeatures = 0x3D`, CVSD/mSBC only).
  - **Airoha RACE (`ch 21`):** Locked/patched on fw `2.5.1` (0 bytes returned).
  - **USB-C / 3.5mm:** USB-C is charging-only; 3.5mm is stereo-in TRS only and hardware-disables Bluetooth when plugged in.
