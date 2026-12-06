//! Minimal clean-room protobuf wire encoder/decoder for AMA v1 control messages.

/// AMA Command enum values (matching wire field numbers in ControlEnvelope).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    ProvideSpeech,          // 10
    StartSpeech,            // 11
    StopSpeech,             // 12
    EndpointSpeech,         // 13
    NotifySpeechState,      // 14
    GetDeviceInformation,   // 20
    GetDeviceConfiguration, // 21
    OverrideAssistant,      // 22
    StartSetup,             // 23
    CompleteSetup,          // 24
    NotifyDeviceConfig,     // 25
    GetDeviceFeatures,      // 28
    SynchronizeSettings,    // 50
    KeepAlive,              // 55
    GetState,               // 100
    SetState,               // 101
    SynchronizeState,       // 102
    Unknown(u64),
}

impl Command {
    pub fn from_u64(v: u64) -> Self {
        match v {
            10 => Self::ProvideSpeech,
            11 => Self::StartSpeech,
            12 => Self::StopSpeech,
            13 => Self::EndpointSpeech,
            14 => Self::NotifySpeechState,
            20 => Self::GetDeviceInformation,
            21 => Self::GetDeviceConfiguration,
            22 => Self::OverrideAssistant,
            23 => Self::StartSetup,
            24 => Self::CompleteSetup,
            25 => Self::NotifyDeviceConfig,
            28 => Self::GetDeviceFeatures,
            50 => Self::SynchronizeSettings,
            55 => Self::KeepAlive,
            100 => Self::GetState,
            101 => Self::SetState,
            102 => Self::SynchronizeState,
            other => Self::Unknown(other),
        }
    }

    pub fn to_u64(self) -> u64 {
        match self {
            Self::ProvideSpeech => 10,
            Self::StartSpeech => 11,
            Self::StopSpeech => 12,
            Self::EndpointSpeech => 13,
            Self::NotifySpeechState => 14,
            Self::GetDeviceInformation => 20,
            Self::GetDeviceConfiguration => 21,
            Self::OverrideAssistant => 22,
            Self::StartSetup => 23,
            Self::CompleteSetup => 24,
            Self::NotifyDeviceConfig => 25,
            Self::GetDeviceFeatures => 28,
            Self::SynchronizeSettings => 50,
            Self::KeepAlive => 55,
            Self::GetState => 100,
            Self::SetState => 101,
            Self::SynchronizeState => 102,
            Self::Unknown(v) => v,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    Success,       // 0
    Unknown,       // 1
    Internal,      // 2
    Unsupported,   // 3
    UserCancelled, // 4
    NotFound,      // 5
    Invalid,       // 6
    Busy,          // 7
    Other(u64),
}

impl ErrorCode {
    pub fn from_u64(v: u64) -> Self {
        match v {
            0 => Self::Success,
            1 => Self::Unknown,
            2 => Self::Internal,
            3 => Self::Unsupported,
            4 => Self::UserCancelled,
            5 => Self::NotFound,
            6 => Self::Invalid,
            7 => Self::Busy,
            other => Self::Other(other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioFormat {
    PcmL16_16kHzMono,         // 0
    Opus16kHz32kbpsCbr20ms,   // 1 (80 bytes / 20ms frame)
    Opus16kHz16kbpsCbr20ms,   // 2 (40 bytes / 20ms frame)
    Msbc,                     // 3
    Unknown(u64),
}

impl AudioFormat {
    pub fn from_u64(v: u64) -> Self {
        match v {
            0 => Self::PcmL16_16kHzMono,
            1 => Self::Opus16kHz32kbpsCbr20ms,
            2 => Self::Opus16kHz16kbpsCbr20ms,
            3 => Self::Msbc,
            other => Self::Unknown(other),
        }
    }

    pub fn opus_frame_bytes(self) -> Option<usize> {
        match self {
            Self::Opus16kHz32kbpsCbr20ms => Some(80),
            Self::Opus16kHz16kbpsCbr20ms => Some(40),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceInfo {
    pub serial_number: String,
    pub name: String,
    pub device_type: String,
    pub battery_level: Option<u32>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeviceConfig {
    pub needs_assistant_override: bool,
    pub needs_setup: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpeechProvider {
    pub audio_profile: u64,
    pub audio_format: AudioFormat,
    pub dialog_id: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlEnvelope {
    pub command: Command,
    pub is_response: bool,
    pub error_code: ErrorCode,
    pub device_info: Option<DeviceInfo>,
    pub device_config: Option<DeviceConfig>,
    pub speech_provider: Option<SpeechProvider>,
}

// --- Low-level protobuf wire helpers ---

pub fn encode_varint(mut v: u64, out: &mut Vec<u8>) {
    loop {
        let mut b = (v & 0x7F) as u8;
        v >>= 7;
        if v != 0 {
            b |= 0x80;
        }
        out.push(b);
        if v == 0 {
            break;
        }
    }
}

pub fn put_varint_field(field_num: u64, v: u64, out: &mut Vec<u8>) {
    encode_varint(field_num << 3, out);
    encode_varint(v, out);
}

pub fn put_bytes_field(field_num: u64, payload: &[u8], out: &mut Vec<u8>) {
    encode_varint((field_num << 3) | 2, out);
    encode_varint(payload.len() as u64, out);
    out.extend_from_slice(payload);
}

fn read_varint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut val = 0u64;
    let mut shift = 0u32;
    while *pos < buf.len() {
        let b = buf[*pos];
        *pos += 1;
        val |= ((b & 0x7F) as u64).checked_shl(shift)?;
        if (b & 0x80) == 0 {
            return Some(val);
        }
        shift += 7;
        if shift >= 64 {
            return None;
        }
    }
    None
}

enum FieldValue<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

fn iter_fields(buf: &[u8]) -> Vec<(u64, FieldValue<'_>)> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < buf.len() {
        let Some(tag) = read_varint(buf, &mut pos) else {
            break;
        };
        let field_num = tag >> 3;
        let wire_type = tag & 0x07;
        match wire_type {
            0 => {
                let Some(v) = read_varint(buf, &mut pos) else {
                    break;
                };
                out.push((field_num, FieldValue::Varint(v)));
            }
            2 => {
                let Some(len) = read_varint(buf, &mut pos) else {
                    break;
                };
                let end = pos.saturating_add(len as usize).min(buf.len());
                out.push((field_num, FieldValue::Bytes(&buf[pos..end])));
                pos = end;
            }
            5 => pos = (pos + 4).min(buf.len()),
            1 => pos = (pos + 8).min(buf.len()),
            _ => break,
        }
    }
    out
}

fn parse_device_info(buf: &[u8]) -> DeviceInfo {
    let mut info = DeviceInfo::default();
    for (f, val) in iter_fields(buf) {
        match (f, val) {
            (1, FieldValue::Bytes(b)) => info.serial_number = String::from_utf8_lossy(b).into(),
            (2, FieldValue::Bytes(b)) => info.name = String::from_utf8_lossy(b).into(),
            (4, FieldValue::Bytes(b)) => info.device_type = String::from_utf8_lossy(b).into(),
            (6, FieldValue::Bytes(b)) => {
                for (bf, bv) in iter_fields(b) {
                    if let (1, FieldValue::Varint(lvl)) = (bf, bv) {
                        info.battery_level = Some(lvl as u32);
                    }
                }
            }
            _ => {}
        }
    }
    info
}

fn parse_device_config(buf: &[u8]) -> DeviceConfig {
    let mut cfg = DeviceConfig::default();
    for (f, val) in iter_fields(buf) {
        match (f, val) {
            (1, FieldValue::Varint(v)) => cfg.needs_assistant_override = v != 0,
            (2, FieldValue::Varint(v)) => cfg.needs_setup = v != 0,
            _ => {}
        }
    }
    cfg
}

fn parse_speech_provider(buf: &[u8]) -> SpeechProvider {
    let mut audio_profile = 0;
    let mut audio_format = AudioFormat::Opus16kHz32kbpsCbr20ms;
    let mut dialog_id = 0x7FFF_FFFFu32;

    for (f, val) in iter_fields(buf) {
        match (f, val) {
            (1, FieldValue::Bytes(b)) => {
                for (sf, sv) in iter_fields(b) {
                    match (sf, sv) {
                        (1, FieldValue::Varint(v)) => audio_profile = v,
                        (2, FieldValue::Varint(v)) => audio_format = AudioFormat::from_u64(v),
                        _ => {}
                    }
                }
            }
            (2, FieldValue::Bytes(b)) => {
                for (df, dv) in iter_fields(b) {
                    if let (1, FieldValue::Varint(id)) = (df, dv) {
                        dialog_id = id as u32;
                    }
                }
            }
            _ => {}
        }
    }

    SpeechProvider {
        audio_profile,
        audio_format,
        dialog_id,
    }
}

pub fn decode_envelope(buf: &[u8]) -> ControlEnvelope {
    let mut env = ControlEnvelope {
        command: Command::Unknown(0),
        is_response: false,
        error_code: ErrorCode::Success,
        device_info: None,
        device_config: None,
        speech_provider: None,
    };

    for (f, val) in iter_fields(buf) {
        match (f, val) {
            (1, FieldValue::Varint(c)) => env.command = Command::from_u64(c),
            (9, FieldValue::Bytes(resp)) => {
                env.is_response = true;
                for (rf, rv) in iter_fields(resp) {
                    match (rf, rv) {
                        (1, FieldValue::Varint(e)) => env.error_code = ErrorCode::from_u64(e),
                        (3, FieldValue::Bytes(b)) => env.device_info = Some(parse_device_info(b)),
                        (10, FieldValue::Bytes(b)) => {
                            env.device_config = Some(parse_device_config(b))
                        }
                        (15, FieldValue::Bytes(b)) => {
                            if !b.is_empty() {
                                env.speech_provider = Some(parse_speech_provider(b));
                            }
                        }
                        _ => {}
                    }
                }
            }
            (25, FieldValue::Bytes(notify)) => {
                for (nf, nv) in iter_fields(notify) {
                    if let (1, FieldValue::Bytes(b)) = (nf, nv) {
                        env.device_config = Some(parse_device_config(b));
                    }
                }
            }
            _ => {}
        }
    }

    env
}

// --- Outbound ControlEnvelope builders ---

pub fn build_empty_command(cmd: Command) -> Vec<u8> {
    let mut out = Vec::new();
    let num = cmd.to_u64();
    put_varint_field(1, num, &mut out);
    put_bytes_field(num, &[], &mut out);
    out
}

pub fn build_error_code_command(cmd: Command, error_code: u64) -> Vec<u8> {
    let mut payload = Vec::new();
    put_varint_field(1, error_code, &mut payload);
    let mut out = Vec::new();
    let num = cmd.to_u64();
    put_varint_field(1, num, &mut out);
    put_bytes_field(num, &payload, &mut out);
    out
}

pub fn build_ack(cmd: Command) -> Vec<u8> {
    let mut resp = Vec::new();
    put_varint_field(1, 0, &mut resp);
    let mut out = Vec::new();
    put_varint_field(1, cmd.to_u64(), &mut out);
    put_bytes_field(9, &resp, &mut out);
    out
}

pub fn build_provide_speech(dialog_id: u32) -> Vec<u8> {
    let mut dialog = Vec::new();
    put_varint_field(1, dialog_id as u64, &mut dialog);
    let mut provide = Vec::new();
    put_bytes_field(1, &dialog, &mut provide);
    let mut out = Vec::new();
    put_varint_field(1, Command::ProvideSpeech.to_u64(), &mut out);
    put_bytes_field(10, &provide, &mut out);
    out
}

pub fn build_stop_speech(dialog_id: u32) -> Vec<u8> {
    let mut dialog = Vec::new();
    put_varint_field(1, dialog_id as u64, &mut dialog);
    let mut stop = Vec::new();
    put_varint_field(1, 0, &mut stop); // error_code = SUCCESS
    put_bytes_field(2, &dialog, &mut stop);
    let mut out = Vec::new();
    put_varint_field(1, Command::StopSpeech.to_u64(), &mut out);
    put_bytes_field(12, &stop, &mut out);
    out
}

/// `state`: 0 = IDLE, 1 = LISTENING, 2 = PROCESSING, 3 = SPEAKING.
pub fn build_notify_speech_state(state: u64) -> Vec<u8> {
    let mut payload = Vec::new();
    put_varint_field(1, state, &mut payload);
    let mut out = Vec::new();
    put_varint_field(1, Command::NotifySpeechState.to_u64(), &mut out);
    put_bytes_field(14, &payload, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_live_xm5_provide_speech_response() {
        // Real bytes observed from Sony WH-1000XM5 firmware 2.5.1
        let raw = [
            0x08, 0x0a, 0x4a, 0x10, 0x7a, 0x0e, 0x0a, 0x04, 0x08, 0x01, 0x10, 0x01, 0x12, 0x06,
            0x08, 0xff, 0xff, 0xff, 0xff, 0x07,
        ];
        let env = decode_envelope(&raw);
        assert_eq!(env.command, Command::ProvideSpeech);
        assert!(env.is_response);
        assert_eq!(env.error_code, ErrorCode::Success);
        let sp = env.speech_provider.expect("speech_provider");
        assert_eq!(sp.audio_profile, 1);
        assert_eq!(sp.audio_format, AudioFormat::Opus16kHz32kbpsCbr20ms);
        assert_eq!(sp.dialog_id, 0x7FFF_FFFF);
    }

    #[test]
    fn encodes_provide_speech_with_host_dialog_id() {
        let bytes = build_provide_speech(0x8000_0000);
        assert_eq!(
            bytes,
            vec![0x08, 0x0a, 0x52, 0x08, 0x0a, 0x06, 0x08, 0x80, 0x80, 0x80, 0x80, 0x08]
        );
    }
}
