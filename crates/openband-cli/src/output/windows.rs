//! Windows virtual microphone sink targeting VB-Cable ("CABLE Input") via WinMM `waveOut`.
//!
//! Install VB-Cable (free) and select "CABLE Output (VB-Audio Virtual Cable)" as your mic
//! in Discord / Zoom / Teams / Windows Settings.

use super::VirtualMicSink;
use std::ffi::c_void;

#[repr(C)]
struct WaveFormatEx {
    w_format_tag: u16,
    n_channels: u16,
    n_samples_per_sec: u32,
    n_avg_bytes_per_sec: u32,
    n_block_align: u16,
    w_bits_per_sample: u16,
    cb_size: u16,
}

#[repr(C)]
struct WaveOutCapsA {
    w_mid: u16,
    w_pid: u16,
    v_driver_version: u32,
    sz_pname: [u8; 32],
    dw_formats: u32,
    w_channels: u16,
    w_reserved1: u16,
    dw_support: u32,
}

#[repr(C)]
struct WaveHdr {
    lp_data: *mut u8,
    dw_buffer_length: u32,
    dw_bytes_recorded: u32,
    dw_user: usize,
    dw_flags: u32,
    dw_loops: u32,
    lp_next: *mut WaveHdr,
    reserved: usize,
}

const WHDR_DONE: u32 = 0x00000001;
const WAVE_FORMAT_PCM: u16 = 1;

#[link(name = "winmm")]
extern "system" {
    fn waveOutGetNumDevs() -> u32;
    fn waveOutGetDevCapsA(u_device_id: usize, pwoc: *mut WaveOutCapsA, cbwoc: u32) -> u32;
    fn waveOutOpen(
        phwo: *mut *mut c_void,
        u_device_id: u32,
        pwfx: *const WaveFormatEx,
        dw_callback: usize,
        dw_instance: usize,
        fdw_open: u32,
    ) -> u32;
    fn waveOutPrepareHeader(hwo: *mut c_void, pwh: *mut WaveHdr, cbwh: u32) -> u32;
    fn waveOutUnprepareHeader(hwo: *mut c_void, pwh: *mut WaveHdr, cbwh: u32) -> u32;
    fn waveOutWrite(hwo: *mut c_void, pwh: *mut WaveHdr, cbwh: u32) -> u32;
    fn waveOutReset(hwo: *mut c_void) -> u32;
    fn waveOutClose(hwo: *mut c_void) -> u32;
}

struct QueuedBuffer {
    hdr: Box<WaveHdr>,
    _data: Vec<u8>,
}

pub struct WindowsVbCableSink {
    handle: *mut c_void,
    pending: Vec<QueuedBuffer>,
}

impl WindowsVbCableSink {
    pub fn open() -> Result<Self, String> {
        let count = unsafe { waveOutGetNumDevs() };
        let mut target_id = None;
        for id in 0..count {
            let mut caps = unsafe { std::mem::zeroed::<WaveOutCapsA>() };
            if unsafe {
                waveOutGetDevCapsA(id as usize, &mut caps, std::mem::size_of::<WaveOutCapsA>() as u32)
            } == 0
            {
                let end = caps.sz_pname.iter().position(|&b| b == 0).unwrap_or(32);
                let name = String::from_utf8_lossy(&caps.sz_pname[..end]);
                if name.to_lowercase().contains("cable input") {
                    target_id = Some(id);
                    break;
                }
            }
        }

        let dev_id = target_id.ok_or_else(|| {
            "VB-Cable ('CABLE Input') not found. Install VB-Cable (https://vb-audio.com/Cable/) and restart OpenBand.".to_string()
        })?;

        let fmt = WaveFormatEx {
            w_format_tag: WAVE_FORMAT_PCM,
            n_channels: 1,
            n_samples_per_sec: 48000,
            n_avg_bytes_per_sec: 48000 * 2,
            n_block_align: 2,
            w_bits_per_sample: 16,
            cb_size: 0,
        };

        let mut handle: *mut c_void = std::ptr::null_mut();
        let res = unsafe { waveOutOpen(&mut handle, dev_id, &fmt, 0, 0, 0) };
        if res != 0 || handle.is_null() {
            return Err(format!("waveOutOpen failed with code {res}"));
        }

        Ok(Self {
            handle,
            pending: Vec::new(),
        })
    }

    fn reap_done(&mut self) {
        let handle = self.handle;
        self.pending.retain_mut(|qb| {
            if (qb.hdr.dw_flags & WHDR_DONE) != 0 {
                unsafe {
                    waveOutUnprepareHeader(
                        handle,
                        &mut *qb.hdr,
                        std::mem::size_of::<WaveHdr>() as u32,
                    );
                }
                false
            } else {
                true
            }
        });
    }
}

impl VirtualMicSink for WindowsVbCableSink {
    fn push_f32_48k(&mut self, samples: &[f32]) -> Result<(), String> {
        self.reap_done();
        let mut data = Vec::with_capacity(samples.len() * 2);
        for &s in samples {
            let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
            data.extend_from_slice(&v.to_le_bytes());
        }

        let mut hdr = Box::new(WaveHdr {
            lp_data: data.as_mut_ptr(),
            dw_buffer_length: data.len() as u32,
            dw_bytes_recorded: 0,
            dw_user: 0,
            dw_flags: 0,
            dw_loops: 0,
            lp_next: std::ptr::null_mut(),
            reserved: 0,
        });

        let hdr_sz = std::mem::size_of::<WaveHdr>() as u32;
        unsafe {
            let r1 = waveOutPrepareHeader(self.handle, &mut *hdr, hdr_sz);
            if r1 != 0 {
                return Err(format!("waveOutPrepareHeader failed ({r1})"));
            }
            let r2 = waveOutWrite(self.handle, &mut *hdr, hdr_sz);
            if r2 != 0 {
                waveOutUnprepareHeader(self.handle, &mut *hdr, hdr_sz);
                return Err(format!("waveOutWrite failed ({r2})"));
            }
        }
        self.pending.push(QueuedBuffer { hdr, _data: data });
        Ok(())
    }

    fn clear(&mut self) {
        unsafe {
            waveOutReset(self.handle);
        }
        self.reap_done();
    }

    fn has_active_clients(&self) -> Option<bool> {
        None
    }
}

impl Drop for WindowsVbCableSink {
    fn drop(&mut self) {
        unsafe {
            waveOutReset(self.handle);
        }
        self.reap_done();
        unsafe {
            waveOutClose(self.handle);
        }
    }
}
