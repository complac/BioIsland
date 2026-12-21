//! Background worker that reads whatever is playing through Windows'
//! "System Media Transport Controls" (Spotify, browsers, Media Player, VLC...)
//! and forwards play/pause/next/previous commands.

use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Media::Control::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::WinRT::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// Album art is decoded once into a tiny square bitmap to keep memory low.
pub const ART: u32 = 96;

#[derive(Clone, Default)]
pub struct Info {
    pub has: bool,
    pub title: String,
    pub artist: String,
    pub app: String,
    pub playing: bool,
    pub pos: f64,
    pub dur: f64,
    pub stamp: Option<Instant>,
    pub art: Option<Arc<Vec<u8>>>,
    pub art_ver: u32,
}

impl Info {
    /// Current position in seconds, extrapolated while playing.
    pub fn position(&self) -> f64 {
        let mut p = self.pos;
        if self.playing {
            if let Some(s) = self.stamp {
                p += s.elapsed().as_secs_f64();
            }
        }
        if self.dur > 0.0 {
            p.clamp(0.0, self.dur)
        } else {
            p.max(0.0)
        }
    }
}

pub enum Cmd {
    Toggle,
    Next,
    Prev,
}

pub fn spawn(hwnd: isize, msg: u32, shared: Arc<Mutex<Info>>) -> mpsc::Sender<Cmd> {
    let (tx, rx) = mpsc::channel::<Cmd>();
    std::thread::spawn(move || unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
        let wic: Option<IWICImagingFactory> =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok();
        let mut mgr: Option<GlobalSystemMediaTransportControlsSessionManager> = None;
        let mut cur = Info::default();
        let mut last_key = String::new();
        let mut art_tries = 0u32;
        let mut wait = 0u64;
        loop {
            let cmd = rx.recv_timeout(Duration::from_millis(wait));
            if let Err(mpsc::RecvTimeoutError::Disconnected) = cmd {
                break;
            }
            wait = 1000;
            if mgr.is_none() {
                mgr = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
                    .and_then(|op| op.join())
                    .ok();
            }
            let Some(m) = &mgr else {
                wait = 5000;
                continue;
            };
            let session = m.GetCurrentSession().ok();

            if let (Ok(c), Some(s)) = (&cmd, &session) {
                let op = match c {
                    Cmd::Toggle => s.TryTogglePlayPauseAsync(),
                    Cmd::Next => s.TrySkipNextAsync(),
                    Cmd::Prev => s.TrySkipPreviousAsync(),
                };
                let _ = op.and_then(|o| o.join());
                std::thread::sleep(Duration::from_millis(120));
            }

            let mut next = Info {
                art: cur.art.clone(),
                art_ver: cur.art_ver,
                ..Default::default()
            };

            if let Some(s) = &session {
                next.has = true;
                next.app = pretty_app(&s.SourceAppUserModelId().map(|h| h.to_string_lossy()).unwrap_or_default());
                if let Ok(pi) = s.GetPlaybackInfo() {
                    next.playing = pi.PlaybackStatus().map(|st| st
                        == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
                        .unwrap_or(false);
                }
                let props = s.TryGetMediaPropertiesAsync().and_then(|op| op.join()).ok();
                if let Some(p) = &props {
                    next.title = p.Title().map(|h| h.to_string_lossy()).unwrap_or_default();
                    next.artist = p.Artist().map(|h| h.to_string_lossy()).unwrap_or_default();
                }
                if let Ok(tl) = s.GetTimelineProperties() {
                    let pos = tl.Position().map(|t| t.duration).unwrap_or(0);
                    let start = tl.StartTime().map(|t| t.duration).unwrap_or(0);
                    let end = tl.EndTime().map(|t| t.duration).unwrap_or(0);
                    let mut p = (pos - start) as f64 / 1e7;
                    if next.playing {
                        let last = tl.LastUpdatedTime().map(|d| d.universal_time).unwrap_or(0);
                        let ft = GetSystemTimeAsFileTime();
                        let now = ((ft.dwHighDateTime as i64) << 32) | ft.dwLowDateTime as i64;
                        let diff = now - last;
                        if last > 0 && diff > 0 && diff < 10_000_000 * 3600 {
                            p += diff as f64 / 1e7;
                        }
                    }
                    next.dur = ((end - start) as f64 / 1e7).max(0.0);
                    next.pos = if next.dur > 0.0 { p.clamp(0.0, next.dur) } else { p.max(0.0) };
                    next.stamp = Some(Instant::now());
                }
                if next.title.is_empty() {
                    next.title = next.app.clone();
                }

                let key = format!("{}\u{1}{}\u{1}{}", next.app, next.title, next.artist);
                if key != last_key {
                    last_key = key;
                    art_tries = 0;
                    if next.art.is_some() {
                        next.art = None;
                        next.art_ver = next.art_ver.wrapping_add(1);
                    }
                }
                if next.art.is_none() && art_tries < 4 {
                    art_tries += 1;
                    if let (Some(w), Some(p)) = (&wic, &props) {
                        if let Ok(buf) = load_art(w, p) {
                            next.art = Some(Arc::new(buf));
                            next.art_ver = next.art_ver.wrapping_add(1);
                        }
                    }
                }
            } else {
                last_key.clear();
                if next.art.is_some() {
                    next.art = None;
                    next.art_ver = next.art_ver.wrapping_add(1);
                }
            }

            let changed = next.has != cur.has
                || next.title != cur.title
                || next.artist != cur.artist
                || next.app != cur.app
                || next.playing != cur.playing
                || next.art_ver != cur.art_ver
                || (next.dur - cur.dur).abs() > 0.5
                || (next.pos - cur.position()).abs() > 1.5;
            if changed {
                cur = next;
                if let Ok(mut g) = shared.lock() {
                    *g = cur.clone();
                }
                let _ = PostMessageW(Some(HWND(hwnd as _)), msg, WPARAM(0), LPARAM(0));
            } else {
                // keep the drift-free base position fresh without waking the UI
                cur.pos = next.pos;
                cur.stamp = next.stamp;
            }
        }
    });
    tx
}

unsafe fn load_art(
    wic: &IWICImagingFactory,
    props: &GlobalSystemMediaTransportControlsSessionMediaProperties,
) -> windows::core::Result<Vec<u8>> {
    let r = props.Thumbnail()?;
    let ras = r.OpenReadAsync()?.join()?;
    let stream: IStream = CreateStreamOverRandomAccessStream(&ras)?;
    let dec = wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
    let frame = dec.GetFrame(0)?;
    let (mut w, mut h) = (0u32, 0u32);
    frame.GetSize(&mut w, &mut h)?;
    if w == 0 || h == 0 {
        return Err(E_FAIL.into());
    }
    let s = w.min(h);
    let clip = wic.CreateBitmapClipper()?;
    clip.Initialize(
        &frame,
        &WICRect { X: ((w - s) / 2) as i32, Y: ((h - s) / 2) as i32, Width: s as i32, Height: s as i32 },
    )?;
    let sc = wic.CreateBitmapScaler()?;
    sc.Initialize(&clip, ART, ART, WICBitmapInterpolationModeFant)?;
    let conv = wic.CreateFormatConverter()?;
    conv.Initialize(
        &sc,
        &GUID_WICPixelFormat32bppPBGRA,
        WICBitmapDitherTypeNone,
        None,
        0.0,
        WICBitmapPaletteTypeCustom,
    )?;
    let mut buf = vec![0u8; (ART * ART * 4) as usize];
    conv.CopyPixels(std::ptr::null(), ART * 4, &mut buf)?;
    Ok(buf)
}

/// Turn an AppUserModelID into a friendly app name.
fn pretty_app(id: &str) -> String {
    let l = id.to_ascii_lowercase();
    let known = [
        ("spotify", "Spotify"),
        ("brave", "Brave"),
        ("chrome", "Chrome"),
        ("msedge", "Edge"),
        ("firefox", "Firefox"),
        ("308046b0af4a39cb", "Firefox"),
        ("opera", "Opera"),
        ("vivaldi", "Vivaldi"),
        ("zunemusic", "Media Player"),
        ("zunevideo", "Movies & TV"),
        ("vlc", "VLC"),
        ("discord", "Discord"),
        ("applemusic", "Apple Music"),
        ("itunes", "iTunes"),
        ("tidal", "TIDAL"),
        ("deezer", "Deezer"),
        ("soundcloud", "SoundCloud"),
        ("youtube", "YouTube"),
        ("foobar", "foobar2000"),
        ("musicbee", "MusicBee"),
        ("aimp", "AIMP"),
    ];
    for (k, v) in known {
        if l.contains(k) {
            return v.to_string();
        }
    }
    let mut s = id.rsplit('!').next().unwrap_or(id);
    s = s.rsplit(['\\', '/']).next().unwrap_or(s);
    let s = s.trim_end_matches(".exe").trim_end_matches(".EXE");
    let s = s.split('_').next().unwrap_or(s);
    let s = s.rsplit('.').next().unwrap_or(s);
    if s.is_empty() {
        "Media".into()
    } else {
        let mut c = s.chars();
        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
    }
}

/// The main color of a cover, made bright enough to read on the dark island.
/// Gray or black-and-white covers give None so the normal accent stays.
pub fn art_color(px: &[u8]) -> Option<u32> {
    // 24 hue buckets, weighted by how colorful and bright each pixel is
    let mut score = [0f32; 24];
    let mut sum = [[0f32; 3]; 24];
    let mut total = 0f32;
    for c in px.chunks_exact(4) {
        let (b, g, r) = (c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0);
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let d = max - min;
        total += 1.0;
        if max < 0.12 || d < 0.08 {
            continue;
        }
        let s = d / max;
        if s < 0.22 {
            continue;
        }
        let h = if max == r {
            ((g - b) / d).rem_euclid(6.0)
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        } * 60.0;
        let i = ((h / 15.0) as usize).min(23);
        let w = s * s * (0.35 + max);
        score[i] += w;
        sum[i][0] += r * w;
        sum[i][1] += g * w;
        sum[i][2] += b * w;
    }
    // neighbouring buckets count a little so a hue split across two still wins
    let best = (0..24)
        .max_by(|&a, &b| {
            let sa = score[a] + 0.5 * (score[(a + 23) % 24] + score[(a + 1) % 24]);
            let sb = score[b] + 0.5 * (score[(b + 23) % 24] + score[(b + 1) % 24]);
            sa.partial_cmp(&sb).unwrap_or(std::cmp::Ordering::Equal)
        })
        .unwrap_or(0);
    if total == 0.0 || score[best] / total < 0.015 {
        return None;
    }
    let w = score[best];
    let (r, g, b) = (sum[best][0] / w, sum[best][1] / w, sum[best][2] / w);
    // to HSV, then keep it vivid and light enough for the dark background
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    let s = (if max > 0.0 { d / max } else { 0.0 }).clamp(0.45, 0.85);
    let v = max.clamp(0.78, 1.0);
    let c = v * s;
    let x = c * (1.0 - ((h % 2.0) - 1.0).abs());
    let (r1, g1, b1) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    let to = |f: f32| (((f + m) * 255.0).round() as u32).min(255);
    Some((to(r1) << 16) | (to(g1) << 8) | to(b1))
}
