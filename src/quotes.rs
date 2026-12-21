//! Quotes from greatquotes.org. The site keeps its list in `script.js` as a
//! `const quotes = [{ text: "...", author: "..." }, ...]` array. We ship a copy
//! inside the .exe, use a cached copy if we have one, and refresh it from the
//! site in the background once per start.

use std::sync::{Arc, Mutex};

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub type Quote = (String, String);

const FALLBACK: &str = include_str!("../assets/quotes-fallback.js");

fn cache_path() -> Option<std::path::PathBuf> {
    let mut p = std::path::PathBuf::from(std::env::var_os("APPDATA")?);
    p.push("BioIsland");
    p.push("quotes.js");
    Some(p)
}

/// Cached copy from the last successful download, else the bundled list.
pub fn initial() -> Vec<Quote> {
    if let Some(p) = cache_path() {
        if let Ok(s) = std::fs::read_to_string(p) {
            let q = parse(&s);
            if !q.is_empty() {
                return q;
            }
        }
    }
    parse(FALLBACK)
}

/// Download the live list in the background; posts `msg` when it changed.
pub fn spawn_refresh(hwnd: isize, msg: u32, out: Arc<Mutex<Vec<Quote>>>) {
    std::thread::spawn(move || {
        let Some(js) = (unsafe { http_get("greatquotes.org", "/script.js") }) else { return };
        let q = parse(&js);
        if q.is_empty() {
            return;
        }
        if let Some(p) = cache_path() {
            if let Some(d) = p.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = std::fs::write(p, &js);
        }
        if let Ok(mut g) = out.lock() {
            if *g == q {
                return;
            }
            *g = q;
        }
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as _)), msg, WPARAM(0), LPARAM(0));
        }
    });
}

pub unsafe fn http_get(host: &str, path: &str) -> Option<String> {
    http_get_ua(host, path, "BioIsland")
}

pub unsafe fn http_get_ua(host: &str, path: &str, ua: &str) -> Option<String> {
    let s = WinHttpOpen(&HSTRING::from(ua), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
    if s.is_null() {
        return None;
    }
    let _ = WinHttpSetTimeouts(s, 5000, 5000, 8000, 8000);
    let mut out = None;
    let c = WinHttpConnect(s, &HSTRING::from(host), INTERNET_DEFAULT_HTTPS_PORT, 0);
    if !c.is_null() {
        let r = WinHttpOpenRequest(c, w!("GET"), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE);
        if !r.is_null() {
            if WinHttpSendRequest(r, None, None, 0, 0, 0).is_ok() && WinHttpReceiveResponse(r, std::ptr::null_mut()).is_ok() {
                let mut body: Vec<u8> = Vec::new();
                loop {
                    let mut avail = 0u32;
                    if WinHttpQueryDataAvailable(r, &mut avail).is_err() || avail == 0 {
                        break;
                    }
                    let start = body.len();
                    body.resize(start + avail as usize, 0);
                    let mut read = 0u32;
                    if WinHttpReadData(r, body[start..].as_mut_ptr() as *mut _, avail, &mut read).is_err() {
                        break;
                    }
                    body.truncate(start + read as usize);
                    if read == 0 || body.len() > 1_000_000 {
                        break;
                    }
                }
                out = String::from_utf8(body).ok();
            }
            let _ = WinHttpCloseHandle(r);
        }
        let _ = WinHttpCloseHandle(c);
    }
    let _ = WinHttpCloseHandle(s);
    out
}

/// Pull `{ text: "...", author: "..." }` entries out of the `quotes` array.
pub fn parse(js: &str) -> Vec<Quote> {
    let b: Vec<char> = js.chars().collect();
    // find `quotes` followed by `=` and `[`
    let mut start = None;
    let mut i = 0;
    while i + 6 <= b.len() {
        if b[i..i + 6].iter().collect::<String>() == "quotes" && (i == 0 || !is_ident(b[i - 1])) {
            let mut j = i + 6;
            while j < b.len() && b[j].is_whitespace() {
                j += 1;
            }
            if j < b.len() && b[j] == '=' {
                j += 1;
                while j < b.len() && b[j].is_whitespace() {
                    j += 1;
                }
                if j < b.len() && b[j] == '[' {
                    start = Some(j + 1);
                    break;
                }
            }
        }
        i += 1;
    }
    let Some(mut i) = start else { return Vec::new() };
    let mut out = Vec::new();
    let (mut text, mut author) = (String::new(), String::new());
    let mut key = String::new();
    let mut depth = 0i32;
    while i < b.len() {
        let c = b[i];
        match c {
            '"' | '\'' | '`' => {
                let (s, next) = read_str(&b, i);
                match key.as_str() {
                    "text" => text = s,
                    "author" => author = s,
                    _ => {}
                }
                key.clear();
                i = next;
                continue;
            }
            '/' if b.get(i + 1) == Some(&'/') => {
                while i < b.len() && b[i] != '\n' {
                    i += 1;
                }
            }
            '{' => {
                depth += 1;
                text.clear();
                author.clear();
            }
            '}' => {
                depth -= 1;
                let t = text.trim();
                if !t.is_empty() {
                    let a = if author.trim().is_empty() { "Unknown" } else { author.trim() };
                    out.push((t.to_string(), a.to_string()));
                }
                text.clear();
                author.clear();
            }
            ']' if depth == 0 => break,
            _ if is_ident(c) => {
                let mut k = String::new();
                while i < b.len() && is_ident(b[i]) {
                    k.push(b[i]);
                    i += 1;
                }
                key = k;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    out
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

fn read_str(b: &[char], at: usize) -> (String, usize) {
    let q = b[at];
    let mut s = String::new();
    let mut i = at + 1;
    while i < b.len() {
        let c = b[i];
        if c == q {
            return (s, i + 1);
        }
        if c == '\\' && i + 1 < b.len() {
            i += 1;
            match b[i] {
                'n' => s.push('\n'),
                't' => s.push('\t'),
                'u' => {
                    let hex: String = b.iter().skip(i + 1).take(4).collect();
                    if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                        s.push(ch);
                        i += 4;
                    }
                }
                other => s.push(other),
            }
        } else {
            s.push(c);
        }
        i += 1;
    }
    (s, i)
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_bundled_list() {
        let q = super::parse(super::FALLBACK);
        assert_eq!(q.len(), 59);
        assert_eq!(q[0].1, "Steve Jobs");
        assert!(q[9].1.contains("Chödrön"));
    }
}
