#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "windows")]
pub mod windows;

#[derive(Debug, Clone)]
pub struct AmaDevice {
    pub name: String,
    pub address: String,
    pub rfcomm_channel: u8,
}

pub trait RfcommTransport {
    fn write(&mut self, data: &[u8]) -> Result<(), String>;
    /// Poll / pump for incoming bytes for up to `timeout_ms`, returning received bytes.
    fn poll_read(&mut self, timeout_ms: u64) -> Result<Vec<u8>, String>;
    fn is_closed(&self) -> bool;
}

pub fn scan_ama_devices() -> Result<Vec<AmaDevice>, String> {
    #[cfg(target_os = "macos")]
    return macos::scan_ama_devices();

    #[cfg(target_os = "linux")]
    return linux::scan_ama_devices();

    #[cfg(target_os = "windows")]
    return windows::scan_ama_devices();

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    Err("Unsupported operating system".into())
}

pub fn connect(device: &AmaDevice) -> Result<Box<dyn RfcommTransport>, String> {
    #[cfg(target_os = "macos")]
    return Ok(Box::new(macos::MacRfcomm::open(&device.address, device.rfcomm_channel)?));

    #[cfg(target_os = "linux")]
    return Ok(Box::new(linux::LinuxRfcomm::open(&device.address, device.rfcomm_channel)?));

    #[cfg(target_os = "windows")]
    return Ok(Box::new(windows::WindowsRfcomm::open(&device.address, device.rfcomm_channel)?));

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    Err("Unsupported operating system".into())
}
