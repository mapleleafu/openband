use super::VirtualMicSink;
use std::ffi::c_int;

extern "C" {
    fn ob_macos_find_virtual_mic() -> u32;
    fn ob_macos_mic_push_audio(dev_id: u32, samples: *const f32, count: usize) -> c_int;
    fn ob_macos_mic_clear(dev_id: u32) -> c_int;
    fn ob_macos_mic_client_count(dev_id: u32) -> c_int;
}

pub struct MacHalSink {
    dev_id: u32,
}

impl MacHalSink {
    pub fn open() -> Result<Self, String> {
        let dev_id = unsafe { ob_macos_find_virtual_mic() };
        if dev_id == 0 {
            return Err(
                "OpenBand Stereo Mic driver not found. Run `./scripts/install-macos.sh` first."
                    .into(),
            );
        }
        Ok(Self { dev_id })
    }
}

impl VirtualMicSink for MacHalSink {
    fn push_f32_48k(&mut self, samples: &[f32]) -> Result<(), String> {
        let res = unsafe { ob_macos_mic_push_audio(self.dev_id, samples.as_ptr(), samples.len()) };
        if res == 0 {
            Ok(())
        } else {
            // Re-lookup device ID in case coreaudiod restarted.
            let new_id = unsafe { ob_macos_find_virtual_mic() };
            if new_id != 0 {
                self.dev_id = new_id;
                let retry =
                    unsafe { ob_macos_mic_push_audio(self.dev_id, samples.as_ptr(), samples.len()) };
                if retry == 0 {
                    return Ok(());
                }
            }
            Err(format!("CoreAudio push failed ({res})"))
        }
    }

    fn clear(&mut self) {
        unsafe {
            ob_macos_mic_clear(self.dev_id);
        }
    }

    fn has_active_clients(&self) -> Option<bool> {
        let count = unsafe { ob_macos_mic_client_count(self.dev_id) };
        Some(count > 0)
    }
}
