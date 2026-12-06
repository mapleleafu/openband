use super::VirtualMicSink;
use std::ffi::c_int;

extern "C" {
    fn ob_macos_find_virtual_mic() -> u32;
    fn ob_macos_mic_push_audio(dev_id: u32, samples: *const f32, count: usize) -> c_int;
    fn ob_macos_mic_clear(dev_id: u32) -> c_int;
    fn ob_macos_mic_client_count(dev_id: u32) -> c_int;
    fn ob_macos_get_default_input() -> u32;
    fn ob_macos_set_default_input(dev_id: u32) -> c_int;
}

pub struct MacHalSink {
    dev_id: u32,
    previous_default_input: Option<u32>,
}

impl MacHalSink {
    pub fn open() -> Result<Self, String> {
        let dev_id = unsafe { ob_macos_find_virtual_mic() };
        if dev_id == 0 {
            return Err(
                "OpenBand Stereo Mic driver not found. Run `bash scripts/install-macos.sh` first."
                    .into(),
            );
        }
        Ok(Self {
            dev_id,
            previous_default_input: None,
        })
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

    fn select_as_default_input(&mut self) -> Result<(), String> {
        let cur = unsafe { ob_macos_get_default_input() };
        if cur != 0 && cur != self.dev_id && self.previous_default_input.is_none() {
            self.previous_default_input = Some(cur);
        }
        if cur != self.dev_id {
            let res = unsafe { ob_macos_set_default_input(self.dev_id) };
            if res != 0 {
                return Err(format!("Failed to set default input device ({res})"));
            }
        }
        Ok(())
    }

    fn restore_default_input(&mut self) {
        if let Some(prev) = self.previous_default_input.take() {
            let cur = unsafe { ob_macos_get_default_input() };
            if cur == self.dev_id && prev != 0 {
                let _ = unsafe { ob_macos_set_default_input(prev) };
            }
        }
    }
}
