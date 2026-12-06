//! High-level AMA session state machine (transport-agnostic).

use crate::framing::{encode_control_packet, AmaPacket, AmaStream, PacketDecoder, VersionExchange};
use crate::proto::{
    build_ack, build_empty_command, build_error_code_command, build_notify_speech_state,
    build_provide_speech, build_stop_speech, decode_envelope, AudioFormat, Command, DeviceConfig,
    DeviceInfo, ErrorCode,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    AwaitingVersion,
    Handshaking,
    Configuring,
    Ready,
    StartingSpeech,
    Streaming,
}

/// Output actions emitted by `AmaSession` for the host transport/audio pipeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AmaAction {
    /// Raw bytes to write to the RFCOMM channel.
    SendBytes(Vec<u8>),
    /// Device metadata received.
    DeviceIdentified(DeviceInfo),
    /// Session finished handshake and is ready to open mic stream.
    Ready,
    /// Speech streaming started with the negotiated audio format.
    SpeechStarted {
        format: AudioFormat,
        dialog_id: u32,
    },
    /// Raw voice audio payload (Opus frames / mSBC / PCM depending on `AudioFormat`).
    VoiceData(Vec<u8>),
    /// Speech stream stopped or failed.
    SpeechStopped(Option<ErrorCode>),
}

pub struct AmaSession {
    decoder: PacketDecoder,
    state: SessionState,
    auto_override_assistant: bool,
    next_host_dialog_id: u32,
    active_dialog_id: Option<u32>,
    audio_format: AudioFormat,
    device_info: Option<DeviceInfo>,
    want_streaming: bool,
}

impl AmaSession {
    pub fn new(auto_override_assistant: bool) -> Self {
        Self {
            decoder: PacketDecoder::new(),
            state: SessionState::AwaitingVersion,
            auto_override_assistant,
            next_host_dialog_id: 0x8000_0000,
            active_dialog_id: None,
            audio_format: AudioFormat::Opus16kHz32kbpsCbr20ms,
            device_info: None,
            want_streaming: false,
        }
    }

    pub fn state(&self) -> SessionState {
        self.state
    }

    pub fn audio_format(&self) -> AudioFormat {
        self.audio_format
    }

    pub fn device_info(&self) -> Option<&DeviceInfo> {
        self.device_info.as_ref()
    }

    /// Initiate the AMA v1 handshake right after RFCOMM connects.
    pub fn start_handshake(&mut self) -> Vec<AmaAction> {
        let vx = VersionExchange::new(243, 243).encode().to_vec();
        vec![AmaAction::SendBytes(vx)]
    }

    /// Request the headset to start streaming microphone audio.
    pub fn start_speech(&mut self) -> Vec<AmaAction> {
        self.want_streaming = true;
        if self.state != SessionState::Ready {
            return Vec::new();
        }
        self.send_provide_speech()
    }

    /// Request the headset to stop streaming microphone audio.
    pub fn stop_speech(&mut self) -> Vec<AmaAction> {
        self.want_streaming = false;
        let Some(did) = self.active_dialog_id.take() else {
            if self.state == SessionState::StartingSpeech || self.state == SessionState::Streaming {
                self.state = SessionState::Ready;
            }
            return Vec::new();
        };
        self.state = SessionState::Ready;
        let pkt = encode_control_packet(&build_stop_speech(did));
        vec![AmaAction::SendBytes(pkt), AmaAction::SpeechStopped(None)]
    }

    fn send_provide_speech(&mut self) -> Vec<AmaAction> {
        let did = self.next_host_dialog_id;
        self.next_host_dialog_id = self.next_host_dialog_id.wrapping_add(1).max(0x8000_0000);
        self.active_dialog_id = Some(did);
        self.state = SessionState::StartingSpeech;
        let pkt = encode_control_packet(&build_provide_speech(did));
        vec![AmaAction::SendBytes(pkt)]
    }

    /// Feed raw bytes received from the RFCOMM channel and get resulting actions.
    pub fn on_bytes(&mut self, bytes: &[u8]) -> Vec<AmaAction> {
        let mut actions = Vec::new();
        for pkt in self.decoder.push(bytes) {
            match pkt {
                AmaPacket::VersionExchange(_vx) => {
                    if self.state == SessionState::AwaitingVersion {
                        self.state = SessionState::Handshaking;
                        let info_req =
                            encode_control_packet(&build_empty_command(Command::GetDeviceInformation));
                        actions.push(AmaAction::SendBytes(info_req));
                    }
                }
                AmaPacket::Data {
                    stream: AmaStream::Voice,
                    payload,
                } => {
                    if self.state == SessionState::StartingSpeech {
                        self.state = SessionState::Streaming;
                    }
                    actions.push(AmaAction::VoiceData(payload));
                }
                AmaPacket::Data {
                    stream: AmaStream::Control,
                    payload,
                } => {
                    let env = decode_envelope(&payload);
                    if !env.is_response {
                        // Acknowledge all device-initiated notifications/commands.
                        actions.push(AmaAction::SendBytes(encode_control_packet(&build_ack(
                            env.command,
                        ))));
                        continue;
                    }

                    match env.command {
                        Command::GetDeviceInformation => {
                            if let Some(info) = env.device_info {
                                self.device_info = Some(info.clone());
                                actions.push(AmaAction::DeviceIdentified(info));
                            }
                            let cfg_req = encode_control_packet(&build_empty_command(
                                Command::GetDeviceConfiguration,
                            ));
                            actions.push(AmaAction::SendBytes(cfg_req));
                        }
                        Command::GetDeviceConfiguration => {
                            let cfg = env.device_config.unwrap_or(DeviceConfig::default());
                            if (cfg.needs_setup || cfg.needs_assistant_override)
                                && self.auto_override_assistant
                                && self.state != SessionState::Configuring
                            {
                                self.state = SessionState::Configuring;
                                actions.push(AmaAction::SendBytes(encode_control_packet(
                                    &build_empty_command(Command::StartSetup),
                                )));
                                if cfg.needs_assistant_override {
                                    actions.push(AmaAction::SendBytes(encode_control_packet(
                                        &build_error_code_command(Command::OverrideAssistant, 0),
                                    )));
                                }
                                actions.push(AmaAction::SendBytes(encode_control_packet(
                                    &build_error_code_command(Command::CompleteSetup, 0),
                                )));
                            } else {
                                self.state = SessionState::Ready;
                                actions.push(AmaAction::Ready);
                                if self.want_streaming {
                                    actions.extend(self.send_provide_speech());
                                }
                            }
                        }
                        Command::CompleteSetup => {
                            self.state = SessionState::Ready;
                            actions.push(AmaAction::Ready);
                            if self.want_streaming {
                                actions.extend(self.send_provide_speech());
                            }
                        }
                        Command::ProvideSpeech => {
                            if env.error_code == ErrorCode::Success {
                                if let Some(sp) = env.speech_provider {
                                    self.audio_format = sp.audio_format;
                                    self.active_dialog_id = Some(sp.dialog_id);
                                    self.state = SessionState::Streaming;
                                    // Transition AMA speech state to SPEAKING (3) so the headset
                                    // unmutes A2DP stereo playback while keeping the Opus mic stream open.
                                    actions.push(AmaAction::SendBytes(encode_control_packet(
                                        &build_notify_speech_state(3),
                                    )));
                                    actions.push(AmaAction::SpeechStarted {
                                        format: sp.audio_format,
                                        dialog_id: sp.dialog_id,
                                    });
                                }
                            } else {
                                self.active_dialog_id = None;
                                self.state = SessionState::Ready;
                                actions.push(AmaAction::SpeechStopped(Some(env.error_code)));
                            }
                        }
                        _ => {}
                    }
                }
                AmaPacket::Data { .. } => {}
            }
        }
        actions
    }
}
