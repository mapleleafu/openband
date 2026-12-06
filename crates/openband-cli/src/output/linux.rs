//! Linux virtual microphone sink using PulseAudio / PipeWire-Pulse `module-pipe-source`.

use super::VirtualMicSink;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::process::Command;

const FIFO_PATH: &str = "/tmp/openband_mic.fifo";

pub struct LinuxVirtualMicSink {
    module_id: Option<String>,
    fifo: File,
}

impl LinuxVirtualMicSink {
    pub fn open() -> Result<Self, String> {
        let _ = std::fs::remove_file(FIFO_PATH);

        // Load a virtual microphone source via PipeWire-Pulse / PulseAudio (`pactl`).
        let out = Command::new("pactl")
            .args([
                "load-module",
                "module-pipe-source",
                "source_name=openband_stereo_mic",
                &format!("file={FIFO_PATH}"),
                "format=s16le",
                "rate=48000",
                "channels=1",
                "source_properties=device.description=\"OpenBand Stereo Mic\"",
            ])
            .output()
            .map_err(|e| format!("Failed to invoke `pactl`: {e} (install pulseaudio-utils or pipewire-pulse)"))?;

        if !out.status.success() {
            return Err(format!(
                "pactl load-module failed: {}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }

        let module_id = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let fifo = OpenOptions::new()
            .write(true)
            .open(FIFO_PATH)
            .map_err(|e| format!("Failed to open {FIFO_PATH}: {e}"))?;

        Ok(Self {
            module_id: if module_id.is_empty() { None } else { Some(module_id) },
            fifo,
        })
    }
}

impl VirtualMicSink for LinuxVirtualMicSink {
    fn push_f32_48k(&mut self, samples: &[f32]) -> Result<(), String> {
        let mut bytes = Vec::with_capacity(samples.len() * 2);
        for &s in samples {
            let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        self.fifo
            .write_all(&bytes)
            .map_err(|e| format!("FIFO write error: {e}"))
    }

    fn clear(&mut self) {}

    fn has_active_clients(&self) -> Option<bool> {
        None
    }
}

impl Drop for LinuxVirtualMicSink {
    fn drop(&mut self) {
        if let Some(id) = &self.module_id {
            let _ = Command::new("pactl").args(["unload-module", id]).status();
        }
        let _ = std::fs::remove_file(FIFO_PATH);
    }
}
