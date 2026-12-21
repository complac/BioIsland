//! Small OS helpers: CPU/RAM sampling, clipboard, settings file, startup entry,
//! fullscreen detection and launching apps.

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::*;
use windows::Win32::System::Threading::GetSystemTimes;
use std::os::windows::ffi::OsStrExt;
use windows::Win32::UI::Shell::{SHFileOperationW, ShellExecuteW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE, SHFILEOPSTRUCTW};
use windows::Win32::UI::WindowsAndMessaging::*;

fn ft(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

/// Returns (idle, total) ticks.
pub fn cpu_times() -> (u64, u64) {
    let (mut i, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    unsafe {
        if GetSystemTimes(Some(&mut i), Some(&mut k), Some(&mut u)).is_err() {
            return (0, 0);
        }
    }
    (ft(i), ft(k) + ft(u))
}

/// (percent used, used GB, total GB)
pub fn ram() -> (f32, f32, f32) {
    let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe {
        if GlobalMemoryStatusEx(&mut m).is_err() {
            return (0.0, 0.0, 0.0);
        }
    }
    let gb = 1024.0 * 1024.0 * 1024.0;
    let total = m.ullTotalPhys as f32 / gb;
    let used = (m.ullTotalPhys - m.ullAvailPhys) as f32 / gb;
    (m.dwMemoryLoad as f32, used, total)
}

pub fn clipboard_text(hwnd: HWND) -> Option<String> {
    unsafe {
        let mut opened = false;
        for _ in 0..6 {
            if OpenClipboard(Some(hwnd)).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        if !opened {
            return None;
        }
        let mut out = None;
        if let Ok(h) = GetClipboardData(CF_UNICODETEXT.0 as u32) {
            let hg = HGLOBAL(h.0);
            let p = GlobalLock(hg) as *const u16;
            if !p.is_null() {
                let mut len = 0usize;
                // cap at 256k chars so a huge copy can't balloon our memory
                while len < 262_144 && *p.add(len) != 0 {
                    len += 1;
                }
                out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, len)));
                let _ = GlobalUnlock(hg);
            }
        }
        let _ = CloseClipboard();
        out
    }
}

pub fn set_clipboard_text(hwnd: HWND, s: &str) -> bool {
    let wide: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let mut ok = false;
        if let Ok(hg) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) {
            let p = GlobalLock(hg) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                let _ = GlobalUnlock(hg);
                ok = SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(hg.0))).is_ok();
            }
            if !ok {
                let _ = GlobalFree(Some(hg));
            }
        }
        let _ = CloseClipboard();
        ok
    }
}

fn settings_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    let mut p = std::path::PathBuf::from(base);
    p.push("BioIsland");
    Some(p)
}

fn read_settings() -> Vec<(String, String)> {
    let Some(mut p) = settings_path() else { return Vec::new() };
    p.push("settings.ini");
    std::fs::read_to_string(p)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('=').map(|(k, v)| (k.trim().to_string(), v.trim().to_string())))
        .collect()
}

pub fn setting(key: &str) -> Option<String> {
    read_settings().into_iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

pub fn set_setting(key: &str, val: &str) {
    let mut all = read_settings();
    match all.iter_mut().find(|(k, _)| k == key) {
        Some(e) => e.1 = val.to_string(),
        None => all.push((key.to_string(), val.to_string())),
    }
    if let Some(mut p) = settings_path() {
        let _ = std::fs::create_dir_all(&p);
        p.push("settings.ini");
        let out: String = all.iter().map(|(k, v)| format!("{}={}\n", k, v)).collect();
        let _ = std::fs::write(p, out);
    }
}

pub fn load_accent() -> Option<u32> {
    parse_hex(&setting("accent")?)
}

pub fn save_accent(c: u32) {
    set_setting("accent", &format!("#{:06X}", c & 0xFFFFFF));
}

pub fn parse_hex(s: &str) -> Option<u32> {
    let s = s.trim().trim_start_matches('#');
    let s: String = if s.len() == 3 {
        s.chars().flat_map(|c| [c, c]).collect()
    } else {
        s.to_string()
    };
    if s.len() != 6 {
        return None;
    }
    u32::from_str_radix(&s, 16).ok()
}

/// One note of the Notes tool. Each note is a text file in %APPDATA%\BioIsland\notes.
#[derive(Clone)]
pub struct Note {
    pub id: String,
    pub text: String,
    /// seconds since 1970
    pub modified: u64,
}

impl Note {
    pub fn title(&self) -> String {
        let t = self.text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("New note");
        t.chars().take(60).collect()
    }
    pub fn preview(&self) -> String {
        let mut lines = self.text.lines().map(str::trim).filter(|l| !l.is_empty());
        lines.next();
        lines.next().unwrap_or("No more text").chars().take(80).collect()
    }
}

pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn notes_dir() -> Option<std::path::PathBuf> {
    let mut p = settings_path()?;
    p.push("notes");
    let _ = std::fs::create_dir_all(&p);
    Some(p)
}

pub fn note_path(id: &str) -> Option<std::path::PathBuf> {
    Some(notes_dir()?.join(format!("{}.txt", id)))
}

pub fn new_note_id() -> String {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    format!("{}", ms)
}

/// All notes, newest first. The old single notepad (notes.txt) becomes the first note.
pub fn load_all_notes() -> Vec<Note> {
    let Some(dir) = notes_dir() else { return Vec::new() };
    if let Some(old) = settings_path().map(|p| p.join("notes.txt")) {
        if old.exists() {
            let keep = std::fs::read_to_string(&old).map(|t| !t.trim().is_empty()).unwrap_or(false);
            if keep {
                let _ = std::fs::rename(&old, dir.join(format!("{}.txt", new_note_id())));
            } else {
                let _ = std::fs::remove_file(&old);
            }
        }
    }
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().map_or(true, |x| x != "txt") {
                continue;
            }
            let Some(id) = p.file_stem().map(|s| s.to_string_lossy().to_string()) else { continue };
            let text = std::fs::read_to_string(&p).unwrap_or_default().replace("\r\n", "\n");
            let modified = e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            out.push(Note { id, text, modified });
        }
    }
    out.sort_by(|a, b| b.modified.cmp(&a.modified));
    out
}

pub fn save_note(n: &Note) {
    let Some(p) = note_path(&n.id) else { return };
    // CRLF so Notepad on older Windows shows the line breaks
    let tmp = p.with_extension("tmp");
    if std::fs::write(&tmp, n.text.replace('\n', "\r\n")).is_ok() {
        let _ = std::fs::rename(&tmp, &p);
    }
}

/// Deleted notes go to the Recycle Bin, so a mistake can be undone.
pub fn delete_note(id: &str) {
    let Some(p) = note_path(id) else { return };
    if !p.exists() {
        return;
    }
    let from: Vec<u16> = p.as_os_str().encode_wide().chain([0, 0]).collect();
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16,
        ..Default::default()
    };
    unsafe {
        if SHFileOperationW(&mut op) != 0 {
            let _ = std::fs::remove_file(&p);
        }
    }
}

/// "14:05" for today, "Dec 21" this year, "Dec 21, 2025" before.
pub fn when(secs: u64) -> String {
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let to_local = |secs: u64| -> SYSTEMTIME {
        let t = (secs + 11_644_473_600) * 10_000_000;
        let f = FILETIME { dwLowDateTime: t as u32, dwHighDateTime: (t >> 32) as u32 };
        let mut utc = SYSTEMTIME::default();
        let mut loc = SYSTEMTIME::default();
        unsafe {
            let _ = FileTimeToSystemTime(&f, &mut utc);
            let _ = SystemTimeToTzSpecificLocalTime(None, &utc, &mut loc);
        }
        loc
    };
    let t = to_local(secs);
    let n = to_local(unix_now());
    const M: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let m = M[(t.wMonth.clamp(1, 12) - 1) as usize];
    if (t.wYear, t.wMonth, t.wDay) == (n.wYear, n.wMonth, n.wDay) {
        format!("{:02}:{:02}", t.wHour, t.wMinute)
    } else if t.wYear == n.wYear {
        format!("{} {}", m, t.wDay)
    } else {
        format!("{} {}, {}", m, t.wDay, t.wYear)
    }
}

/// To-dos are stored one per line as `x<TAB>text` (done) or `-<TAB>text`.
pub fn load_todos() -> Vec<(bool, String)> {
    let Some(mut p) = settings_path() else { return Vec::new() };
    p.push("todos.txt");
    let Ok(s) = std::fs::read_to_string(p) else { return Vec::new() };
    s.lines()
        .filter_map(|l| {
            let (flag, text) = l.split_once('\t')?;
            if text.trim().is_empty() {
                return None;
            }
            Some((flag == "x", text.to_string()))
        })
        .collect()
}

pub fn save_todos(items: &[(bool, String)]) {
    if let Some(mut p) = settings_path() {
        let _ = std::fs::create_dir_all(&p);
        p.push("todos.txt");
        let mut out = String::new();
        for (done, t) in items {
            let clean: String = t.chars().map(|c| if c == '\n' || c == '\r' || c == '\t' { ' ' } else { c }).collect();
            out.push_str(if *done { "x\t" } else { "-\t" });
            out.push_str(&clean);
            out.push('\n');
        }
        // write to a temp file then rename, so a crash can't leave a half-written list
        let tmp = p.with_extension("tmp");
        if std::fs::write(&tmp, out).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
    }
}

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_NAME: PCWSTR = w!("BioIsland");

pub fn startup_enabled() -> bool {
    unsafe {
        let mut size = 0u32;
        RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME, RRF_RT_REG_SZ, None, None, Some(&mut size)).is_ok()
    }
}

pub fn set_startup(on: bool) {
    unsafe {
        if on {
            let exe = std::env::current_exe().unwrap_or_default();
            let v = format!("\"{}\"", exe.display());
            let wide: Vec<u16> = v.encode_utf16().chain(std::iter::once(0)).collect();
            let _ = RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                RUN_NAME,
                REG_SZ.0,
                Some(wide.as_ptr() as *const _),
                (wide.len() * 2) as u32,
            );
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME);
        }
    }
}

/// True when the foreground window covers its whole monitor (games, videos, presentations).
pub fn fullscreen_app_active(ours: HWND) -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() || fg == ours || fg == GetDesktopWindow() || fg == GetShellWindow() {
            return false;
        }
        let mut cls = [0u16; 64];
        let n = GetClassNameW(fg, &mut cls) as usize;
        let cls = String::from_utf16_lossy(&cls[..n]);
        if matches!(cls.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Windows.UI.Core.CoreWindow") {
            return false;
        }
        let mut r = RECT::default();
        if GetWindowRect(fg, &mut r).is_err() {
            return false;
        }
        let mon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(mon, &mut mi).as_bool() {
            return false;
        }
        let m = mi.rcMonitor;
        r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
    }
}

pub fn launch(target: &str) {
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(target), None, None, SW_SHOWNORMAL);
    }
}
