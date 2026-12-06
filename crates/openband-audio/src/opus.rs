//! Dynamic FFI loader for libopus (macOS, Linux, Windows) with zero external crate dependencies.

use std::ffi::{c_char, c_int, c_void, CString};

type OpusCreateFn = unsafe extern "C" fn(fs: i32, channels: c_int, error: *mut c_int) -> *mut c_void;
type OpusDecodeFn = unsafe extern "C" fn(
    st: *mut c_void,
    data: *const u8,
    len: i32,
    pcm: *mut i16,
    frame_size: c_int,
    decode_fec: c_int,
) -> c_int;
type OpusDestroyFn = unsafe extern "C" fn(st: *mut c_void);

#[cfg(unix)]
extern "C" {
    fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
}

#[cfg(windows)]
extern "system" {
    fn LoadLibraryA(lpLibFileName: *const c_char) -> *mut c_void;
    fn GetProcAddress(hModule: *mut c_void, lpProcName: *const c_char) -> *mut c_void;
    fn FreeLibrary(hLibModule: *mut c_void) -> c_int;
}

#[cfg(unix)]
const RTLD_NOW: c_int = 2;

fn load_library(candidates: &[&str]) -> Result<*mut c_void, String> {
    for &name in candidates {
        let Ok(cname) = CString::new(name) else {
            continue;
        };
        #[cfg(unix)]
        let handle = unsafe { dlopen(cname.as_ptr(), RTLD_NOW) };
        #[cfg(windows)]
        let handle = unsafe { LoadLibraryA(cname.as_ptr()) };

        if !handle.is_null() {
            return Ok(handle);
        }
    }
    Err(format!(
        "Could not load libopus (tried: {}). Install opus (e.g. `brew install opus`, `apt install libopus0`, or place `opus.dll` next to the binary).",
        candidates.join(", ")
    ))
}

unsafe fn load_sym<T>(handle: *mut c_void, name: &str) -> Result<T, String> {
    let cname = CString::new(name).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    let ptr = dlsym(handle, cname.as_ptr());
    #[cfg(windows)]
    let ptr = GetProcAddress(handle, cname.as_ptr());

    if ptr.is_null() {
        return Err(format!("Missing symbol `{name}` in libopus"));
    }
    Ok(std::mem::transmute_copy(&ptr))
}

pub struct OpusDecoder {
    lib_handle: *mut c_void,
    decoder: *mut c_void,
    decode_fn: OpusDecodeFn,
    destroy_fn: OpusDestroyFn,
    sample_rate: u32,
}

// SAFETY: `OpusDecoder` owns its opaque libopus instance and is only accessed via `&mut self`.
unsafe impl Send for OpusDecoder {}

impl OpusDecoder {
    pub fn new(sample_rate: u32, channels: u8) -> Result<Self, String> {
        #[cfg(target_os = "macos")]
        let candidates = [
            "@executable_path/../Frameworks/libopus.0.dylib",
            "/opt/homebrew/lib/libopus.0.dylib",
            "/opt/homebrew/lib/libopus.dylib",
            "/usr/local/lib/libopus.0.dylib",
            "/usr/local/lib/libopus.dylib",
            "libopus.0.dylib",
            "libopus.dylib",
        ];
        #[cfg(target_os = "linux")]
        let candidates = ["libopus.so.0", "libopus.so"];
        #[cfg(target_os = "windows")]
        let candidates = ["opus.dll", "libopus-0.dll", "libopus.dll"];

        let lib_handle = load_library(&candidates)?;
        unsafe {
            let create_fn: OpusCreateFn = load_sym(lib_handle, "opus_decoder_create")?;
            let decode_fn: OpusDecodeFn = load_sym(lib_handle, "opus_decode")?;
            let destroy_fn: OpusDestroyFn = load_sym(lib_handle, "opus_decoder_destroy")?;

            let mut err: c_int = 0;
            let decoder = create_fn(sample_rate as i32, channels as c_int, &mut err);
            if decoder.is_null() || err != 0 {
                #[cfg(unix)]
                dlclose(lib_handle);
                #[cfg(windows)]
                FreeLibrary(lib_handle);
                return Err(format!("opus_decoder_create failed with code {err}"));
            }

            Ok(Self {
                lib_handle,
                decoder,
                decode_fn,
                destroy_fn,
                sample_rate,
            })
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Decode a single Opus frame into `out_pcm` (must hold at least 960 samples for 16 kHz / 60 ms).
    pub fn decode_frame(&mut self, packet: &[u8], out_pcm: &mut [i16]) -> Result<usize, String> {
        let n = unsafe {
            (self.decode_fn)(
                self.decoder,
                packet.as_ptr(),
                packet.len() as i32,
                out_pcm.as_mut_ptr(),
                out_pcm.len() as c_int,
                0,
            )
        };
        if n < 0 {
            Err(format!("opus_decode error {n}"))
        } else {
            Ok(n as usize)
        }
    }
}

impl Drop for OpusDecoder {
    fn drop(&mut self) {
        unsafe {
            (self.destroy_fn)(self.decoder);
            #[cfg(unix)]
            dlclose(self.lib_handle);
            #[cfg(windows)]
            FreeLibrary(self.lib_handle);
        }
    }
}
