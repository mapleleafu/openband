//! AMA v1 transport framing over Bluetooth RFCOMM.

/// 20-byte AMA v1 version exchange header sent at the start of an RFCOMM session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionExchange {
    pub major: u8,
    pub minor: u8,
    pub max_packet_size: u16,
    pub max_transaction_size: u16,
}

impl VersionExchange {
    pub const MAGIC: [u8; 2] = [0xFE, 0x03];
    pub const LEN: usize = 20;

    pub fn new(max_packet_size: u16, max_transaction_size: u16) -> Self {
        Self {
            major: 1,
            minor: 0,
            max_packet_size,
            max_transaction_size,
        }
    }

    pub fn encode(&self) -> [u8; Self::LEN] {
        let mut buf = [0u8; Self::LEN];
        buf[0] = Self::MAGIC[0];
        buf[1] = Self::MAGIC[1];
        buf[2] = self.major;
        buf[3] = self.minor;
        let pkt = self.max_packet_size.to_be_bytes();
        let tx = self.max_transaction_size.to_be_bytes();
        buf[4] = pkt[0];
        buf[5] = pkt[1];
        buf[6] = tx[0];
        buf[7] = tx[1];
        buf
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < Self::LEN || bytes[0] != Self::MAGIC[0] || bytes[1] != Self::MAGIC[1] {
            return None;
        }
        Some(Self {
            major: bytes[2],
            minor: bytes[3],
            max_packet_size: u16::from_be_bytes([bytes[4], bytes[5]]),
            max_transaction_size: u16::from_be_bytes([bytes[6], bytes[7]]),
        })
    }
}

/// Logical stream inside an AMA v1 RFCOMM connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmaStream {
    Control,
    Voice,
    Unknown(u8),
}

/// A framed AMA transport packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AmaPacket {
    VersionExchange(VersionExchange),
    Data {
        stream: AmaStream,
        payload: Vec<u8>,
    },
}

/// Encode a control-stream protobuf payload into an AMA v1 transport frame.
pub fn encode_control_packet(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 4);
    out.push(0x10);
    if payload.len() <= 0xFF {
        out.push(0x00);
        out.push(payload.len() as u8);
    } else {
        out.push(0x01);
        let len = (payload.len() as u16).to_be_bytes();
        out.push(len[0]);
        out.push(len[1]);
    }
    out.extend_from_slice(payload);
    out
}

/// Stateful incremental decoder for raw bytes read from an AMA RFCOMM socket.
#[derive(Debug, Default)]
pub struct PacketDecoder {
    buf: Vec<u8>,
    got_version: bool,
}

impl PacketDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, bytes: &[u8]) -> Vec<AmaPacket> {
        self.buf.extend_from_slice(bytes);
        let mut packets = Vec::new();

        loop {
            if self.buf.is_empty() {
                break;
            }

            // Detect 20-byte Version Exchange packet (`FE 03 ...`).
            if !self.got_version && self.buf.len() >= 2 && self.buf[0] == 0xFE && self.buf[1] == 0x03
            {
                if self.buf.len() < VersionExchange::LEN {
                    break;
                }
                if let Some(vx) = VersionExchange::decode(&self.buf[..VersionExchange::LEN]) {
                    self.buf.drain(..VersionExchange::LEN);
                    self.got_version = true;
                    packets.push(AmaPacket::VersionExchange(vx));
                    continue;
                }
            }

            if self.buf.len() < 3 {
                break;
            }

            let b0 = self.buf[0];
            let b1 = self.buf[1];
            let use_16bit_len = (b1 & 0x01) != 0;
            let hdr_len = if use_16bit_len { 4 } else { 3 };
            if self.buf.len() < hdr_len {
                break;
            }

            let pay_len = if use_16bit_len {
                u16::from_be_bytes([self.buf[2], self.buf[3]]) as usize
            } else {
                self.buf[2] as usize
            };

            if self.buf.len() < hdr_len + pay_len {
                break;
            }

            let payload = self.buf[hdr_len..hdr_len + pay_len].to_vec();
            self.buf.drain(..hdr_len + pay_len);

            // Sony/Airoha headsets put stream_id=1 (Voice) in high nibble of b1 (0x80);
            // some implementations put stream_id=1 in low nibble of b0 (0x11).
            let stream = if (b1 & 0xF0) == 0x80 || (b0 & 0x0F) == 0x01 {
                AmaStream::Voice
            } else if (b1 & 0xF0) == 0x00 && (b0 & 0x0F) == 0x00 {
                AmaStream::Control
            } else {
                AmaStream::Unknown(b1)
            };

            packets.push(AmaPacket::Data { stream, payload });
        }

        packets
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_version_and_packets() {
        let mut dec = PacketDecoder::new();
        let vx = VersionExchange::new(243, 243).encode();
        let ctrl = encode_control_packet(&[0x08, 0x14, 0xA2, 0x01, 0x00]);
        let mut voice = vec![0x10, 0x80, 0x04, 0xB8, 0x01, 0x02, 0x03];

        let mut wire = Vec::new();
        wire.extend_from_slice(&vx);
        wire.extend_from_slice(&ctrl);
        wire.append(&mut voice);

        // Feed byte-by-byte to verify incremental reassembly.
        let mut out = Vec::new();
        for b in wire {
            out.extend(dec.push(&[b]));
        }

        assert_eq!(out.len(), 3);
        assert_eq!(
            out[0],
            AmaPacket::VersionExchange(VersionExchange::new(243, 243))
        );
        assert_eq!(
            out[1],
            AmaPacket::Data {
                stream: AmaStream::Control,
                payload: vec![0x08, 0x14, 0xA2, 0x01, 0x00],
            }
        );
        assert_eq!(
            out[2],
            AmaPacket::Data {
                stream: AmaStream::Voice,
                payload: vec![0xB8, 0x01, 0x02, 0x03],
            }
        );
    }
}
