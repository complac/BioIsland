//! HTTPS requests through WinHTTP (built into Windows), with the status code.

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::*;

pub struct Resp {
    pub status: u32,
    pub body: String,
}

pub fn get(host: &str, path: &str) -> Result<Resp, String> {
    request("GET", host, path, None)
}

pub fn post_json(host: &str, path: &str, body: &str) -> Result<Resp, String> {
    request("POST", host, path, Some(body))
}

fn request(method: &str, host: &str, path: &str, body: Option<&str>) -> Result<Resp, String> {
    unsafe {
        let s = WinHttpOpen(w!("BioIsland/1.0"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
        if s.is_null() {
            return Err("No internet connection".into());
        }
        let _ = WinHttpSetTimeouts(s, 6000, 6000, 10000, 12000);
        let mut res = Err("Couldn't reach the server. Check your internet connection".to_string());
        let c = WinHttpConnect(s, &HSTRING::from(host), INTERNET_DEFAULT_HTTPS_PORT, 0);
        if !c.is_null() {
            let r = WinHttpOpenRequest(c, &HSTRING::from(method), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE);
            if !r.is_null() {
                let hdr: Vec<u16> = "Content-Type: application/json\r\nAccept: application/json\r\n".encode_utf16().collect();
                let sent = match body {
                    Some(b) => WinHttpSendRequest(r, Some(&hdr), Some(b.as_ptr() as *const _), b.len() as u32, b.len() as u32, 0),
                    None => {
                        let acc: Vec<u16> = "Accept: application/json\r\n".encode_utf16().collect();
                        WinHttpSendRequest(r, Some(&acc), None, 0, 0, 0)
                    }
                };
                if sent.is_ok() && WinHttpReceiveResponse(r, std::ptr::null_mut()).is_ok() {
                    let mut status = 0u32;
                    let mut len = 4u32;
                    let _ = WinHttpQueryHeaders(
                        r,
                        WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                        PCWSTR::null(),
                        Some(&mut status as *mut u32 as *mut _),
                        &mut len,
                        std::ptr::null_mut(),
                    );
                    let mut out: Vec<u8> = Vec::new();
                    loop {
                        let mut avail = 0u32;
                        if WinHttpQueryDataAvailable(r, &mut avail).is_err() || avail == 0 {
                            break;
                        }
                        let start = out.len();
                        out.resize(start + avail as usize, 0);
                        let mut read = 0u32;
                        if WinHttpReadData(r, out[start..].as_mut_ptr() as *mut _, avail, &mut read).is_err() {
                            break;
                        }
                        out.truncate(start + read as usize);
                        if read == 0 || out.len() > 4_000_000 {
                            break;
                        }
                    }
                    res = Ok(Resp { status, body: String::from_utf8_lossy(&out).into_owned() });
                }
                let _ = WinHttpCloseHandle(r);
            }
            let _ = WinHttpCloseHandle(c);
        }
        let _ = WinHttpCloseHandle(s);
        res
    }
}

/// Percent-encode text for a URL query.
pub fn enc(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => o.push(b as char),
            _ => o.push_str(&format!("%{:02X}", b)),
        }
    }
    o
}
