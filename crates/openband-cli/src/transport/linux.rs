//! Linux BlueZ RFCOMM transport (`AF_BLUETOOTH` / `BTPROTO_RFCOMM`).

use super::{AmaDevice, RfcommTransport};
use openband_ama::AMA_SDP_UUID_STR;
use std::ffi::c_int;
use std::os::unix::io::RawFd;
use std::process::Command;

const AF_BLUETOOTH: c_int = 31;
const SOCK_STREAM: c_int = 1;
const BTPROTO_RFCOMM: c_int = 3;
const SOL_SOCKET: c_int = 1;
const SO_RCVTIMEO: c_int = 20;

#[repr(C)]
struct SockAddrRc {
    rc_family: u16,
    rc_bdaddr: [u8; 6],
    rc_channel: u8,
}

#[repr(C)]
struct TimeVal {
    tv_sec: i64,
    tv_usec: i64,
}

extern "C" {
    fn socket(domain: c_int, ty: c_int, protocol: c_int) -> c_int;
    fn connect(fd: c_int, addr: *const SockAddrRc, len: u32) -> c_int;
    fn setsockopt(fd: c_int, level: c_int, optname: c_int, optval: *const std::ffi::c_void, optlen: u32) -> c_int;
    fn send(fd: c_int, buf: *const u8, len: usize, flags: c_int) -> isize;
    fn recv(fd: c_int, buf: *mut u8, len: usize, flags: c_int) -> isize;
    fn close(fd: c_int) -> c_int;
}

fn parse_bdaddr(addr: &str) -> Result<[u8; 6], String> {
    let parts: Vec<&str> = addr.split(|c| c == ':' || c == '-').collect();
    if parts.len() != 6 {
        return Err(format!("Invalid Bluetooth address: {addr}"));
    }
    let mut out = [0u8; 6];
    // BlueZ stores bdaddr_t in reverse byte order.
    for (i, part) in parts.iter().enumerate() {
        out[5 - i] = u8::from_str_radix(part, 16)
            .map_err(|_| format!("Invalid hex byte in address: {addr}"))?;
    }
    Ok(out)
}

/// Discover connected Bluetooth devices advertising the AMA SDP UUID via `bluetoothctl` + `sdptool`.
pub fn scan_ama_devices() -> Result<Vec<AmaDevice>, String> {
    let output = Command::new("bluetoothctl")
        .args(["devices", "Connected"])
        .output()
        .map_err(|e| format!("Failed to run `bluetoothctl`: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut found = Vec::new();

    for line in stdout.lines() {
        // Format: "Device AA:BB:CC:DD:EE:FF WH-1000XM5"
        let mut parts = line.splitn(3, ' ');
        if parts.next() != Some("Device") {
            continue;
        }
        let Some(addr) = parts.next() else { continue };
        let name = parts.next().unwrap_or(addr).to_string();

        if let Some(ch) = query_ama_rfcomm_channel(addr) {
            found.push(AmaDevice {
                name,
                address: addr.to_string(),
                rfcomm_channel: ch,
            });
        }
    }
    Ok(found)
}

fn query_ama_rfcomm_channel(addr: &str) -> Option<u8> {
    let output = Command::new("sdptool")
        .args(["browse", addr])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let needle = AMA_SDP_UUID_STR.to_lowercase();
    let mut in_ama_block = false;
    for line in text.lines() {
        let lower = line.to_lowercase();
        if lower.contains("service name:") || lower.contains("service rec handle:") {
            in_ama_block = false;
        }
        if lower.contains(&needle) {
            in_ama_block = true;
        }
        if in_ama_block && lower.contains("channel:") {
            if let Some(val) = lower.split("channel:").nth(1) {
                if let Ok(ch) = val.trim().parse::<u8>() {
                    return Some(ch);
                }
            }
        }
    }
    None
}

pub struct LinuxRfcomm {
    fd: RawFd,
    closed: bool,
}

impl LinuxRfcomm {
    pub fn open(address: &str, channel_id: u8) -> Result<Self, String> {
        let bdaddr = parse_bdaddr(address)?;
        let fd = unsafe { socket(AF_BLUETOOTH, SOCK_STREAM, BTPROTO_RFCOMM) };
        if fd < 0 {
            return Err("Failed to create AF_BLUETOOTH RFCOMM socket".into());
        }

        let sa = SockAddrRc {
            rc_family: AF_BLUETOOTH as u16,
            rc_bdaddr: bdaddr,
            rc_channel: channel_id,
        };
        let res = unsafe { connect(fd, &sa, std::mem::size_of::<SockAddrRc>() as u32) };
        if res < 0 {
            unsafe { close(fd) };
            return Err(format!(
                "RFCOMM connect to {address} channel {channel_id} failed"
            ));
        }

        Ok(Self { fd, closed: false })
    }
}

impl RfcommTransport for LinuxRfcomm {
    fn write(&mut self, data: &[u8]) -> Result<(), String> {
        let n = unsafe { send(self.fd, data.as_ptr(), data.len(), 0) };
        if n < 0 {
            self.closed = true;
            Err("RFCOMM send failed".into())
        } else {
            Ok(())
        }
    }

    fn poll_read(&mut self, timeout_ms: u64) -> Result<Vec<u8>, String> {
        let tv = TimeVal {
            tv_sec: (timeout_ms / 1000) as i64,
            tv_usec: ((timeout_ms % 1000) * 1000) as i64,
        };
        unsafe {
            setsockopt(
                self.fd,
                SOL_SOCKET,
                SO_RCVTIMEO,
                (&tv as *const TimeVal) as *const std::ffi::c_void,
                std::mem::size_of::<TimeVal>() as u32,
            );
        }
        let mut buf = [0u8; 2048];
        let n = unsafe { recv(self.fd, buf.as_mut_ptr(), buf.len(), 0) };
        if n == 0 {
            self.closed = true;
            Ok(Vec::new())
        } else if n < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::WouldBlock
                || err.kind() == std::io::ErrorKind::TimedOut
            {
                Ok(Vec::new())
            } else {
                self.closed = true;
                Err(format!("RFCOMM recv error: {err}"))
            }
        } else {
            Ok(buf[..n as usize].to_vec())
        }
    }

    fn is_closed(&self) -> bool {
        self.closed
    }
}

impl Drop for LinuxRfcomm {
    fn drop(&mut self) {
        unsafe {
            close(self.fd);
        }
    }
}
