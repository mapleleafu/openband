#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "windows")]
pub mod windows;

pub trait VirtualMicSink {
    /// Push 48 kHz mono Float32 samples (`[-1.0, 1.0]`) into the virtual microphone.
    fn push_f32_48k(&mut self, samples: &[f32]) -> Result<(), String>;
    /// Flush any buffered samples when starting a fresh mic stream.
    fn clear(&mut self);
    /// Returns `Some(true)` / `Some(false)` if the OS sink can report whether an app is recording,
    /// or `None` if unknown (daemon falls back to Keep Warm mode).
    fn has_active_clients(&self) -> Option<bool>;
    /// Set this virtual mic as the OS default input device (saving the previous default if supported).
    fn select_as_default_input(&mut self) -> Result<(), String> {
        Ok(())
    }
    /// Restore the OS default input device saved before `select_as_default_input`.
    fn restore_default_input(&mut self) {}
}

pub fn open_sink() -> Result<Box<dyn VirtualMicSink>, String> {
    #[cfg(target_os = "macos")]
    return Ok(Box::new(macos::MacHalSink::open()?));

    #[cfg(target_os = "linux")]
    return Ok(Box::new(linux::LinuxVirtualMicSink::open()?));

    #[cfg(target_os = "windows")]
    return Ok(Box::new(windows::WindowsVbCableSink::open()?));

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    Err("Unsupported operating system".into())
}
