pub mod framing;
pub mod proto;
pub mod session;

/// Standard Bluetooth SDP Service Class UUID for Amazon Alexa Mobile Accessory (AMA).
pub const AMA_SDP_UUID_STR: &str = "931c7e8a-540f-4686-b798-e8df0a2ad9f7";

/// 16-byte big-endian representation of `AMA_SDP_UUID_STR`.
pub const AMA_SDP_UUID_BYTES: [u8; 16] = [
    0x93, 0x1c, 0x7e, 0x8a, 0x54, 0x0f, 0x46, 0x86,
    0xb7, 0x98, 0xe8, 0xdf, 0x0a, 0x2a, 0xd9, 0xf7,
];

pub use framing::{AmaPacket, AmaStream, PacketDecoder, VersionExchange};
pub use proto::{
    AudioFormat, Command, ControlEnvelope, DeviceConfig, DeviceInfo, ErrorCode, SpeechProvider,
};
pub use session::{AmaAction, AmaSession, SessionState};
