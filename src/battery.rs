//! Battery levels of wireless devices (mouse, keyboard, headphones,
//! controllers) as Windows reports them for Bluetooth devices: the same
//! number shown in Settings > Bluetooth & devices. Devices on their own USB
//! receiver usually keep their battery level to the vendor's app, so they
//! can't appear here.

use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use windows::core::GUID;
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Devices::Properties::*;
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

#[derive(Clone, PartialEq)]
pub struct Device {
    pub name: String,
    pub percent: u8,
}

const BATTERY_KEY: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x104EA319_6EE2_4701_BD47_8DDBF425BBE5),
    pid: 2,
};

/// Polls every minute (and whenever `wake` gets a message) on its own thread.
pub fn spawn(hwnd: isize, msg: u32, out: Arc<Mutex<Vec<Device>>>) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || loop {
        let list = unsafe { scan() };
        let changed = match out.lock() {
            Ok(mut g) if *g != list => {
                *g = list;
                true
            }
            _ => false,
        };
        if changed {
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as _)), msg, WPARAM(0), LPARAM(0));
            }
        }
        match rx.recv_timeout(Duration::from_secs(60)) {
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            _ => {}
        }
    });
    tx
}

unsafe fn scan() -> Vec<Device> {
    let mut out: Vec<Device> = Vec::new();
    let Ok(set) = SetupDiGetClassDevsW(None, None, None, DIGCF_ALLCLASSES | DIGCF_PRESENT) else {
        return out;
    };
    let mut i = 0u32;
    loop {
        let mut data = SP_DEVINFO_DATA { cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
        if SetupDiEnumDeviceInfo(set, i, &mut data).is_err() {
            break;
        }
        i += 1;
        let mut ty = DEVPROPTYPE::default();
        let mut b = [0u8; 4];
        if SetupDiGetDevicePropertyW(set, &data, &BATTERY_KEY, &mut ty, Some(&mut b), None, 0).is_err() {
            continue;
        }
        let pct = b[0].min(100);
        let name = string_prop(set, &data, &DEVPKEY_Device_FriendlyName)
            .or_else(|| string_prop(set, &data, &DEVPKEY_Device_DeviceDesc))
            .unwrap_or_else(|| "Wireless device".into());
        // the same device can show up under a few device nodes
        if let Some(d) = out.iter_mut().find(|d| d.name == name) {
            d.percent = d.percent.min(pct);
        } else {
            out.push(Device { name, percent: pct });
        }
    }
    let _ = SetupDiDestroyDeviceInfoList(set);
    out.sort_by(|a, b| a.percent.cmp(&b.percent).then(a.name.cmp(&b.name)));
    out
}

unsafe fn string_prop(set: HDEVINFO, data: &SP_DEVINFO_DATA, key: &DEVPROPKEY) -> Option<String> {
    let mut ty = DEVPROPTYPE::default();
    let mut buf = [0u8; 512];
    let mut need = 0u32;
    SetupDiGetDevicePropertyW(set, data, key, &mut ty, Some(&mut buf), Some(&mut need), 0).ok()?;
    let n = (need as usize).min(buf.len()) / 2;
    let w: Vec<u16> = buf[..n * 2].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
    let s = String::from_utf16_lossy(&w).trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// Segoe icon for a device, guessed from its name.
pub fn icon_for(name: &str) -> char {
    let l = name.to_lowercase();
    if l.contains("mouse") || l.contains("mx master") || l.contains("trackpad") {
        '\u{E962}'
    } else if l.contains("keyboard") || l.contains("keys") {
        '\u{E765}'
    } else if l.contains("controller") || l.contains("xbox") || l.contains("dualsense") || l.contains("gamepad") {
        '\u{E7FC}'
    } else if ["buds", "airpods", "head", "ear", "audio", "wh-", "wf-", "beats", "sound", "jbl", "bose"].iter().any(|k| l.contains(k)) {
        '\u{E7F6}'
    } else if l.contains("pen") || l.contains("stylus") {
        '\u{EDC6}'
    } else {
        '\u{E702}'
    }
}
