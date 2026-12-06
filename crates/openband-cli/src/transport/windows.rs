//! Windows WinSock2 Bluetooth RFCOMM transport (`AF_BTH` / `BTHPROTO_RFCOMM`).

use super::{AmaDevice, RfcommTransport};
use std::ffi::c_int;

const AF_BTH: c_int = 32;
const SOCK_STREAM: c_int = 1;
const BTHPROTO_RFCOMM: c_int = 3;
const SOL_SOCKET: c_int = 0xFFFF;
const SO_RCVTIMEO: c_int = 0x1006;

#[repr(C, packed)]
struct SockAddrBth {
    address_family: u16,
    bt_addr: u64,
    service_class_id: [u8; 16],
    port: u32,
}

#[repr(C)]
struct WsaData {
    _opaque: [u8; 512],
}

// AMA UUID 931c7e8a-540f-4686-b798-e8df0a2ad9f7 in Windows GUID (mixed-endian) layout.
const AMA_GUID_WINDOWS: [u8; 16] = [
    0x8a, 0x7e, 0x1c, 0x93, // Data1 (LE)
    0x0f, 0x54,             // Data2 (LE)
    0x86, 0x46,             // Data3 (LE)
    0xb7, 0x98, 0xe8, 0xdf, 0x0a, 0x2a, 0xd9, 0xf7,
];

#[link(name = "ws2_32")]
extern "system" {
    fn WSAStartup(version_requested: u16, wsa_data: *mut WsaData) -> c_int;
    fn socket(af: c_int, ty: c_int, protocol: c_int) -> usize;
    fn connect(s: usize, name: *const SockAddrBth, namelen: c_int) -> c_int;
    fn setsockopt(s: usize, level: c_int, optname: c_int, optval: *const u8, optlen: c_int) -> c_int;
    fn send(s: usize, buf: *const u8, len: c_int, flags: c_int) -> c_int;
    fn recv(s: usize, buf: *mut u8, len: c_int, flags: c_int) -> c_int;
    fn closesocket(s: usize) -> c_int;
    fn WSAGetLastError() -> c_int;
}

fn parse_bt_addr_u64(addr: &str) -> Result<u64, String> {
    let clean: String = addr.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if clean.len() != 12 {
        return Err(format!("Invalid Bluetooth address: {addr}"));
    }
    u64::from_str_radix(&clean, 16).map_err(|e| e.to_string())
}

/// Enumerate paired Bluetooth devices on Windows using PowerShell PnP query for AMA BTHENUM service.
pub fn scan_ama_devices() -> Result<Vec<AmaDevice>, String> {
    let ps = std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-Command",
            "Get-PnpDevice -Class Bluetooth | Where-Object { $_.InstanceId -match '931C7E8A-540F-4686-B798-E8DF0A2AD9F7' -and $_.Status -eq 'OK' } | ForEach-Object { $_.FriendlyName + '|' + $_.InstanceId }",
        ])
        .output()
        .map_err(|e| format!("PowerShell device scan failed: {e}"))?;

    let mut out = Vec::new();
    let stdout = String::from_utf8_lossy(&ps.stdout);
    for line in stdout.lines() {
        let mut parts = line.split('|');
        let name = parts.next().unwrap_or("AMA Headset").trim().to_string();
        let inst = parts.next().unwrap_or("");
        // Extract 12-hex MAC from BTHENUM instance ID (`&_<12HEX>_` or `DEV_<12HEX>`)
        if let Some(mac) = extract_mac_from_instance_id(inst) {
            out.push(AmaDevice {
                name,
                address: mac,
                rfcomm_channel: 0, // 0 tells WinSock2 AF_BTH to resolve port via service_class_id!
            });
        }
    }
    Ok(out)
}

fn extract_mac_from_instance_id(inst: &str) -> Option<String> {
    for token in inst.split(|c| c == '\\' || c == '&' || c == '_') {
        if token.len() == 12 && token.chars().all(|c| c.is_ascii_hexdigit()) {
            let formatted = format!(
                "{}:{}:{}:{}:{}:{}",
                &token[0..2],
                &token[2..4],
                &token[4..6],
                &token[6..8],
                &token[8..10],
                &token[10..12]
            );
            return Some(formatted);
        }
    }
    None
}

pub struct WindowsRfcomm {
    sock: usize,
    closed: bool,
}

impl WindowsRfcomm {
    pub fn open(address: &str, channel_id: u8) -> Result<Self, String> {
        let mut wsa = WsaData { _opaque: [0; 512] };
        unsafe { WSAStartup(0x0202, &mut wsa) };

        let bt_addr = parse_bt_addr_u64(address)?;
        let sock = unsafe { socket(AF_BTH, SOCK_STREAM, BTHPROTO_RFCOMM) };
        if sock == usize::MAX {
            return Err("WinSock2 AF_BTH socket() failed".into());
        }

        let sa = SockAddrBth {
            address_family: AF_BTH as u16,
            bt_addr,
            service_class_id: if channel_id == 0 {
                AMA_GUID_WINDOWS
            } else {
                [0u8; 16]
            },
            port: channel_id as u32,
        };
        let res = unsafe { connect(sock, &sa, std::mem::size_of::<SockAddrBth>() as c_int) };
        if res != 0 {
            let err = unsafe { WSAGetLastError() };
            unsafe { closesocket(sock) };
            return Err(format!("WinSock2 RFCOMM connect failed (WSA error {err})"));
        }
        Ok(Self {
            sock,
            closed: false,
        })
    }
}

impl RfcommTransport for WindowsRfcomm {
    fn write(&mut self, data: &[u8]) -> Result<(), String> {
        let n = unsafe { send(self.sock, data.as_ptr(), data.len() as c_int, 0) };
        if n < 0 {
            self.closed = true;
            Err("WinSock2 send failed".into())
        } else {
            Ok(())
        }
    }

    fn poll_read(&mut self, timeout_ms: u64) -> Result<Vec<u8>, String> {
        let timeout: u32 = timeout_ms as u32;
        unsafe {
            setsockopt(
                self.sock,
                SOL_SOCKET,
                SO_RCVTIMEO,
                (&timeout as *const u32) as *const u8,
                4,
            );
        }
        let mut buf = [0u8; 2048];
        let n = unsafe { recv(self.sock, buf.as_mut_ptr(), buf.len() as c_int, 0) };
        if n == 0 {
            self.closed = true;
            Ok(Vec::new())
        } else if n < 0 {
            let err = unsafe { WSAGetLastError() };
            if err == 10060 /* WSAETIMEDOUT */ {
                Ok(Vec::new())
            } else {
                self.closed = true;
                Err(format!("WinSock2 recv failed (WSA error {err})"))
            }
        } else {
            Ok(buf[..n as usize].to_vec())
        }
    }

    fn is_closed(&self) -> bool {
        self.closed
    }
}

impl Drop for WindowsRfcomm {
    fn drop(&mut self) {
        unsafe {
            closesocket(self.sock);
        }
    }
}
