use super::{AmaDevice, RfcommTransport};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

#[repr(C)]
struct ObBtDevice {
    name: [c_char; 128],
    address: [c_char; 32],
    rfcomm_channel: u8,
}

type ObDataCallback = extern "C" fn(ctx: *mut c_void, data: *const u8, len: usize);
type ObClosedCallback = extern "C" fn(ctx: *mut c_void);

extern "C" {
    fn ob_macos_scan_ama_devices(out_list: *mut ObBtDevice, max_count: c_int) -> c_int;
    fn ob_macos_rfcomm_open(
        address: *const c_char,
        channel_id: u8,
        on_data: ObDataCallback,
        on_closed: ObClosedCallback,
        ctx: *mut c_void,
    ) -> *mut c_void;
    fn ob_macos_rfcomm_write(handle: *mut c_void, data: *const u8, len: usize) -> c_int;
    fn ob_macos_rfcomm_pump(seconds: f64);
    fn ob_macos_rfcomm_close(handle: *mut c_void);
}

pub fn scan_ama_devices() -> Result<Vec<AmaDevice>, String> {
    let mut raw: Vec<ObBtDevice> = (0..16)
        .map(|_| ObBtDevice {
            name: [0; 128],
            address: [0; 32],
            rfcomm_channel: 0,
        })
        .collect();
    let count = unsafe { ob_macos_scan_ama_devices(raw.as_mut_ptr(), raw.len() as c_int) };
    let mut out = Vec::new();
    for item in raw.into_iter().take(count.max(0) as usize) {
        let name = unsafe { CStr::from_ptr(item.name.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        let address = unsafe { CStr::from_ptr(item.address.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        out.push(AmaDevice {
            name,
            address,
            rfcomm_channel: item.rfcomm_channel,
        });
    }
    Ok(out)
}

struct SharedState {
    rx_queue: Mutex<Vec<u8>>,
    closed: AtomicBool,
}

extern "C" fn on_rfcomm_data(ctx: *mut c_void, data: *const u8, len: usize) {
    if ctx.is_null() || data.is_null() || len == 0 {
        return;
    }
    let state = unsafe { &*(ctx as *const SharedState) };
    let slice = unsafe { std::slice::from_raw_parts(data, len) };
    if let Ok(mut q) = state.rx_queue.lock() {
        q.extend_from_slice(slice);
    }
}

extern "C" fn on_rfcomm_closed(ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    let state = unsafe { &*(ctx as *const SharedState) };
    state.closed.store(true, Ordering::SeqCst);
}

pub struct MacRfcomm {
    handle: *mut c_void,
    state: Box<SharedState>,
}

impl MacRfcomm {
    pub fn open(address: &str, channel_id: u8) -> Result<Self, String> {
        let c_addr = CString::new(address).map_err(|e| e.to_string())?;
        let mut state = Box::new(SharedState {
            rx_queue: Mutex::new(Vec::new()),
            closed: AtomicBool::new(false),
        });
        let ctx = (&mut *state as *mut SharedState) as *mut c_void;
        let handle = unsafe {
            ob_macos_rfcomm_open(
                c_addr.as_ptr(),
                channel_id,
                on_rfcomm_data,
                on_rfcomm_closed,
                ctx,
            )
        };
        if handle.is_null() {
            return Err(format!(
                "Failed to open RFCOMM channel {channel_id} on {address}"
            ));
        }
        Ok(Self { handle, state })
    }
}

impl RfcommTransport for MacRfcomm {
    fn write(&mut self, data: &[u8]) -> Result<(), String> {
        let res = unsafe { ob_macos_rfcomm_write(self.handle, data.as_ptr(), data.len()) };
        if res == 0 {
            Ok(())
        } else {
            Err(format!("IOBluetooth writeSync failed ({res})"))
        }
    }

    fn poll_read(&mut self, timeout_ms: u64) -> Result<Vec<u8>, String> {
        unsafe { ob_macos_rfcomm_pump((timeout_ms as f64) / 1000.0) };
        let mut q = self
            .state
            .rx_queue
            .lock()
            .map_err(|_| "rx mutex poisoned".to_string())?;
        Ok(std::mem::take(&mut *q))
    }

    fn is_closed(&self) -> bool {
        self.state.closed.load(Ordering::SeqCst)
    }
}

impl Drop for MacRfcomm {
    fn drop(&mut self) {
        unsafe {
            ob_macos_rfcomm_close(self.handle);
        }
    }
}
