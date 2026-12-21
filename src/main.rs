#![windows_subsystem = "windows"]
//! BioIsland: a Dynamic Island for Windows.
//!
//! One native layered window drawn with Direct2D (software rasterizer, so no GPU
//! driver gets loaded into the process) and DirectWrite. No browser engine, no
//! .NET runtime, no polling when nothing is on screen: that is what keeps RAM low.

mod battery;
mod cal;
mod currency;
mod markets;
mod media;
mod pages;
mod quotes;
mod sys;
mod snip;
mod tools;
mod json;
mod net;
mod wallet;
mod weather;

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Instant;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::ProcessStatus::EmptyWorkingSet;
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess};
use windows::Win32::System::DataExchange::AddClipboardFormatListener;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::{Matrix3x2, Vector2};

// ---------- layout (device independent pixels) ----------
const PILL_H: f32 = 40.0;
const PILL_W_MEDIA: f32 = 408.0;
const PILL_W_IDLE: f32 = 170.0;
const PANEL_W: f32 = 720.0;
const PANEL_H: f32 = 292.0;
const TOP: f32 = 6.0;
const MARGIN: f32 = 4.0;
const PAD: f32 = 16.0;
/// Overall size of the island relative to the first version (smaller = more compact).
const UI_SCALE: f32 = 0.86;

const WM_APP_MEDIA: u32 = WM_APP + 1;
const WM_APP_TRAY: u32 = WM_APP + 2;
const WM_APP_QUOTES: u32 = WM_APP + 3;
const WM_APP_BATT: u32 = WM_APP + 4;
const WM_APP_JOB: u32 = WM_APP + 5;
const WM_APP_PICK: u32 = WM_APP + 6;
const WM_APP_RATES: u32 = WM_APP + 7;
const WM_APP_MARKETS: u32 = WM_APP + 8;
const WM_APP_SHOT: u32 = WM_APP + 9;
const WM_APP_WX: u32 = WM_APP + 10;
const WM_APP_WALLET: u32 = WM_APP + 11;
const WM_MOUSEHWHEEL: u32 = 0x020E;
const ID_SHOW: usize = 13;
static TASKBAR_CREATED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
const WM_MOUSELEAVE: u32 = 0x02A3;
const T_ANIM: usize = 1;
const T_TICK: usize = 2;
const T_COLLAPSE: usize = 3;
const ID_STARTUP: usize = 10;
const ID_QUIT: usize = 11;
const ID_HIDE: usize = 12;
const ID_SHOT: usize = 14;
const ID_EDIT: usize = 15;
const ID_NOCAP: usize = 16;
const ID_SONGCOL: usize = 17;
const ID_RESETPOS: usize = 18;
/// Width of the invisible grab strip at the top of the screen in hide mode.
const STRIP_W: f32 = 280.0;
/// How far (DIPs) you have to pull down before the island drops in.
const PULL: f32 = 26.0;

const DEFAULT_ACCENT: u32 = 0x4F7FD9;
const PRESETS: [u32; 10] = [
    0x4F7FD9, 0x7B61FF, 0xE0569B, 0xE5534B, 0xF08A3C, 0xE3B341, 0x3FB27F, 0x2BB0B5, 0x5A6270, 0x8E8E93,
];

// Segoe Fluent Icons / Segoe MDL2 Assets code points
const IC_PLAY: char = '\u{E768}';
const IC_PAUSE: char = '\u{E769}';
const IC_PREV: char = '\u{E892}';
const IC_NEXT: char = '\u{E893}';
const IC_MUSIC: char = '\u{E8D6}';
const IC_PASTE: char = '\u{E77F}';
const IC_EXPAND: char = '\u{E740}';
const IC_BACK: char = '\u{E72B}';
const IC_LEFT: char = '\u{E76B}';
const IC_RIGHT: char = '\u{E76C}';

struct Btn {
    icon: char,
    label: &'static str,
}
const BUTTONS: [Btn; 8] = [
    Btn { icon: '\u{E73A}', label: "To-do list" },
    Btn { icon: '\u{E7A8}', label: "Screenshot  ·  Ctrl+PrtScn" },
    Btn { icon: '\u{E790}', label: "Accent color" },
    Btn { icon: '\u{E8EF}', label: "Calculator" },
    Btn { icon: '\u{EC50}', label: "File Explorer" },
    Btn { icon: '\u{E9D9}', label: "Task Manager" },
    Btn { icon: '\u{E713}', label: "Settings" },
    Btn { icon: '\u{E72E}', label: "Lock PC" },
];

#[derive(Clone, Copy, PartialEq, Debug)]
enum View {
    Main,
    Month,
    Year,
    Clip,
    Color,
    Todo,
    Notes,
    Timer,
    Qr,
    Picker,
    Convert,
    Currency,
    Shot,
    Weather,
    Wallet,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    Home,
    Tools,
}

/// A button being held and dragged to a new spot.
#[derive(Clone, Copy)]
struct Drag {
    row: Row,
    item: usize,
    /// where in the button the pointer grabbed it
    grab: f32,
    x: f32,
    x0: f32,
    stride: f32,
}

/// Saved order, with unknown entries dropped and new buttons added at the end.
fn load_order(key: &str, n: usize) -> Vec<usize> {
    let mut v: Vec<usize> = Vec::new();
    for p in sys::setting(key).unwrap_or_default().split(',') {
        if let Ok(i) = p.trim().parse::<usize>() {
            if i < n && !v.contains(&i) {
                v.push(i);
            }
        }
    }
    for i in 0..n {
        if !v.contains(&i) {
            v.push(i);
        }
    }
    v
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Field {
    None,
    Hex,
    Todo,
    Notes,
    Qr,
    Amount,
    CurSearch,
    City,
    Wallet,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    None,
    MediaTile,
    MediaPrev,
    MediaPlay,
    MediaNext,
    CalTile,
    ClipTile,
    StatsTile,
    Button(usize),
    Back,
    Prev,
    Next,
    Title,
    Today,
    Day(i32, u32, u32),
    Month(u32),
    ClipItem(usize),
    ClipClear,
    Swatch(usize),
    HexBox,
    HexApply,
    HexReset,
    TodoBox,
    TodoAdd,
    TodoItem(usize),
    TodoDel(usize),
    TodoClearDone,
    Dot(u8),
    Quote,
    DevicesCard,
    Tool(usize),
    NotesBox,
    NotesCopy,
    NotesOpen,
    NoteNew,
    NoteDel,
    NoteItem(usize),
    TimerPreset(usize),
    TimerMinus,
    TimerPlus,
    TimerStart,
    TimerReset,
    QrBox,
    QrSave,
    QrCopy,
    PickStart,
    PickCopy,
    PickAccent,
    PickRecent(usize),
    JobChoose,
    JobShow,
    CurAmount,
    CurFrom,
    CurTo,
    CurSwap,
    CurStar,
    CurFav(usize),
    CurItem(usize),
    CurClose,
    CurSearchBox,
    CurLink,
    Markets,
    ShotArea,
    ShotFull,
    ShotEdit,
    ShotFolder,
    WeatherCard,
    WxBox,
    WxGo,
    WxResult(usize),
    WxUnits,
    WxChange,
    WalletBox,
    WalletGo,
    WalletPaste,
}

#[derive(Clone, Copy, Default)]
struct R {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}
impl R {
    fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        R { x, y, w, h }
    }
    fn d2(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
    fn has(&self, px: f32, py: f32) -> bool {
        px >= self.x && py >= self.y && px < self.x + self.w && py < self.y + self.h
    }
    fn cx(&self) -> f32 {
        self.x + self.w / 2.0
    }
    fn cy(&self) -> f32 {
        self.y + self.h / 2.0
    }
    fn inset(&self, d: f32) -> R {
        R::new(self.x + d, self.y + d, self.w - 2.0 * d, self.h - 2.0 * d)
    }
}

#[derive(Clone, Copy)]
struct Col(f32, f32, f32, f32);
impl Col {
    fn hex(c: u32, a: f32) -> Col {
        Col(((c >> 16) & 255) as f32 / 255.0, ((c >> 8) & 255) as f32 / 255.0, (c & 255) as f32 / 255.0, a)
    }
    fn mix(self, o: Col, t: f32) -> Col {
        Col(
            self.0 + (o.0 - self.0) * t,
            self.1 + (o.1 - self.1) * t,
            self.2 + (o.2 - self.2) * t,
            self.3 + (o.3 - self.3) * t,
        )
    }
    fn a(self, a: f32) -> Col {
        Col(self.0, self.1, self.2, a)
    }
    fn luma(self) -> f32 {
        0.299 * self.0 + 0.587 * self.1 + 0.114 * self.2
    }
}
const WHITE: Col = Col(1.0, 1.0, 1.0, 1.0);
const BLACK: Col = Col(0.0, 0.0, 0.0, 1.0);

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}
fn mmss(s: f64) -> String {
    let s = s.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Critically-ish damped spring, the same feel as iOS' default interactive spring.
struct Spring {
    p: f32,
    v: f32,
    target: f32,
    k: f32,
    c: f32,
    eps: f32,
}
impl Spring {
    fn new(p: f32, k: f32, ratio: f32, eps: f32) -> Self {
        Spring { p, v: 0.0, target: p, k, c: 2.0 * ratio * k.sqrt(), eps }
    }
    fn set(&mut self, target: f32, ratio: f32) {
        self.target = target;
        self.c = 2.0 * ratio * self.k.sqrt();
    }
    fn moving(&self) -> bool {
        (self.p - self.target).abs() > self.eps || self.v.abs() > self.eps * 4.0
    }
    fn step(&mut self, dt: f32) {
        let n = ((dt / 0.004).ceil() as i32).max(1);
        let h = dt / n as f32;
        for _ in 0..n {
            let a = -self.k * (self.p - self.target) - self.c * self.v;
            self.v += a * h;
            self.p += self.v * h;
        }
        if !self.moving() {
            self.p = self.target;
            self.v = 0.0;
        }
    }
}

type FmtKey = (u32, i32, u8, bool);

struct App {
    hwnd: HWND,
    scale: f32,
    mon: RECT,
    /// where the user dragged the island: top-center point in screen pixels (None = top center)
    pos: Option<(i32, i32)>,
    /// pressed on the island's background: (cursor, anchor) at the press
    isl_press: Option<(POINT, (i32, i32))>,
    isl_drag: bool,
    d2d: ID2D1Factory,
    dw: IDWriteFactory,
    rt: Option<ID2D1DCRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
    round: Option<ID2D1StrokeStyle>,
    fmts: HashMap<FmtKey, IDWriteTextFormat>,
    icon_font: HSTRING,
    memdc: HDC,
    dib: HBITMAP,
    old_bmp: HGDIOBJ,
    dib_w: i32,
    dib_h: i32,
    alpha: f32,

    exp: Spring,
    /// 0 = on screen, 1 = slid up out of sight (F9)
    slide: Spring,
    pw: Spring,
    fade: f32,
    last_frame: Instant,
    timer_ms: u32,
    hovering: bool,
    tracking: bool,
    hidden: bool,
    view: View,
    hover: Hit,
    hov_t: f32,
    hov_prev: Hit,
    hov_pt: f32,
    media_t: f32,
    hits: Vec<(R, Hit)>,
    toast: Option<(String, Instant)>,

    media: Arc<Mutex<media::Info>>,
    mi: media::Info,
    art: Option<ID2D1BitmapBrush>,
    art_ver: u32,
    cmd: Option<mpsc::Sender<media::Cmd>>,

    cpu: f32,
    cpu_prev: (u64, u64),
    cpu_hist: VecDeque<f32>,
    ram: f32,
    ram_used: f32,
    ram_total: f32,

    clips: Vec<String>,
    accent: u32,
    hex: String,
    focus: Field,
    page: Spring,
    quotes: Arc<Mutex<Vec<quotes::Quote>>>,
    q_order: Vec<usize>,
    q_pos: usize,
    notes: Vec<sys::Note>,
    note_sel: usize,
    note_scroll: usize,
    notes_dirty: bool,
    timer_total: u32,
    timer_left: f32,
    timer_end: Option<Instant>,
    timer_done: Option<Instant>,
    qr_text: String,
    qr: Option<(Vec<bool>, usize)>,
    pick_live: u32,
    picked: Option<u32>,
    pick_hist: Vec<u32>,
    job_kind: tools::JobKind,
    job: Arc<Mutex<tools::JobState>>,
    job_state: tools::JobState,
    devices: Arc<Mutex<Vec<battery::Device>>>,
    devs: Vec<battery::Device>,
    _batt_wake: Option<mpsc::Sender<()>>,
    rates: Arc<Mutex<currency::Rates>>,
    rates_busy: Arc<Mutex<bool>>,
    cur_rates: currency::Rates,
    cur_amount: String,
    cur_from: String,
    cur_to: String,
    cur_favs: Vec<String>,
    cur_pick: Option<bool>,
    cur_search: String,
    cur_scroll: usize,
    markets: Arc<Mutex<markets::Board>>,
    wx_st: Arc<Mutex<weather::State>>,
    wx: weather::State,
    wx_query: String,
    wal_st: Arc<Mutex<wallet::State>>,
    wal: wallet::State,
    wal_addr: String,
    board: markets::Board,
    hide_mode: bool,
    /// the user's arrangement of the home buttons and tools (hold and drag to change)
    btn_order: Vec<usize>,
    tool_order: Vec<usize>,
    press: Option<(Hit, f32, f32)>,
    drag: Option<Drag>,
    /// a screenshot is being taken: keep the island out of the picture
    shooting: bool,
    /// keep the island out of screen shares and recordings
    no_capture: bool,
    /// take the accent from the cover of the song that's playing
    song_color: bool,
    song_acc: Option<u32>,
    song_art_ver: u32,
    acc_shown: u32,
    acc_from: Col,
    acc_change: Option<Instant>,
    user_hidden: bool,
    stashed: bool,
    drag_from: Option<i32>,
    todos: Vec<(bool, String)>,
    todo_in: String,
    todo_scroll: usize,
    hi_sur: Option<u16>,
    cal_y: i32,
    cal_m: u32,
    sel: Option<(i32, u32, u32)>,
    t0: Instant,
    last_trim: Instant,
}

static APP: AtomicPtr<App> = AtomicPtr::new(std::ptr::null_mut());

fn main() {
    unsafe {
        // one island at a time
        let _mutex = CreateMutexW(None, true, w!("Local\\BioIslandSingleton"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let class = w!("BioIslandWnd");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: LoadIconW(Some(hinst.into()), PCWSTR(1 as _)).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class,
            w!("BioIsland"),
            WS_POPUP,
            0,
            0,
            10,
            10,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("window");

        let d2d: ID2D1Factory =
            D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).expect("d2d");
        let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).expect("dwrite");
        let icon_font = pick_icon_font(&dw);

        let accent = sys::load_accent().unwrap_or(DEFAULT_ACCENT);
        let st = now_local();
        let shared = Arc::new(Mutex::new(media::Info::default()));
        let app = Box::new(App {
            hwnd,
            scale: 1.0,
            mon: RECT::default(),
            pos: sys::setting("pos").and_then(|v| {
                let (a, b) = v.split_once(',')?;
                Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
            }),
            isl_press: None,
            isl_drag: false,
            d2d,
            dw,
            rt: None,
            brush: None,
            round: None,
            fmts: HashMap::new(),
            icon_font,
            memdc: CreateCompatibleDC(None),
            dib: HBITMAP::default(),
            old_bmp: HGDIOBJ::default(),
            dib_w: 0,
            dib_h: 0,
            alpha: 1.0,
            exp: Spring::new(0.0, 230.0, 0.74, 0.0006),
            slide: Spring::new(0.0, 260.0, 0.85, 0.0006),
            pw: Spring::new(PILL_W_IDLE / 100.0, 200.0, 0.85, 0.0006),
            fade: 1.0,
            last_frame: Instant::now(),
            timer_ms: 0,
            hovering: false,
            tracking: false,
            hidden: false,
            view: View::Main,
            hover: Hit::None,
            hov_t: 1.0,
            hov_prev: Hit::None,
            hov_pt: 0.0,
            media_t: 0.0,
            hits: Vec::with_capacity(64),
            toast: None,
            media: shared.clone(),
            mi: media::Info::default(),
            art: None,
            art_ver: 0,
            cmd: None,
            cpu: 0.0,
            cpu_prev: sys::cpu_times(),
            cpu_hist: VecDeque::with_capacity(48),
            ram: 0.0,
            ram_used: 0.0,
            ram_total: 0.0,
            clips: Vec::new(),
            accent,
            hex: format!("{:06X}", accent),
            focus: Field::None,
            page: Spring::new(0.0, 260.0, 0.86, 0.0006),
            quotes: Arc::new(Mutex::new(quotes::initial())),
            q_order: Vec::new(),
            q_pos: 0,
            notes: sys::load_all_notes(),
            note_sel: 0,
            note_scroll: 0,
            notes_dirty: false,
            timer_total: 300,
            timer_left: 300.0,
            timer_end: None,
            timer_done: None,
            qr_text: String::new(),
            qr: None,
            pick_live: 0,
            picked: None,
            pick_hist: Vec::new(),
            job_kind: tools::JobKind::Mp3,
            job: Arc::new(Mutex::new(tools::JobState::Idle)),
            job_state: tools::JobState::Idle,
            devices: Arc::new(Mutex::new(Vec::new())),
            devs: Vec::new(),
            _batt_wake: None,
            rates: Arc::new(Mutex::new(currency::load_cache())),
            rates_busy: Arc::new(Mutex::new(false)),
            cur_rates: currency::Rates::default(),
            cur_amount: "1".into(),
            cur_from: sys::setting("cur_from").unwrap_or_else(|| "USD".into()),
            cur_to: sys::setting("cur_to").unwrap_or_else(|| "JOD".into()),
            cur_favs: sys::setting("cur_favs")
                .map(|s| s.split(',').filter(|c| c.len() == 3).map(String::from).collect())
                .unwrap_or_else(|| ["USD", "EUR", "JOD", "GBP", "SAR", "AED"].iter().map(|c| c.to_string()).collect()),
            cur_pick: None,
            cur_search: String::new(),
            cur_scroll: 0,
            markets: Arc::new(Mutex::new(markets::Board::default())),
            wx_st: Arc::new(Mutex::new(weather::load())),
            wx: weather::load(),
            wx_query: String::new(),
            wal_st: Arc::new(Mutex::new(wallet::State::default())),
            wal: wallet::State::default(),
            wal_addr: String::new(),
            board: markets::Board::default(),
            hide_mode: sys::setting("hide").as_deref() == Some("1"),
            shooting: false,
            btn_order: load_order("btn_order", BUTTONS.len()),
            tool_order: load_order("tool_order", pages::TOOLS.len()),
            press: None,
            drag: None,
            no_capture: sys::setting("nocapture").as_deref() == Some("1"),
            song_color: sys::setting("songcolor").as_deref() != Some("0"),
            song_acc: None,
            song_art_ver: u32::MAX,
            acc_shown: 0,
            acc_from: WHITE,
            acc_change: None,
            stashed: sys::setting("hide").as_deref() == Some("1"),
            drag_from: None,
            user_hidden: false,
            todos: sys::load_todos(),
            todo_in: String::new(),
            todo_scroll: 0,
            hi_sur: None,
            cal_y: st.0,
            cal_m: st.1,
            sel: None,
            t0: Instant::now(),
            last_trim: Instant::now(),
        });
        let p = Box::into_raw(app);
        APP.store(p, Ordering::Release);
        let a = &mut *p;
        a.cmd = Some(media::spawn(hwnd.0 as isize, WM_APP_MEDIA, shared));
        quotes::spawn_refresh(hwnd.0 as isize, WM_APP_QUOTES, a.quotes.clone());
        a._batt_wake = Some(battery::spawn(hwnd.0 as isize, WM_APP_BATT, a.devices.clone()));
        a.next_quote();
        a.update_monitor();
        a.sample_stats();
        if let Some(t) = sys::clipboard_text(hwnd) {
            a.push_clip(t);
        }
        let _ = AddClipboardFormatListener(hwnd);
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
        a.add_tray();
        // global F9 to hide / show; fails quietly if another app already owns F9
        let _ = RegisterHotKey(Some(hwnd), 1, MOD_NOREPEAT, VK_F9.0 as u32);
        // Ctrl+PrtScn: screenshot an area from anywhere
        let _ = RegisterHotKey(Some(hwnd), 2, MOD_CONTROL | MOD_NOREPEAT, VK_SNAPSHOT.0 as u32);
        a.apply_no_capture();
        a.acc_shown = a.accent_rgb();
        SetTimer(Some(hwnd), T_TICK, 1000, None);
        a.render();
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

        // While something animates we render once per display refresh (DwmFlush waits
        // for the next vblank), which is what makes the motion smooth. When nothing
        // moves we sleep in GetMessage and use no CPU at all.
        let mut msg = MSG::default();
        let mut was_animating = false;
        let mut pacer = tools::FramePacer::new();
        loop {
            let animating = a.animating() && !a.hidden;
            if animating {
                if !was_animating {
                    a.last_frame = Instant::now();
                }
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        return;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                a.frame();
                if tools::picking() {
                    // the color picker always runs at 120 fps, whatever the screen's refresh rate
                    pacer.wait_120();
                } else if DwmFlush().is_err() {
                    std::thread::sleep(std::time::Duration::from_millis(8));
                }
            } else {
                if !GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            was_animating = animating;
        }
    }
}

fn now_local() -> (i32, u32, u32, u32) {
    let st = unsafe { GetLocalTime() };
    (st.wYear as i32, st.wMonth as u32, st.wDay as u32, st.wDayOfWeek as u32)
}

pub(crate) fn pick_icon_font(dw: &IDWriteFactory) -> HSTRING {
    unsafe {
        let mut coll = None;
        if dw.GetSystemFontCollection(&mut coll, false).is_ok() {
            if let Some(c) = coll {
                let mut idx = 0u32;
                let mut exists = BOOL(0);
                if c.FindFamilyName(w!("Segoe Fluent Icons"), &mut idx, &mut exists).is_ok() && exists.as_bool() {
                    return HSTRING::from("Segoe Fluent Icons");
                }
            }
        }
    }
    HSTRING::from("Segoe MDL2 Assets")
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let p = APP.load(Ordering::Acquire);
    if p.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    let a = unsafe { &mut *p };
    if msg != 0 && msg == TASKBAR_CREATED.load(Ordering::Relaxed) {
        // Explorer restarted: put the tray icon back
        a.add_tray();
        return LRESULT(0);
    }
    unsafe {
        match msg {
            WM_TIMER => {
                match wp.0 {
                    T_ANIM => a.frame(),
                    T_TICK => a.tick(),
                    T_COLLAPSE => {
                        let _ = KillTimer(Some(hwnd), T_COLLAPSE);
                        if !a.hovering && a.focus == Field::None && !tools::picking() {
                            a.set_expanded(false);
                        }
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_HOTKEY if wp.0 == 2 => {
                a.start_shot(snip::Mode::Area);
                LRESULT(0)
            }
            WM_APP_SHOT => {
                a.shooting = false;
                let hide = (a.user_hidden && !a.slide.moving()) || sys::fullscreen_app_active(a.hwnd);
                a.apply_hidden(hide);
                LRESULT(0)
            }
            WM_HOTKEY => {
                a.toggle_user_hidden();
                LRESULT(0)
            }
            WM_APP_TRAY => {
                match (lp.0 & 0xFFFF) as u32 {
                    WM_LBUTTONUP => a.toggle_user_hidden(),
                    WM_RBUTTONUP | WM_CONTEXTMENU => a.context_menu(),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN if !a.stashed => {
                let (x, y) = a.pt(lp);
                let h = a.hit_at(x, y);
                if matches!(h, Hit::Button(_) | Hit::Tool(_)) {
                    a.press = Some((h, x, y));
                    SetCapture(hwnd);
                } else if h == Hit::None {
                    // empty spot: hold and drag to move the island
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    a.isl_press = Some((pt, a.anchor()));
                    SetCapture(hwnd);
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                if a.stashed {
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    a.drag_from = Some(pt.y);
                    SetCapture(hwnd);
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE if a.stashed => {
                if let Some(y0) = a.drag_from {
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    if (pt.y - y0) as f32 > PULL * a.scale / UI_SCALE {
                        a.drag_from = None;
                        let _ = ReleaseCapture();
                        a.reveal();
                    }
                }
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                a.drag_from = None;
                a.end_drag();
                a.island_drag_end();
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                if !a.tracking {
                    let mut t = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut t);
                    a.tracking = true;
                }
                a.hovering = true;
                let _ = KillTimer(Some(hwnd), T_COLLAPSE);
                if a.isl_press.is_some() {
                    a.island_drag_move();
                    return LRESULT(0);
                }
                if a.press.is_some() || a.drag.is_some() {
                    let (x, y) = a.pt(lp);
                    a.drag_move(x, y);
                    return LRESULT(0);
                }
                if a.exp.target < 1.0 {
                    a.set_expanded(true);
                }
                let (x, y) = a.pt(lp);
                let h = a.hit_at(x, y);
                if h != a.hover {
                    a.set_hover(h);
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                a.tracking = false;
                a.hovering = false;
                a.set_hover(Hit::None);
                SetTimer(Some(hwnd), T_COLLAPSE, 300, None);
                a.render();
                LRESULT(0)
            }
            WM_LBUTTONUP if a.stashed => {
                a.drag_from = None;
                let _ = ReleaseCapture();
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let was_drag = a.drag.is_some() || a.isl_drag;
                a.island_drag_end();
                a.press = None;
                if GetCapture() == hwnd {
                    let _ = ReleaseCapture();
                }
                a.end_drag();
                if !was_drag {
                    let (x, y) = a.pt(lp);
                    let h = a.hit_at(x, y);
                    a.click(h);
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let d = ((wp.0 >> 16) & 0xFFFF) as u16 as i16;
                let step = if d > 0 { -1 } else { 1 };
                match a.view {
                    View::Currency if a.cur_pick.is_some() => {
                        a.cur_scroll = (a.cur_scroll as i32 + step).max(0) as usize;
                        a.render();
                    }
                    View::Main => {
                        a.page.set(if step > 0 { 1.0 } else { 0.0 }, 0.86);
                        a.kick();
                    }
                    View::Month => a.click(if step < 0 { Hit::Prev } else { Hit::Next }),
                    View::Year => a.click(if step < 0 { Hit::Prev } else { Hit::Next }),
                    View::Notes => {
                        let max = a.notes.len().saturating_sub(4);
                        a.note_scroll = (a.note_scroll as i32 + step).clamp(0, max as i32) as usize;
                        a.render();
                    }
                    View::Todo => {
                        let max = a.todos.len().saturating_sub(10).div_ceil(5);
                        a.todo_scroll = (a.todo_scroll as i32 + step).clamp(0, max as i32) as usize;
                        a.render();
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                a.context_menu();
                LRESULT(0)
            }
            WM_CHAR => {
                if a.focus != Field::None {
                    a.on_char(wp.0 as u32);
                }
                LRESULT(0)
            }
            WM_ACTIVATE => {
                if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE && a.focus != Field::None {
                    a.blur();
                }
                LRESULT(0)
            }
            WM_CLIPBOARDUPDATE => {
                if let Some(t) = sys::clipboard_text(hwnd) {
                    a.push_clip(t);
                    if a.exp.p > 0.5 {
                        a.render();
                    }
                }
                LRESULT(0)
            }
            WM_APP_QUOTES => {
                a.q_order.clear();
                a.next_quote();
                if a.exp.p > 0.5 {
                    a.render();
                }
                LRESULT(0)
            }
            WM_APP_BATT => {
                if let Ok(g) = a.devices.lock() {
                    a.devs = g.clone();
                }
                if a.exp.p > 0.5 {
                    a.render();
                }
                LRESULT(0)
            }
            WM_APP_JOB => {
                let st = a.job.lock().map(|g| g.clone()).unwrap_or(tools::JobState::Idle);
                if let tools::JobState::Done(_, m) = &st {
                    if !matches!(a.job_state, tools::JobState::Done(..)) {
                        let m = m.clone();
                        a.toast(&m);
                    }
                }
                a.job_state = st;
                a.render();
                LRESULT(0)
            }
            WM_APP_WX => {
                if let Ok(g) = a.wx_st.lock() {
                    a.wx = g.clone();
                }
                if a.exp.p > 0.5 {
                    a.render();
                }
                LRESULT(0)
            }
            WM_APP_WALLET => {
                if let Ok(g) = a.wal_st.lock() {
                    a.wal = g.clone();
                }
                if a.exp.p > 0.5 {
                    a.render();
                }
                LRESULT(0)
            }
            WM_APP_MARKETS => {
                if let Ok(g) = a.markets.lock() {
                    a.board = g.clone();
                }
                if a.exp.p > 0.5 {
                    a.render();
                }
                LRESULT(0)
            }
            WM_APP_RATES => {
                if let Ok(g) = a.rates.lock() {
                    a.cur_rates = g.clone();
                }
                a.render();
                LRESULT(0)
            }
            WM_APP_PICK => {
                a.finish_pick(wp.0 == 1);
                LRESULT(0)
            }
            WM_MOUSEHWHEEL => {
                let d = ((wp.0 >> 16) & 0xFFFF) as u16 as i16;
                if a.view == View::Main {
                    a.page.set(if d > 0 { 1.0 } else { 0.0 }, 0.86);
                    a.kick();
                }
                LRESULT(0)
            }
            WM_APP_MEDIA => {
                a.media_changed();
                LRESULT(0)
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SETTINGCHANGE => {
                a.update_monitor();
                a.render();
                LRESULT(0)
            }
            WM_MOUSEACTIVATE => {
                if a.focus != Field::None {
                    LRESULT(MA_ACTIVATE as isize)
                } else {
                    LRESULT(MA_NOACTIVATE as isize)
                }
            }
            WM_DESTROY => {
                a.remove_tray();
                tools::stop_pick();
                a.save_note();
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

impl App {
    fn pt(&self, lp: LPARAM) -> (f32, f32) {
        let x = (lp.0 & 0xFFFF) as u16 as i16 as f32;
        let y = ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as f32;
        (x / self.scale, y / self.scale)
    }

    fn hit_at(&self, x: f32, y: f32) -> Hit {
        for (r, h) in self.hits.iter().rev() {
            if r.has(x, y) {
                return *h;
            }
        }
        Hit::None
    }

    fn update_monitor(&mut self) {
        unsafe {
            let mon = match self.pos {
                Some((x, y)) => MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST),
                None => MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY),
            };
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(mon, &mut mi);
            self.mon = mi.rcMonitor;
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let s = dx as f32 / 96.0 * UI_SCALE;
            if (s - self.scale).abs() > 0.001 || self.rt.is_none() {
                self.scale = s;
                self.rt = None;
                self.brush = None;
                self.art = None;
                self.art_ver = self.art_ver.wrapping_sub(1); // force art rebuild
            }
        }
    }

    // ---------- state changes ----------

    fn set_expanded(&mut self, on: bool) {
        if on && self.exp.target < 0.5 && self.exp.p < 0.3 {
            self.next_quote();
            // prices are only fetched while you look at the island, at most every 5 minutes
            markets::refresh(false, self.hwnd.0 as isize, WM_APP_MARKETS, self.markets.clone());
            if self.wx.place.is_some() && self.wx.fetched.map_or(true, |t| t.elapsed().as_secs() > 15 * 60) {
                weather::fetch(self.hwnd.0 as isize, WM_APP_WX, self.wx_st.clone());
            }
        }
        if on {
            self.exp.set(1.0, 0.72);
        } else {
            self.exp.set(0.0, 0.92);
        }
        self.kick();
    }

    fn kick(&mut self) {
        self.update_timer();
        if !self.animating() {
            self.render();
        }
    }

    fn animating(&self) -> bool {
        self.exp.moving()
            || self.slide.moving()
            || self.page.moving()
            || tools::picking()
            || (self.timer_flashing() && self.timer_end.is_none())
            || self.pw.moving()
            || self.fade < 1.0
            || (self.hov_t < 1.0 && self.hover != Hit::None)
            || (self.hov_pt > 0.0 && self.hov_prev != Hit::None)
            || (self.media_t - self.media_target()).abs() > 0.0
            || self.acc_fading()
    }

    /// The media card stays highlighted while the cursor is on any of its controls.
    fn media_target(&self) -> f32 {
        if matches!(self.hover, Hit::MediaTile | Hit::MediaPlay | Hit::MediaPrev | Hit::MediaNext) {
            1.0
        } else {
            0.0
        }
    }

    fn set_hover(&mut self, h: Hit) {
        if h == self.hover {
            return;
        }
        let (old, old_t, prev, prev_t) = (self.hover, self.hov_t, self.hov_prev, self.hov_pt);
        self.hover = h;
        // re-entering something that is still fading out continues from where it is
        self.hov_t = if h == prev { prev_t } else { 0.0 };
        self.hov_prev = old;
        self.hov_pt = if old == Hit::None { 0.0 } else { old_t };
        self.kick();
    }

    fn wave_active(&self) -> bool {
        !self.stashed
            && self.mi.has && self.mi.playing && !self.hidden && (self.exp.p < 0.3 || self.view == View::Main)
    }

    fn update_timer(&mut self) {
        let want = if self.animating() {
            0 // the vsync loop in main() drives frames
        } else if self.wave_active() {
            50
        } else {
            0
        };
        if want != self.timer_ms {
            unsafe {
                if want == 0 {
                    let _ = KillTimer(Some(self.hwnd), T_ANIM);
                } else {
                    SetTimer(Some(self.hwnd), T_ANIM, want, None);
                }
            }
            self.timer_ms = want;
        }
    }

    fn frame(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last_frame).as_secs_f32().min(0.05);
        self.last_frame = now;
        let was_moving = self.exp.moving();
        self.exp.step(dt);
        self.slide.step(dt);
        self.page.step(dt);
        if tools::picking() {
            self.pick_live = tools::pixel_under_cursor();
        }
        if self.user_hidden && !self.slide.moving() {
            // finished swiping up: actually hide the window
            self.apply_hidden(true);
            return;
        }
        self.pw.step(dt);
        if self.fade < 1.0 {
            self.fade = (self.fade + dt / 0.2).min(1.0);
        }
        self.hov_t = (self.hov_t + dt / 0.16).min(1.0);
        self.hov_pt = (self.hov_pt - dt / 0.16).max(0.0);
        let mt = self.media_target();
        self.media_t = if mt > self.media_t { (self.media_t + dt / 0.16).min(mt) } else { (self.media_t - dt / 0.16).max(mt) };
        if was_moving && !self.exp.moving() && self.exp.target == 0.0 {
            // fully collapsed: reset to the home view and hand memory back to Windows
            self.view = View::Main;
            self.set_hover(Hit::None);
            if self.hide_mode {
                self.stashed = true;
            }
            self.cal_y = now_local().0;
            self.cal_m = now_local().1;
            if self.last_trim.elapsed().as_secs() > 20 {
                self.last_trim = Instant::now();
                unsafe {
                    let _ = EmptyWorkingSet(GetCurrentProcess());
                }
            }
        }
        self.render();
        self.update_timer();
    }

    fn apply_hidden(&mut self, hide: bool) {
        if hide == self.hidden {
            return;
        }
        self.hidden = hide;
        unsafe {
            let _ = ShowWindow(self.hwnd, if hide { SW_HIDE } else { SW_SHOWNOACTIVATE });
        }
        if hide {
            if self.focus != Field::None {
                self.blur();
            }
            // close it instantly so it comes back as the resting pill
            self.exp = Spring::new(0.0, 230.0, 0.74, 0.0006);
            self.hovering = false;
            self.tracking = false;
            self.hover = Hit::None;
            self.view = View::Main;
            if self.hide_mode {
                self.stashed = true;
            }
        } else {
            self.render();
        }
        self.update_timer();
    }

    fn tick(&mut self) {
        self.sample_stats();
        self.tools_tick();
        let fs = (self.user_hidden && !self.slide.moving()) || sys::fullscreen_app_active(self.hwnd);
        if !self.shooting {
            self.apply_hidden(fs);
        }
        if !self.hidden {
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                );
            }
            if !self.animating() && (self.exp.p > 0.5 || self.timer_end.is_some()) {
                self.render();
            }
        }
        if let Some((_, t)) = &self.toast {
            if t.elapsed().as_secs_f32() > 2.2 {
                self.toast = None;
            }
        }
    }

    fn sample_stats(&mut self) {
        let (idle, total) = sys::cpu_times();
        let (pi, pt) = self.cpu_prev;
        if total > pt {
            let busy = 1.0 - (idle.saturating_sub(pi)) as f32 / (total - pt) as f32;
            self.cpu = (busy * 100.0).clamp(0.0, 100.0);
        }
        self.cpu_prev = (idle, total);
        if self.cpu_hist.len() >= 40 {
            self.cpu_hist.pop_front();
        }
        self.cpu_hist.push_back(self.cpu);
        let (r, u, t) = sys::ram();
        self.ram = r;
        self.ram_used = u;
        self.ram_total = t;
    }

    fn push_clip(&mut self, t: String) {
        if t.trim().is_empty() {
            return;
        }
        if let Some(i) = self.clips.iter().position(|c| *c == t) {
            let v = self.clips.remove(i);
            self.clips.insert(0, v);
        } else {
            self.clips.insert(0, t);
            self.clips.truncate(25);
        }
    }

    fn media_changed(&mut self) {
        if let Ok(g) = self.media.lock() {
            self.mi = g.clone();
        }
        if self.mi.art_ver != self.song_art_ver {
            self.song_art_ver = self.mi.art_ver;
            self.song_acc = self.mi.art.as_ref().and_then(|px| media::art_color(px));
        }
        self.retarget_acc();
        let target = if self.mi.has { PILL_W_MEDIA } else { PILL_W_IDLE } / 100.0;
        if (self.pw.target - target).abs() > 0.001 {
            self.pw.set(target, 0.8);
        }
        self.kick();
    }

    fn toast(&mut self, s: &str) {
        self.toast = Some((s.to_string(), Instant::now()));
    }

    fn go(&mut self, v: View) {
        if self.view != v {
            self.view = v;
            self.fade = 0.0;
            self.hover = Hit::None;
            self.hov_prev = Hit::None;
        }
    }

    fn click(&mut self, h: Hit) {
        let send = |a: &App, c: media::Cmd| {
            if let Some(tx) = &a.cmd {
                let _ = tx.send(c);
            }
        };
        match h {
            Hit::None => return,
            Hit::MediaPlay => {
                send(self, media::Cmd::Toggle);
                self.mi.playing = !self.mi.playing; // optimistic, the worker confirms
            }
            Hit::MediaPrev => send(self, media::Cmd::Prev),
            Hit::MediaNext => send(self, media::Cmd::Next),
            Hit::MediaTile => {}
            Hit::CalTile => {
                let (y, m, _, _) = now_local();
                self.cal_y = y;
                self.cal_m = m;
                self.go(View::Month);
            }
            Hit::ClipTile => self.go(View::Clip),
            Hit::StatsTile => sys::launch("taskmgr.exe"),
            Hit::Button(i) => match i {
                0 => self.go(View::Todo),
                1 => self.go(View::Shot),
                2 => {
                    self.hex = format!("{:06X}", self.accent);
                    self.go(View::Color);
                }
                3 => sys::launch("calc.exe"),
                4 => sys::launch("explorer.exe"),
                5 => sys::launch("taskmgr.exe"),
                6 => sys::launch("ms-settings:"),
                7 => unsafe {
                    let _ = LockWorkStation();
                },
                _ => {}
            },
            Hit::Back => {
                if self.view == View::Year {
                    self.go(View::Month);
                } else {
                    if self.focus != Field::None {
                        self.blur();
                    }
                    if tools::picking() {
                        tools::stop_pick();
                    }
                    self.go(View::Main);
                }
            }
            Hit::Prev | Hit::Next => {
                let d = if h == Hit::Prev { -1 } else { 1 };
                if self.view == View::Year {
                    self.cal_y += d;
                } else {
                    let (y, m) = cal::add_months(self.cal_y, self.cal_m, d);
                    self.cal_y = y;
                    self.cal_m = m;
                }
            }
            Hit::Title => {
                if self.view == View::Month {
                    self.go(View::Year)
                }
            }
            Hit::Today => {
                let (y, m, d, _) = now_local();
                self.cal_y = y;
                self.cal_m = m;
                self.sel = Some((y, m, d));
                self.go(View::Month);
            }
            Hit::Day(y, m, d) => {
                self.sel = Some((y, m, d));
                self.cal_y = y;
                self.cal_m = m;
            }
            Hit::Month(m) => {
                self.cal_m = m;
                self.go(View::Month);
            }
            Hit::ClipItem(i) => {
                if let Some(t) = self.clips.get(i).cloned() {
                    if sys::set_clipboard_text(self.hwnd, &t) {
                        self.push_clip(t);
                        self.toast("Copied to clipboard");
                    }
                }
            }
            Hit::ClipClear => {
                self.clips.clear();
                self.toast("Clipboard history cleared");
            }
            Hit::Swatch(i) => self.apply_accent(PRESETS[i]),
            Hit::HexBox => self.focus_on(Field::Hex),
            Hit::HexApply => match sys::parse_hex(&self.hex) {
                Some(c) => {
                    self.apply_accent(c);
                    self.blur();
                }
                None => self.toast("Use 6 hex digits, like 4F7FD9"),
            },
            Hit::HexReset => self.apply_accent(DEFAULT_ACCENT),
            Hit::TodoBox => self.focus_on(Field::Todo),
            Hit::TodoAdd => {
                if self.todo_in.trim().is_empty() {
                    self.focus_on(Field::Todo);
                } else {
                    self.add_todo();
                }
            }
            Hit::TodoItem(i) => {
                if let Some(t) = self.todos.get_mut(i) {
                    t.0 = !t.0;
                    sys::save_todos(&self.todos);
                }
            }
            Hit::TodoDel(i) => {
                if i < self.todos.len() {
                    self.todos.remove(i);
                    sys::save_todos(&self.todos);
                    self.set_hover(Hit::None);
                }
            }
            Hit::TodoClearDone => {
                self.todos.retain(|t| !t.0);
                sys::save_todos(&self.todos);
                self.todo_scroll = 0;
            }
            other => self.click_tools(other),
        }
        self.kick();
    }

    fn apply_accent(&mut self, c: u32) {
        self.accent = c & 0xFFFFFF;
        self.hex = format!("{:06X}", self.accent);
        sys::save_accent(self.accent);
        self.retarget_acc();
        if self.accent_rgb() != self.accent {
            self.toast("Saved. The song's cover color shows while music plays (right-click to turn off)");
        } else {
            self.toast(&format!("Accent set to #{:06X}", self.accent));
        }
    }

    fn focus_on(&mut self, f: Field) {
        unsafe {
            let ex = GetWindowLongW(self.hwnd, GWL_EXSTYLE);
            SetWindowLongW(self.hwnd, GWL_EXSTYLE, ex & !(WS_EX_NOACTIVATE.0 as i32));
            self.focus = f;
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.hwnd));
        }
    }

    fn blur(&mut self) {
        if self.focus == Field::None {
            return;
        }
        self.focus = Field::None;
        unsafe {
            let ex = GetWindowLongW(self.hwnd, GWL_EXSTYLE);
            SetWindowLongW(self.hwnd, GWL_EXSTYLE, ex | WS_EX_NOACTIVATE.0 as i32);
        }
        if !self.hovering {
            unsafe {
                SetTimer(Some(self.hwnd), T_COLLAPSE, 300, None);
            }
        }
        self.render();
    }

    fn on_char(&mut self, c: u32) {
        if matches!(self.focus, Field::Notes | Field::Qr | Field::City | Field::Wallet) {
            self.tools_char(c);
            return;
        }
        if matches!(self.focus, Field::Amount | Field::CurSearch) {
            self.currency_char(c);
            return;
        }
        if self.focus == Field::Todo {
            self.todo_char(c);
            return;
        }
        match c {
            8 => {
                self.hex.pop();
            }
            13 => {
                self.click(Hit::HexApply);
                return;
            }
            27 => {
                self.hex = format!("{:06X}", self.accent);
                self.blur();
                return;
            }
            22 => {
                // Ctrl+V
                if let Some(t) = sys::clipboard_text(self.hwnd) {
                    self.hex = t.chars().filter(|c| c.is_ascii_hexdigit()).take(6).collect::<String>().to_uppercase();
                }
            }
            _ => {
                if let Some(ch) = char::from_u32(c) {
                    if ch.is_ascii_hexdigit() && self.hex.len() < 6 {
                        self.hex.push(ch.to_ascii_uppercase());
                    }
                }
            }
        }
        self.render();
    }

    fn add_todo(&mut self) {
        let t = self.todo_in.trim().to_string();
        if t.is_empty() {
            return;
        }
        self.todos.insert(0, (false, t));
        self.todo_in.clear();
        self.todo_scroll = 0;
        sys::save_todos(&self.todos);
    }

    fn todo_char(&mut self, c: u32) {
        match c {
            8 => {
                self.todo_in.pop();
            }
            13 => self.add_todo(),
            27 => {
                self.blur();
                return;
            }
            22 => {
                if let Some(t) = sys::clipboard_text(self.hwnd) {
                    let line = t.lines().next().unwrap_or("").trim().to_string();
                    for ch in line.chars() {
                        if self.todo_in.chars().count() < 150 {
                            self.todo_in.push(ch);
                        }
                    }
                }
            }
            0xD800..=0xDBFF => {
                self.hi_sur = Some(c as u16);
                return;
            }
            0xDC00..=0xDFFF => {
                if let Some(hi) = self.hi_sur.take() {
                    if let Some(Ok(ch)) = char::decode_utf16([hi, c as u16]).next() {
                        if self.todo_in.chars().count() < 150 {
                            self.todo_in.push(ch);
                        }
                    }
                }
            }
            _ if c < 32 || c == 127 => return,
            _ => {
                if let Some(ch) = char::from_u32(c) {
                    if self.todo_in.chars().count() < 150 {
                        self.todo_in.push(ch);
                    }
                }
            }
        }
        self.render();
    }

    /// F9 / tray click: swipe the island up out of sight, or back down.
    fn toggle_user_hidden(&mut self) {
        self.user_hidden = !self.user_hidden;
        if self.user_hidden {
            self.slide.set(1.0, 1.0);
            self.kick();
        } else {
            self.slide.p = 1.0;
            self.slide.v = 0.0;
            self.slide.set(0.0, 0.8);
            if self.hide_mode && self.stashed {
                self.stashed = false;
            }
            self.apply_hidden(sys::fullscreen_app_active(self.hwnd));
            self.kick();
        }
    }

    /// Where a dragged button is drawn, or None if `item` isn't being dragged.
    pub fn drag_x(&mut self, row: Row, item: usize, x0: f32, stride: f32, n: usize) -> Option<f32> {
        let d = self.drag.as_mut()?;
        if d.row != row {
            return None;
        }
        d.x0 = x0;
        d.stride = stride;
        if d.item != item {
            return None;
        }
        Some((d.x - d.grab).clamp(x0, x0 + (n as f32 - 1.0) * stride))
    }

    fn drag_move(&mut self, x: f32, y: f32) {
        if let Some((h, px, py)) = self.press {
            if (x - px).abs() > 6.0 || (y - py).abs() > 6.0 {
                // turned into a drag: remember where in the button it was grabbed
                let r = self.hits.iter().find(|(_, hh)| *hh == h).map(|(r, _)| *r);
                let (row, item) = match h {
                    Hit::Tool(i) => (Row::Tools, i),
                    Hit::Button(i) => (Row::Home, i),
                    _ => return,
                };
                let grab = r.map_or(0.0, |r| px - r.x);
                self.press = None;
                self.drag = Some(Drag { row, item, grab, x, x0: 0.0, stride: 0.0 });
                self.set_hover(Hit::None);
            }
        }
        let Some(d) = self.drag.as_mut() else { return };
        d.x = x;
        if d.stride > 0.0 {
            let d = *d;
            let order = if d.row == Row::Home { &mut self.btn_order } else { &mut self.tool_order };
            let n = order.len();
            let slot = (((x - d.grab - d.x0) / d.stride) + 0.5).floor().clamp(0.0, n as f32 - 1.0) as usize;
            if let Some(cur) = order.iter().position(|&i| i == d.item) {
                if cur != slot {
                    let it = order.remove(cur);
                    order.insert(slot, it);
                }
            }
        }
        self.render();
    }

    fn end_drag(&mut self) {
        self.press = None;
        if let Some(d) = self.drag.take() {
            let (key, order) = if d.row == Row::Home { ("btn_order", &self.btn_order) } else { ("tool_order", &self.tool_order) };
            let s: Vec<String> = order.iter().map(|i| i.to_string()).collect();
            sys::set_setting(key, &s.join(","));
            self.render();
        }
    }

    /// Top-center point of the island in screen pixels.
    fn anchor(&self) -> (i32, i32) {
        self.pos.unwrap_or(((self.mon.left + self.mon.right) / 2, self.mon.top))
    }

    /// Drag the island by its background; returns true while it's being moved.
    fn island_drag_move(&mut self) -> bool {
        let Some((p0, a0)) = self.isl_press else { return false };
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        let (dx, dy) = (pt.x - p0.x, pt.y - p0.y);
        if !self.isl_drag && dx.abs().max(dy.abs()) < 6 {
            return false;
        }
        self.isl_drag = true;
        let mut np = (a0.0 + dx, a0.1 + dy);
        // snap back to the exact top center when dropped close to it
        let (old_mon, old_scale) = (self.mon, self.scale);
        self.pos = Some(np);
        self.update_monitor();
        let mid = (self.mon.left + self.mon.right) / 2;
        if (np.0 - mid).abs() < 24 && (np.1 - self.mon.top).abs() < 24 {
            np = (mid, self.mon.top);
            self.pos = Some(np);
        }
        if self.mon != old_mon || (self.scale - old_scale).abs() > 0.001 {
            self.fmts.clear();
        }
        self.render();
        true
    }

    fn island_drag_end(&mut self) -> bool {
        let was = self.isl_drag;
        self.isl_press = None;
        self.isl_drag = false;
        if was {
            if let Some((x, y)) = self.pos {
                let mid = (self.mon.left + self.mon.right) / 2;
                if x == mid && y == self.mon.top {
                    self.pos = None;
                    sys::set_setting("pos", "");
                } else {
                    sys::set_setting("pos", &format!("{},{}", x, y));
                }
            }
        }
        was
    }

    /// Take a screenshot with the island out of the way.
    pub fn start_shot(&mut self, mode: snip::Mode) {
        self.shooting = true;
        self.apply_hidden(true);
        snip::capture(mode, self.hwnd.0 as isize, WM_APP_SHOT, self.accent_rgb());
    }

    /// The accent as 0xRRGGBB, for windows that draw it themselves.
    pub fn accent_rgb(&self) -> u32 {
        match self.song_acc {
            Some(c) if self.song_color && self.mi.has => c,
            _ => self.accent,
        }
    }

    /// Screen shares and recorders (OBS, Teams, Zoom, Discord) skip the island while
    /// this is on; you still see it. Needs Windows 10 version 2004 or newer.
    fn apply_no_capture(&mut self) {
        snip::NO_CAPTURE.store(self.no_capture, Ordering::Relaxed);
        unsafe {
            let ok = SetWindowDisplayAffinity(self.hwnd, if self.no_capture { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE }).is_ok();
            if self.no_capture && !ok {
                self.toast("This version of Windows can't hide BioIsland from recordings");
            }
        }
    }

    fn tray_data(&self) -> NOTIFYICONDATAW {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_APP_TRAY,
            ..Default::default()
        };
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let cx = GetSystemMetrics(SM_CXSMICON);
            if let Ok(h) = LoadImageW(Some(hinst.into()), PCWSTR(1 as _), IMAGE_ICON, cx, cx, LR_DEFAULTCOLOR) {
                nid.hIcon = HICON(h.0);
            }
        }
        let tip: Vec<u16> = "BioIsland  (F9 to hide / show)".encode_utf16().collect();
        nid.szTip[..tip.len()].copy_from_slice(&tip);
        nid
    }

    fn add_tray(&mut self) {
        let nid = self.tray_data();
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        }
    }

    fn remove_tray(&mut self) {
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            ..Default::default()
        };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        }
    }

    /// Hide mode: the island was pulled down, so show it and open it.
    fn reveal(&mut self) {
        self.stashed = false;
        self.exp.p = 0.0;
        self.exp.v = 0.0;
        self.set_expanded(true);
        // if the cursor never lands on the panel, close it again shortly
        unsafe {
            SetTimer(Some(self.hwnd), T_COLLAPSE, 1500, None);
        }
    }

    fn render_strip(&mut self) {
        let pxw = (STRIP_W * self.scale) as i32;
        let pxh = 3;
        if !self.ensure_target(pxw, pxh) {
            return;
        }
        unsafe {
            let rt = self.rt().clone();
            if rt.BindDC(self.memdc, &RECT { left: 0, top: 0, right: pxw, bottom: pxh }).is_err() {
                self.rt = None;
                return;
            }
            rt.BeginDraw();
            // alpha of 1/255: invisible, but still catches the mouse
            rt.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 / 255.0 }));
            if rt.EndDraw(None, None).is_err() {
                self.rt = None;
                return;
            }
            let x = (self.anchor().0 - pxw / 2).clamp(self.mon.left, (self.mon.right - pxw).max(self.mon.left));
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&POINT { x, y: self.mon.top }),
                Some(&SIZE { cx: pxw, cy: pxh }),
                Some(self.memdc),
                Some(&POINT { x: 0, y: 0 }),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }

    fn context_menu(&mut self) {
        unsafe {
            let Ok(m) = CreatePopupMenu() else { return };
            let show_txt = if self.user_hidden { w!("Show BioIsland\tF9") } else { w!("Hide BioIsland\tF9") };
            let _ = AppendMenuW(m, MF_STRING, ID_SHOW, show_txt);
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
            let hf = if self.hide_mode { MF_STRING | MF_CHECKED } else { MF_STRING };
            let _ = AppendMenuW(m, hf, ID_HIDE, w!("Hide until pulled down from the top"));
            let flags = if sys::startup_enabled() { MF_STRING | MF_CHECKED } else { MF_STRING };
            let _ = AppendMenuW(m, flags, ID_STARTUP, w!("Start with Windows"));
            let nc = if self.no_capture { MF_STRING | MF_CHECKED } else { MF_STRING };
            let _ = AppendMenuW(m, nc, ID_NOCAP, w!("Hide from screen shares and recordings"));
            let rp = if self.pos.is_some() { MF_STRING } else { MF_STRING | MF_GRAYED };
            let _ = AppendMenuW(m, rp, ID_RESETPOS, w!("Move back to the top center"));
            let sc = if self.song_color { MF_STRING | MF_CHECKED } else { MF_STRING };
            let _ = AppendMenuW(m, sc, ID_SONGCOL, w!("Match the accent to the song's cover"));
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(m, MF_STRING, ID_SHOT, w!("Screenshot an area\tCtrl+PrtScn"));
            let _ = AppendMenuW(m, MF_STRING, ID_EDIT, w!("Edit a picture…"));
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(m, MF_STRING | MF_GRAYED, 0, w!("Tip: press F9 to hide or show"));
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(m, MF_STRING, ID_QUIT, w!("Quit BioIsland"));
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let id = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, None, self.hwnd, None);
            let _ = DestroyMenu(m);
            match id.0 as usize {
                ID_STARTUP => sys::set_startup(!sys::startup_enabled()),
                ID_SHOW => self.toggle_user_hidden(),
                ID_HIDE => {
                    self.hide_mode = !self.hide_mode;
                    sys::set_setting("hide", if self.hide_mode { "1" } else { "0" });
                    if self.hide_mode {
                        if self.exp.target == 0.0 && !self.exp.moving() {
                            self.stashed = true;
                            self.render();
                        } else if !self.hovering {
                            self.set_expanded(false);
                            SetTimer(Some(self.hwnd), T_COLLAPSE, 300, None);
                        }
                    } else {
                        self.stashed = false;
                        self.render();
                    }
                }
                ID_QUIT => {
                    let _ = DestroyWindow(self.hwnd);
                }
                ID_SHOT => self.start_shot(snip::Mode::Area),
                ID_EDIT => snip::open_picture(self.accent_rgb()),
                ID_RESETPOS => {
                    self.pos = None;
                    sys::set_setting("pos", "");
                    self.update_monitor();
                    self.fmts.clear();
                    self.render();
                }
                ID_SONGCOL => {
                    self.song_color = !self.song_color;
                    sys::set_setting("songcolor", if self.song_color { "1" } else { "0" });
                    self.retarget_acc();
                    self.kick();
                }
                ID_NOCAP => {
                    self.no_capture = !self.no_capture;
                    sys::set_setting("nocapture", if self.no_capture { "1" } else { "0" });
                    self.apply_no_capture();
                }
                _ => {}
            }
        }
    }

    // ---------- drawing primitives ----------

    fn rt(&self) -> &ID2D1DCRenderTarget {
        self.rt.as_ref().unwrap()
    }

    fn color(&self, c: Col) -> &ID2D1SolidColorBrush {
        let b = self.brush.as_ref().unwrap();
        unsafe {
            b.SetColor(&D2D1_COLOR_F { r: c.0, g: c.1, b: c.2, a: c.3 * self.alpha });
        }
        b
    }

    fn fill_rr(&self, r: R, rad: f32, c: Col) {
        let rr = D2D1_ROUNDED_RECT { rect: r.d2(), radiusX: rad, radiusY: rad };
        unsafe { self.rt().FillRoundedRectangle(&rr, self.color(c)) }
    }

    fn stroke_rr(&self, r: R, rad: f32, c: Col, w: f32) {
        let rr = D2D1_ROUNDED_RECT { rect: r.d2(), radiusX: rad, radiusY: rad };
        unsafe { self.rt().DrawRoundedRectangle(&rr, self.color(c), w, None) }
    }

    fn circle(&self, cx: f32, cy: f32, r: f32, c: Col) {
        let e = D2D1_ELLIPSE { point: Vector2 { x: cx, y: cy }, radiusX: r, radiusY: r };
        unsafe { self.rt().FillEllipse(&e, self.color(c)) }
    }

    fn ring(&self, cx: f32, cy: f32, r: f32, c: Col, w: f32) {
        let e = D2D1_ELLIPSE { point: Vector2 { x: cx, y: cy }, radiusX: r, radiusY: r };
        unsafe { self.rt().DrawEllipse(&e, self.color(c), w, None) }
    }

    /// align: 0 left, 1 center, 2 right; 10+ = the same but word-wrapped from the top.
    fn fmt(&mut self, size: f32, weight: i32, align: u8, icon: bool) -> IDWriteTextFormat {
        let key = ((size * 10.0) as u32, weight, align, icon);
        if let Some(f) = self.fmts.get(&key) {
            return f.clone();
        }
        unsafe {
            let fam = if icon { self.icon_font.clone() } else { HSTRING::from("Segoe UI Variable Text") };
            let f = self
                .dw
                .CreateTextFormat(
                    &fam,
                    None,
                    DWRITE_FONT_WEIGHT(weight),
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("en-us"),
                )
                .unwrap();
            let _ = f.SetTextAlignment(match align % 10 {
                1 => DWRITE_TEXT_ALIGNMENT_CENTER,
                2 => DWRITE_TEXT_ALIGNMENT_TRAILING,
                _ => DWRITE_TEXT_ALIGNMENT_LEADING,
            });
            if align >= 10 {
                let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
                let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
                self.fmts.insert(key, f.clone());
                return f;
            }
            let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            if let Ok(sign) = self.dw.CreateEllipsisTrimmingSign(&f) {
                let tr = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                let _ = f.SetTrimming(&tr, &sign);
            }
            self.fmts.insert(key, f.clone());
            f
        }
    }

    /// align: 0 left, 1 center, 2 right
    fn text(&mut self, s: &str, r: R, size: f32, weight: i32, c: Col, align: u8) {
        let f = self.fmt(size, weight, align, false);
        let ws = wide(s);
        unsafe {
            self.rt().DrawText(&ws, &f, &r.d2(), self.color(c), D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    fn icon(&mut self, ch: char, cx: f32, cy: f32, size: f32, c: Col) {
        let f = self.fmt(size, 400, 1, true);
        let mut b = [0u16; 2];
        let ws = ch.encode_utf16(&mut b);
        let r = R::new(cx - size, cy - size, size * 2.0, size * 2.0);
        unsafe {
            self.rt().DrawText(ws, &f, &r.d2(), self.color(c), D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    fn arc(&self, cx: f32, cy: f32, r: f32, frac: f32, c: Col, w: f32) {
        let frac = frac.clamp(0.0, 0.9999);
        if frac <= 0.001 {
            return;
        }
        unsafe {
            let Ok(g) = self.d2d.CreatePathGeometry() else { return };
            let Ok(sink) = g.Open() else { return };
            let a0 = -std::f32::consts::FRAC_PI_2;
            let a1 = a0 + frac * std::f32::consts::TAU;
            sink.BeginFigure(Vector2 { x: cx + r * a0.cos(), y: cy + r * a0.sin() }, D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: Vector2 { x: cx + r * a1.cos(), y: cy + r * a1.sin() },
                size: D2D_SIZE_F { width: r, height: r },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: if frac > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            let _ = sink.Close();
            self.rt().DrawGeometry(&g, self.color(c), w, self.round.as_ref());
        }
    }

    fn polyline(&self, pts: &[Vector2], c: Col, w: f32) {
        if pts.len() < 2 {
            return;
        }
        unsafe {
            let Ok(g) = self.d2d.CreatePathGeometry() else { return };
            let Ok(sink) = g.Open() else { return };
            sink.BeginFigure(pts[0], D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddLines(&pts[1..]);
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            let _ = sink.Close();
            self.rt().DrawGeometry(&g, self.color(c), w, self.round.as_ref());
        }
    }

    fn art_or_placeholder(&mut self, r: R, rad: f32) {
        if let Some(b) = &self.art {
            let s = r.w / media::ART as f32;
            unsafe {
                b.SetTransform(&Matrix3x2 { m11: s, m12: 0.0, m21: 0.0, m22: s, m31: r.x, m32: r.y });
                b.SetOpacity(self.alpha);
                let rr = D2D1_ROUNDED_RECT { rect: r.d2(), radiusX: rad, radiusY: rad };
                self.rt().FillRoundedRectangle(&rr, b);
            }
        } else {
            self.fill_rr(r, rad, WHITE.a(0.18));
            self.icon(IC_MUSIC, r.cx(), r.cy(), r.w * 0.42, WHITE.a(0.85));
        }
    }

    fn bars(&self, x: f32, cy: f32, h: f32, c: Col) {
        let t = self.t0.elapsed().as_secs_f32();
        for i in 0..4 {
            let k = if self.mi.playing {
                0.3 + 0.7 * ((t * (5.0 + i as f32 * 1.7) + i as f32 * 1.3).sin() * 0.5 + 0.5)
            } else {
                0.3
            };
            let bh = (h * k).max(3.0);
            let bw = (h * 0.18).max(2.6);
            self.fill_rr(R::new(x + i as f32 * bw * 1.75, cy - bh / 2.0, bw, bh), bw / 2.0, c);
        }
    }

    fn hit(&mut self, r: R, h: Hit) {
        self.hits.push((r, h));
    }

    fn hov(&self, h: Hit) -> bool {
        self.hover == h
    }

    /// Eased 0..1 hover amount for an element (animates in and out).
    fn hv(&self, h: Hit) -> f32 {
        if h == Hit::MediaTile {
            return smooth(self.media_t);
        }
        let mut v = 0.0f32;
        if self.hover == h {
            v = smooth(self.hov_t);
        }
        if self.hov_prev == h {
            v = v.max(smooth(self.hov_pt));
        }
        v
    }

    fn hot(&self) -> Col {
        self.acc().mix(WHITE, 0.1).a(0.5)
    }

    /// A hoverable surface: on hover it tints toward `hot` and grows a little.
    fn tile(&mut self, r: R, rad: f32, base: Col, hot: Col, h: Hit) -> R {
        let a = self.hv(h);
        let grow = a * (r.w.min(r.h) * 0.06).clamp(1.5, 4.0);
        let rr = r.inset(-grow);
        self.fill_rr(rr, rad + grow, base.mix(hot, a));
        rr
    }

    /// Small pill buttons used in headers and forms.
    fn small_btn(&mut self, r: R, h: Hit) {
        let hot = self.hot();
        self.tile(r, r.h / 2.0, WHITE.a(0.08), hot, h);
        self.hit(r, h);
    }

    // ---------- palette derived from the accent ----------

    fn acc(&self) -> Col {
        let to = Col::hex(self.accent_rgb(), 1.0);
        match self.acc_change {
            Some(t) => {
                let k = (t.elapsed().as_secs_f32() / 0.6).min(1.0);
                let e = k * k * (3.0 - 2.0 * k);
                self.acc_from.mix(to, e)
            }
            None => to,
        }
    }

    /// Fade to a new accent when the song (or the setting) changes it.
    fn retarget_acc(&mut self) {
        let t = self.accent_rgb();
        if t != self.acc_shown {
            self.acc_from = self.acc();
            self.acc_shown = t;
            self.acc_change = Some(Instant::now());
        }
    }

    fn acc_fading(&self) -> bool {
        self.acc_change.map_or(false, |t| t.elapsed().as_secs_f32() < 0.6)
    }
    fn panel_bg(&self) -> Col {
        self.acc().mix(Col(0.04, 0.05, 0.08, 1.0), 0.80).a(0.95)
    }
    fn tile_bg(&self) -> Col {
        WHITE.a(0.075)
    }
    fn on_acc(&self) -> Col {
        if self.acc().luma() > 0.72 {
            Col(0.08, 0.08, 0.1, 1.0)
        } else {
            WHITE
        }
    }

    // ---------- the frame ----------

    fn ensure_target(&mut self, w: i32, h: i32) -> bool {
        unsafe {
            if w > self.dib_w || h > self.dib_h {
                let nw = w.max(self.dib_w).max(((PANEL_W * 1.1 + 2.0 * MARGIN) * self.scale) as i32);
                let nh = h.max(self.dib_h).max(((PANEL_H * 1.1 + TOP + MARGIN) * self.scale) as i32);
                let bi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: nw,
                        biHeight: -nh,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut bits = std::ptr::null_mut();
                let Ok(dib) = CreateDIBSection(Some(self.memdc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) else {
                    return false;
                };
                let old = SelectObject(self.memdc, dib.into());
                if !self.dib.is_invalid() {
                    let _ = DeleteObject(self.dib.into());
                } else {
                    self.old_bmp = old;
                }
                self.dib = dib;
                self.dib_w = nw;
                self.dib_h = nh;
            }
            if self.rt.is_none() {
                let props = D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0 * self.scale,
                    dpiY: 96.0 * self.scale,
                    usage: D2D1_RENDER_TARGET_USAGE_GDI_COMPATIBLE,
                    minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
                };
                let Ok(rt) = self.d2d.CreateDCRenderTarget(&props) else { return false };
                rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                self.brush = rt.CreateSolidColorBrush(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, None).ok();
                self.round = self
                    .d2d
                    .CreateStrokeStyle(
                        &D2D1_STROKE_STYLE_PROPERTIES {
                            startCap: D2D1_CAP_STYLE_ROUND,
                            endCap: D2D1_CAP_STYLE_ROUND,
                            dashCap: D2D1_CAP_STYLE_ROUND,
                            lineJoin: D2D1_LINE_JOIN_ROUND,
                            miterLimit: 10.0,
                            dashStyle: D2D1_DASH_STYLE_SOLID,
                            dashOffset: 0.0,
                        },
                        None,
                    )
                    .ok();
                self.rt = Some(rt);
                self.art = None;
                self.art_ver = self.mi.art_ver.wrapping_sub(1);
            }
            true
        }
    }

    fn sync_art(&mut self) {
        if self.art_ver == self.mi.art_ver {
            return;
        }
        self.art_ver = self.mi.art_ver;
        self.art = None;
        let Some(px) = self.mi.art.clone() else { return };
        unsafe {
            let props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            let rt = self.rt();
            if let Ok(bmp) = rt.CreateBitmap(
                D2D_SIZE_U { width: media::ART, height: media::ART },
                Some(px.as_ptr() as *const _),
                media::ART * 4,
                &props,
            ) {
                let bp = D2D1_BITMAP_BRUSH_PROPERTIES {
                    extendModeX: D2D1_EXTEND_MODE_CLAMP,
                    extendModeY: D2D1_EXTEND_MODE_CLAMP,
                    interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                };
                self.art = rt.CreateBitmapBrush(&bmp, Some(&bp), None).ok();
            }
        }
    }

    fn render(&mut self) {
        if self.hidden {
            return;
        }
        if self.stashed {
            self.render_strip();
            return;
        }
        let p = self.exp.p.clamp(-0.03, 1.08);
        let w = lerp(self.pw.p * 100.0, PANEL_W, p);
        let h = lerp(PILL_H, PANEL_H, p).max(PILL_H * 0.9);
        let win_w = w + 2.0 * MARGIN;
        let win_h = TOP + h + MARGIN;
        let pxw = (win_w * self.scale).ceil() as i32;
        let pxh = (win_h * self.scale).ceil() as i32;
        if !self.ensure_target(pxw, pxh) {
            return;
        }
        self.sync_art();
        self.hits.clear();
        unsafe {
            let rt = self.rt().clone();
            if rt.BindDC(self.memdc, &RECT { left: 0, top: 0, right: pxw, bottom: pxh }).is_err() {
                self.rt = None;
                return;
            }
            rt.BeginDraw();
            rt.SetTransform(&Matrix3x2::identity());
            rt.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
            self.alpha = 1.0;

            let panel = R::new(MARGIN, TOP, w, h);
            let pc = p.clamp(0.0, 1.0);
            let rad = lerp(PILL_H / 2.0, 30.0, pc).min(h / 2.0);
            let mut bg = BLACK.mix(self.panel_bg(), smooth(pc * 1.4));
            if self.timer_flashing() && self.timer_end.is_none() {
                // "time's up": the pill gently pulses in the accent color
                let t = self.t0.elapsed().as_secs_f32();
                let pulse = 0.5 - 0.5 * (t * 5.0).cos();
                bg = bg.mix(self.acc().a(1.0), 0.55 * pulse * (1.0 - pc));
            }
            self.fill_rr(panel, rad, bg);
            if pc > 0.05 {
                self.stroke_rr(panel.inset(0.5), rad, WHITE.a(0.09 * pc), 1.0);
            }

            // collapsed content
            let ca = (1.0 - p * 3.5).clamp(0.0, 1.0);
            if ca > 0.0 {
                self.alpha = ca;
                self.draw_pill(panel);
            }

            // expanded content
            let ea = smooth((p - 0.4) / 0.5);
            if ea > 0.0 {
                rt.PushAxisAlignedClip(&panel.d2(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                let s = 0.94 + 0.06 * ea;
                let (cx, cy) = (panel.cx(), panel.y);
                rt.SetTransform(&Matrix3x2 { m11: s, m12: 0.0, m21: 0.0, m22: s, m31: cx * (1.0 - s), m32: cy * (1.0 - s) });
                self.alpha = ea * smooth(self.fade);
                let ox = panel.x + (w - PANEL_W) / 2.0;
                let oy = panel.y;
                let record_hits = ea > 0.85;
                self.draw_expanded(ox, oy);
                if !record_hits {
                    self.hits.clear();
                }
                rt.SetTransform(&Matrix3x2::identity());
                rt.PopAxisAlignedClip();
            }
            self.alpha = 1.0;

            if rt.EndDraw(None, None).is_err() {
                self.rt = None;
                return;
            }

            let (ax, ay) = self.anchor();
            let x = (ax - pxw / 2).clamp(self.mon.left, (self.mon.right - pxw).max(self.mon.left));
            // the open panel always stays on screen, even when the island sits low
            let base = ay.clamp(self.mon.top, (self.mon.bottom - pxh).max(self.mon.top));
            let y = base - (self.slide.p.clamp(-0.2, 1.0) * (base - self.mon.top + pxh) as f32).round() as i32;
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&POINT { x, y }),
                Some(&SIZE { cx: pxw, cy: pxh }),
                Some(self.memdc),
                Some(&POINT { x: 0, y: 0 }),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }

    fn draw_pill(&mut self, panel: R) {
        let timer = self.timer_end.is_some() || self.timer_flashing();
        if !self.mi.has {
            self.draw_pill_timer(panel, false);
            return;
        }
        let a = (panel.h - 12.0).max(16.0);
        let art = R::new(panel.x + 7.0, panel.y + (panel.h - a) / 2.0, a, a);
        self.art_or_placeholder(art, 8.0);
        let title = if self.mi.title.is_empty() { self.mi.app.clone() } else { self.mi.title.clone() };
        let tr = R::new(art.x + art.w + 11.0, panel.y, panel.w - art.w - if timer { 115.0 } else { 66.0 }, panel.h);
        self.text(&title, tr, 14.0, 600, WHITE, 0);
        if timer {
            self.draw_pill_timer(panel, true);
        } else {
            let bars = self.acc().mix(WHITE, 0.55);
            self.bars(panel.x + panel.w - 35.0, panel.cy(), 17.0, bars);
        }
    }

    fn draw_expanded(&mut self, ox: f32, oy: f32) {
        match self.view {
            View::Main => self.draw_pages(ox, oy),
            View::Notes => self.draw_notes(ox, oy),
            View::Timer => self.draw_timer(ox, oy),
            View::Qr => self.draw_qr(ox, oy),
            View::Picker => self.draw_picker(ox, oy),
            View::Convert => self.draw_convert(ox, oy),
            View::Currency => self.draw_currency(ox, oy),
            View::Month => self.draw_month(ox, oy),
            View::Year => self.draw_year(ox, oy),
            View::Clip => self.draw_clip(ox, oy),
            View::Color => self.draw_color(ox, oy),
            View::Todo => self.draw_todo(ox, oy),
            View::Shot => self.draw_shot(ox, oy),
            View::Weather => self.draw_weather(ox, oy),
            View::Wallet => self.draw_wallet(ox, oy),
        }
        // label row
        let label = if let Some((t, _)) = &self.toast {
            t.clone()
        } else if let Some(l) = self.tools_label() {
            l
        } else {
            match self.hover {
                Hit::MediaTile | Hit::MediaPlay | Hit::MediaPrev | Hit::MediaNext => {
                    if self.mi.has { format!("Now playing from {}", self.mi.app) } else { "Now Playing".into() }
                }
                Hit::CalTile => "Calendar".into(),
                Hit::ClipTile => "Clipboard".into(),
                Hit::StatsTile => format!("RAM {:.1} / {:.1} GB  ·  open Task Manager", self.ram_used, self.ram_total),
                Hit::Button(i) => BUTTONS[i].label.into(),
                _ => match self.view {
                    View::Month | View::Year => {
                        let (y, m, d) = self.sel.unwrap_or_else(|| {
                            let t = now_local();
                            (t.0, t.1, t.2)
                        });
                        format!("{}, {} {}, {}", cal::DAYS[cal::weekday(y, m, d) as usize], cal::MONTHS[(m - 1) as usize], d, y)
                    }
                    View::Clip => "Click an item to copy it again".into(),
                    View::Color => "Pick a color or type a hex code".into(),
                    View::Todo => {
                        if self.focus == Field::Todo {
                            "Press Enter to add  ·  Esc to stop typing".into()
                        } else {
                            let left = self.todos.iter().filter(|t| !t.0).count();
                            let done = self.todos.len() - left;
                            format!("{} to do  ·  {} done", left, done)
                        }
                    }
                    View::Main => "Tip: press F9 to hide or show BioIsland".into(),
                    _ => String::new(),
                },
            }
        };
        let lr = R::new(ox + PAD, oy + PANEL_H - 36.0, PANEL_W - 2.0 * PAD, 26.0);
        self.text(&label, lr, 12.0, 500, WHITE.a(0.72), 1);
        // page dots, like the reference
        // page dots: click (or scroll) to switch between Home and Tools
        let dx = ox + PANEL_W - PAD - 18.0;
        let dy = lr.cy();
        let pg = self.page.p.clamp(0.0, 1.0);
        for i in 0..2u8 {
            let on = if i == 0 { 1.0 - pg } else { pg };
            let x = dx + i as f32 * 14.0;
            let h = Hit::Dot(i);
            let r = 2.8 + 0.8 * self.hv(h);
            self.circle(x, dy, r, WHITE.a(0.35 + 0.55 * on));
            if self.view == View::Main {
                self.hit(R::new(x - 7.0, dy - 10.0, 14.0, 20.0), h);
            }
        }
    }

    fn draw_main(&mut self, ox: f32, oy: f32) {
        let y1 = oy + PAD;
        let th = 160.0;
        let media = R::new(ox + PAD, y1, 190.0, th);
        let calr = R::new(media.x + media.w + 10.0, y1, 160.0, th);
        let clip = R::new(calr.x + calr.w + 10.0, y1, 160.0, th);
        let stats = R::new(clip.x + clip.w + 10.0, y1, ox + PANEL_W - PAD - (clip.x + clip.w + 10.0), th);

        self.draw_media_tile(media);
        self.draw_cal_tile(calr);
        self.draw_clip_tile(clip);
        self.draw_stats_tile(stats);

        // second row of small tiles
        let y2 = y1 + th + 10.0;
        let n = BUTTONS.len() as f32;
        let bw = (PANEL_W - 2.0 * PAD - 10.0 * (n - 1.0)) / n;
        let x0 = ox + PAD;
        let stride = bw + 10.0;
        let order = self.btn_order.clone();
        let mut lifted = None;
        for (slot, &i) in order.iter().enumerate() {
            let r = R::new(x0 + slot as f32 * stride, y2, bw, 64.0);
            if let Some(x) = self.drag_x(Row::Home, i, x0, stride, order.len()) {
                lifted = Some((i, R::new(x, y2 - 3.0, bw, 64.0)));
                continue;
            }
            self.draw_home_btn(i, r);
            self.hit(r, Hit::Button(i));
        }
        if let Some((i, r)) = lifted {
            self.fill_rr(R::new(r.x + 2.0, r.y + 6.0, r.w, r.h), 18.0, Col(0.0, 0.0, 0.0, 0.35));
            self.draw_home_btn(i, r);
        }
    }

    fn draw_home_btn(&mut self, i: usize, r: R) {
        let b = &BUTTONS[i];
            let (tb, hot) = (self.tile_bg(), self.hot());
            self.tile(r, 18.0, tb, hot, Hit::Button(i));
            if i == 2 {
                // color button shows the current accent
                self.circle(r.cx(), r.cy(), 11.0, self.acc());
                self.ring(r.cx(), r.cy(), 13.5, WHITE.a(0.55), 1.5);
            } else {
                self.icon(b.icon, r.cx(), r.cy(), 18.0 + 2.0 * self.hv(Hit::Button(i)), WHITE.a(0.92));
            }
            if i == 0 {
                let left = self.todos.iter().filter(|t| !t.0).count();
                if left > 0 {
                    let (bx, by) = (r.x + r.w - 14.0, r.y + 14.0);
                    self.circle(bx, by, 8.5, self.acc());
                    let fg = self.on_acc();
                    let n = if left > 9 { "9+".to_string() } else { left.to_string() };
                    self.text(&n, R::new(bx - 9.0, by - 8.0, 18.0, 16.0), 9.5, 700, fg, 1);
                }
            }
    }

    fn draw_media_tile(&mut self, r: R) {
        let (acc, hot) = (self.acc(), self.acc().mix(WHITE, 0.12));
        self.tile(r, 22.0, acc, hot, Hit::MediaTile);
        self.hit(r, Hit::MediaTile);
        let fg = self.on_acc();
        let art = R::new(r.x + 12.0, r.y + 12.0, 58.0, 58.0);
        self.art_or_placeholder(art, 12.0);

        let x2 = art.x + art.w + 10.0;
        let w2 = r.x + r.w - 12.0 - x2;
        let app = if self.mi.has { self.mi.app.clone() } else { "Media".into() };
        self.text(&app, R::new(x2, r.y + 12.0, w2 - 20.0, 16.0), 11.0, 500, fg.a(0.72), 0);
        self.bars(r.x + r.w - 27.0, r.y + 20.0, 11.0, fg.a(0.8));
        let (pos, dur) = (self.mi.position(), self.mi.dur);
        if self.mi.has && dur > 0.0 {
            self.text(&format!("{} / {}", mmss(pos), mmss(dur)), R::new(x2, r.y + 32.0, w2, 18.0), 12.0, 600, fg, 0);
            let bar = R::new(x2, r.y + 56.0, w2, 4.0);
            self.fill_rr(bar, 2.0, fg.a(0.3));
            let f = (pos / dur).clamp(0.0, 1.0) as f32;
            self.fill_rr(R::new(bar.x, bar.y, (bar.w * f).max(4.0), bar.h), 2.0, fg);
        } else {
            let s = if self.mi.has { if self.mi.playing { "Playing" } else { "Paused" } } else { "Idle" };
            self.text(s, R::new(x2, r.y + 32.0, w2, 18.0), 12.0, 600, fg, 0);
        }

        let (title, artist) = if self.mi.has {
            (self.mi.title.clone(), self.mi.artist.clone())
        } else {
            ("Nothing playing".to_string(), "Play something to see it here".to_string())
        };
        self.text(&title, R::new(r.x + 14.0, r.y + 78.0, r.w - 28.0, 20.0), 14.5, 650, fg, 0);
        self.text(&artist, R::new(r.x + 14.0, r.y + 98.0, r.w - 28.0, 16.0), 12.0, 400, fg.a(0.75), 0);

        let cy = r.y + 138.0;
        let cx = r.cx();
        let dim = if self.mi.has { 1.0 } else { 0.45 };
        let prev = R::new(cx - 66.0, cy - 18.0, 36.0, 36.0);
        let next = R::new(cx + 30.0, cy - 18.0, 36.0, 36.0);
        let play = R::new(cx - 19.0, cy - 19.0, 38.0, 38.0);
        let (hp, hn) = (self.hv(Hit::MediaPrev), self.hv(Hit::MediaNext));
        if hp > 0.0 {
            self.circle(prev.cx(), prev.cy(), 14.0 + 3.0 * hp, fg.a(0.18 * hp));
        }
        if hn > 0.0 {
            self.circle(next.cx(), next.cy(), 14.0 + 3.0 * hn, fg.a(0.18 * hn));
        }
        self.icon(IC_PREV, prev.cx(), prev.cy(), 15.0, fg.a(dim));
        self.icon(IC_NEXT, next.cx(), next.cy(), 15.0, fg.a(dim));
        let ph = self.hv(Hit::MediaPlay);
        self.circle(cx, cy, 18.0 + 2.5 * ph, fg.a(dim * (0.95 - 0.1 * ph)));
        let ic = if self.mi.playing { IC_PAUSE } else { IC_PLAY };
        let icol = if fg.luma() > 0.5 { self.acc().mix(BLACK, 0.35) } else { self.acc().mix(WHITE, 0.6) };
        self.icon(ic, cx, cy, 15.0, icol.a(dim));
        if self.mi.has {
            self.hit(prev, Hit::MediaPrev);
            self.hit(next, Hit::MediaNext);
            self.hit(play, Hit::MediaPlay);
        }
    }

    fn draw_cal_tile(&mut self, r: R) {
        let (_, m, d, wd) = now_local();
        let (tb, hot) = (self.tile_bg(), self.hot());
        self.tile(r, 22.0, tb, hot, Hit::CalTile);
        let fg = WHITE;
        self.text(cal::DAYS_SHORT[wd as usize], R::new(r.x, r.y + 36.0, r.w, 18.0), 12.0, 650, fg.a(0.8), 1);
        self.text(&d.to_string(), R::new(r.x, r.y + 54.0, r.w, 52.0), 44.0, 600, fg, 1);
        self.text(cal::MONTHS[(m - 1) as usize], R::new(r.x, r.y + 106.0, r.w, 18.0), 12.0, 500, fg.a(0.75), 1);
        self.hit(r, Hit::CalTile);
    }

    fn draw_clip_tile(&mut self, r: R) {
        let (tb, hot) = (self.tile_bg(), self.hot());
        self.tile(r, 22.0, tb, hot, Hit::ClipTile);
        self.icon(IC_PASTE, r.x + 22.0, r.y + 22.0, 14.0, WHITE);
        self.text("Clipboard", R::new(r.x + 36.0, r.y + 12.0, r.w - 60.0, 20.0), 13.0, 650, WHITE, 0);
        self.icon(IC_EXPAND, r.x + r.w - 20.0, r.y + 22.0, 11.0, WHITE.a(0.75));
        if self.clips.is_empty() {
            self.text("Copy something", R::new(r.x, r.y + 40.0, r.w, r.h - 50.0), 12.5, 400, WHITE.a(0.6), 1);
        } else {
            let items: Vec<String> = self.clips.iter().take(3).map(|c| one_line(c)).collect();
            for (i, s) in items.iter().enumerate() {
                let ir = R::new(r.x + 10.0, r.y + 42.0 + i as f32 * 37.0, r.w - 20.0, 31.0);
                self.fill_rr(ir, 9.0, WHITE.a(0.07));
                self.text(s, R::new(ir.x + 9.0, ir.y, ir.w - 18.0, ir.h), 11.5, 400, WHITE.a(0.9), 0);
            }
        }
        self.hit(r, Hit::ClipTile);
    }

    fn draw_stats_tile(&mut self, r: R) {
        let (tb, hot) = (self.tile_bg(), self.hot());
        self.tile(r, 22.0, tb, hot, Hit::StatsTile);
        let c1 = (r.x + r.w * 0.29, r.y + 44.0);
        let c2 = (r.x + r.w * 0.71, r.y + 44.0);
        let rad = 23.0;
        let cpu_c = self.acc().mix(WHITE, 0.45);
        let ram_c = self.acc().mix(Col::hex(0x7FE3E0, 1.0), 0.65);
        for (c, v, col, lab) in [(c1, self.cpu, cpu_c, "CPU"), (c2, self.ram, ram_c, "RAM")] {
            self.ring(c.0, c.1, rad, WHITE.a(0.13), 3.5);
            self.arc(c.0, c.1, rad, v / 100.0, col, 3.5);
            self.text(&format!("{}", v.round() as i32), R::new(c.0 - 22.0, c.1 - 11.0, 44.0, 22.0), 15.0, 650, WHITE, 1);
            self.text(lab, R::new(c.0 - 24.0, c.1 + rad + 4.0, 48.0, 16.0), 10.5, 650, WHITE.a(0.8), 1);
        }
        // CPU history sparkline
        let g = R::new(r.x + 12.0, r.y + 106.0, r.w - 24.0, 40.0);
        let n = self.cpu_hist.len();
        if n >= 2 {
            let cap = 40.0;
            let pts: Vec<Vector2> = self
                .cpu_hist
                .iter()
                .enumerate()
                .map(|(i, v)| Vector2 {
                    x: g.x + g.w * (i as f32 + (cap - n as f32)) / (cap - 1.0),
                    y: g.y + g.h - g.h * (v / 100.0).clamp(0.02, 1.0),
                })
                .collect();
            self.polyline(&pts, cpu_c, 1.8);
        }
        self.hit(r, Hit::StatsTile);
    }

    fn header(&mut self, ox: f32, oy: f32, title: &str, title_hit: bool, arrows: bool) {
        let back = R::new(ox + PAD, oy + PAD, 32.0, 32.0);
        self.small_btn(back, Hit::Back);
        self.icon(IC_BACK, back.cx(), back.cy(), 13.0, WHITE);
        let tr = R::new(back.x + 44.0, back.y, 300.0, 32.0);
        let tc = if title_hit && self.hov(Hit::Title) { self.acc().mix(WHITE, 0.5) } else { WHITE };
        self.text(title, tr, 17.0, 650, tc, 0);
        if title_hit {
            self.hit(R::new(tr.x, tr.y, 200.0, tr.h), Hit::Title);
        }
        if arrows {
            let right = ox + PANEL_W - PAD;
            let next = R::new(right - 32.0, oy + PAD, 32.0, 32.0);
            let prev = R::new(right - 70.0, oy + PAD, 32.0, 32.0);
            let today = R::new(right - 140.0, oy + PAD, 62.0, 32.0);
            for (r, h, ic) in [(prev, Hit::Prev, IC_LEFT), (next, Hit::Next, IC_RIGHT)] {
                self.small_btn(r, h);
                self.icon(ic, r.cx(), r.cy(), 12.0, WHITE);
            }
            self.small_btn(today, Hit::Today);
            self.text("Today", today, 12.0, 600, WHITE, 1);
        }
    }

    fn draw_month(&mut self, ox: f32, oy: f32) {
        let (ty, tm, td, _) = now_local();
        let (y, m) = (self.cal_y, self.cal_m);
        let title = format!("{} {}", cal::MONTHS[(m - 1) as usize], y);
        self.header(ox, oy, &title, true, true);
        let gx = ox + PAD;
        let cw = (PANEL_W - 2.0 * PAD) / 7.0;
        let wy = oy + 56.0;
        for (i, l) in cal::DAYS_LETTER.iter().enumerate() {
            self.text(l, R::new(gx + i as f32 * cw, wy, cw, 16.0), 11.0, 600, WHITE.a(0.5), 1);
        }
        let first = cal::weekday(y, m, 1) as i32;
        let dim = cal::days_in_month(y, m) as i32;
        let (py, pm) = cal::add_months(y, m, -1);
        let (ny, nm) = cal::add_months(y, m, 1);
        let pdim = cal::days_in_month(py, pm) as i32;
        let rh = 29.0;
        let gy = oy + 74.0;
        for i in 0..42 {
            let d = i - first + 1;
            let (cy, cm, cd, inside) = if d < 1 {
                (py, pm, (pdim + d) as u32, false)
            } else if d > dim {
                (ny, nm, (d - dim) as u32, false)
            } else {
                (y, m, d as u32, true)
            };
            let col = (i % 7) as f32;
            let row = (i / 7) as f32;
            let cell = R::new(gx + col * cw, gy + row * rh, cw, rh);
            let is_today = (cy, cm, cd) == (ty, tm, td);
            let is_sel = self.sel == Some((cy, cm, cd));
            let h = Hit::Day(cy, cm, cd);
            if is_today {
                self.circle(cell.cx(), cell.cy(), 12.5, self.acc());
            } else if self.hv(h) > 0.0 {
                let a = self.hv(h);
                self.circle(cell.cx(), cell.cy(), 11.0 + 2.5 * a, self.hot().a(0.5 * a));
            }
            if is_sel && !is_today {
                self.ring(cell.cx(), cell.cy(), 12.5, WHITE.a(0.6), 1.3);
            }
            let fg = if is_today { self.on_acc() } else { WHITE.a(if inside { 0.92 } else { 0.3 }) };
            self.text(&cd.to_string(), cell, 12.5, if is_today { 700 } else { 500 }, fg, 1);
            self.hit(cell, h);
        }
    }

    fn draw_year(&mut self, ox: f32, oy: f32) {
        let (ty, tm, _, _) = now_local();
        let title = format!("{}", self.cal_y);
        self.header(ox, oy, &title, false, true);
        let gx = ox + PAD;
        let cw = (PANEL_W - 2.0 * PAD) / 4.0;
        let ch = 58.0;
        let gy = oy + 60.0;
        for i in 0..12u32 {
            let r = R::new(gx + (i % 4) as f32 * cw, gy + (i / 4) as f32 * ch, cw, ch).inset(4.0);
            let cur = self.cal_y == ty && i + 1 == tm;
            let shown = i + 1 == self.cal_m;
            let h = Hit::Month(i + 1);
            let (base, hot) = if cur { (self.acc(), self.acc().mix(WHITE, 0.12)) } else { (WHITE.a(0.07), self.hot()) };
            self.tile(r, 14.0, base, hot, h);
            if shown && !cur {
                self.stroke_rr(r.inset(0.75), 14.0, WHITE.a(0.45), 1.2);
            }
            let fg = if cur { self.on_acc() } else { WHITE };
            self.text(cal::MONTHS[i as usize], r, 13.5, 600, fg, 1);
            self.hit(r, h);
        }
    }

    fn draw_clip(&mut self, ox: f32, oy: f32) {
        self.header(ox, oy, "Clipboard", false, false);
        let clear = R::new(ox + PANEL_W - PAD - 64.0, oy + PAD, 64.0, 32.0);
        self.small_btn(clear, Hit::ClipClear);
        self.text("Clear", clear, 12.0, 600, WHITE, 1);
        if self.clips.is_empty() {
            self.text("Nothing copied yet", R::new(ox, oy + 60.0, PANEL_W, 170.0), 13.0, 500, WHITE.a(0.55), 1);
            return;
        }
        let colw = (PANEL_W - 2.0 * PAD - 10.0) / 2.0;
        let items: Vec<String> = self.clips.iter().take(12).map(|c| one_line(c)).collect();
        for (i, s) in items.iter().enumerate() {
            let col = (i / 6) as f32;
            let row = (i % 6) as f32;
            let r = R::new(ox + PAD + col * (colw + 10.0), oy + 58.0 + row * 31.0, colw, 27.0);
            let h = Hit::ClipItem(i);
            let hot = self.hot();
            self.tile(r, 9.0, WHITE.a(0.07), hot, h);
            self.text(s, R::new(r.x + 10.0, r.y, r.w - 20.0, r.h), 12.0, 400, WHITE.a(0.92), 0);
            self.hit(r, h);
        }
    }

    fn draw_color(&mut self, ox: f32, oy: f32) {
        self.header(ox, oy, "Accent color", false, false);
        let sy = oy + 82.0;
        for (i, c) in PRESETS.iter().enumerate() {
            let cx = ox + PAD + 22.0 + i as f32 * 50.0;
            let h = Hit::Swatch(i);
            let r = 15.0 + 2.5 * self.hv(h);
            self.circle(cx, sy, r, Col::hex(*c, 1.0));
            if *c == self.accent {
                self.ring(cx, sy, r + 4.0, WHITE.a(0.85), 2.0);
            }
            self.hit(R::new(cx - 20.0, sy - 20.0, 40.0, 40.0), h);
        }
        let by = oy + 124.0;
        let bx = R::new(ox + PAD, by, 220.0, 42.0);
        self.fill_rr(bx, 14.0, WHITE.a(if self.focus == Field::Hex { 0.12 } else { 0.08 }));
        if self.focus == Field::Hex {
            self.stroke_rr(bx.inset(0.75), 14.0, self.acc().mix(WHITE, 0.3), 1.5);
        }
        let caret = "|";
        let shown = format!("#{}{}", self.hex, if self.focus == Field::Hex { caret } else { "" });
        self.text(&shown, R::new(bx.x + 14.0, bx.y, bx.w - 28.0, bx.h), 16.0, 600, WHITE, 0);
        self.hit(bx, Hit::HexBox);
        let preview = sys::parse_hex(&self.hex).map(|c| Col::hex(c, 1.0)).unwrap_or(WHITE.a(0.1));
        let pv = R::new(bx.x + bx.w + 10.0, by, 42.0, 42.0);
        self.fill_rr(pv, 14.0, preview);
        let apply = R::new(pv.x + pv.w + 10.0, by, 92.0, 42.0);
        let (acc, hot) = (self.acc(), self.acc().mix(WHITE, 0.15));
        self.tile(apply, 14.0, acc, hot, Hit::HexApply);
        self.text("Apply", apply, 13.0, 650, self.on_acc(), 1);
        self.hit(apply, Hit::HexApply);
        let reset = R::new(apply.x + apply.w + 10.0, by, 92.0, 42.0);
        let hot = self.hot();
        self.tile(reset, 14.0, WHITE.a(0.08), hot, Hit::HexReset);
        self.text("Reset", reset, 13.0, 600, WHITE, 1);
        self.hit(reset, Hit::HexReset);
        self.text(
            "Click the box, type a code like 4F7FD9 and press Enter. Ctrl+V pastes one.",
            R::new(ox + PAD, by + 56.0, PANEL_W - 2.0 * PAD, 18.0),
            12.0,
            400,
            WHITE.a(0.55),
            0,
        );
    }
}

impl App {
    fn draw_todo(&mut self, ox: f32, oy: f32) {
        self.header(ox, oy, "To-do", false, false);
        let clear = R::new(ox + PANEL_W - PAD - 100.0, oy + PAD, 100.0, 32.0);
        self.small_btn(clear, Hit::TodoClearDone);
        self.text("Clear done", clear, 12.0, 600, WHITE, 1);

        // input row
        let focused = self.focus == Field::Todo;
        let bx = R::new(ox + PAD, oy + 58.0, PANEL_W - 2.0 * PAD - 48.0, 36.0);
        self.fill_rr(bx, 12.0, WHITE.a(if focused { 0.12 } else { 0.08 }));
        if focused {
            self.stroke_rr(bx.inset(0.75), 12.0, self.acc().mix(WHITE, 0.3), 1.5);
        }
        let tr = R::new(bx.x + 14.0, bx.y, bx.w - 28.0, bx.h);
        if self.todo_in.is_empty() && !focused {
            self.text("Add an objective…", tr, 13.0, 400, WHITE.a(0.45), 0);
        } else {
            // keep the end of long input visible
            let n = self.todo_in.chars().count();
            let tail: String = self.todo_in.chars().skip(n.saturating_sub(80)).collect();
            let shown = format!("{}{}", tail, if focused { "|" } else { "" });
            self.text(&shown, tr, 13.0, 500, WHITE, 0);
        }
        self.hit(bx, Hit::TodoBox);
        let add = R::new(bx.x + bx.w + 12.0, bx.y, 36.0, 36.0);
        let (acc, hot) = (self.acc(), self.acc().mix(WHITE, 0.15));
        self.tile(add, 12.0, acc, hot, Hit::TodoAdd);
        let fg = self.on_acc();
        self.icon('\u{E710}', add.cx(), add.cy(), 14.0, fg);
        self.hit(add, Hit::TodoAdd);

        if self.todos.is_empty() {
            self.text(
                "Nothing to do yet. Type an objective above and press Enter.",
                R::new(ox, oy + 104.0, PANEL_W, 140.0),
                13.0,
                500,
                WHITE.a(0.5),
                1,
            );
            return;
        }
        let max = self.todos.len().saturating_sub(10).div_ceil(5);
        self.todo_scroll = self.todo_scroll.min(max);
        let start = self.todo_scroll * 5;
        let colw = (PANEL_W - 2.0 * PAD - 10.0) / 2.0;
        let items: Vec<(usize, bool, String)> = self
            .todos
            .iter()
            .enumerate()
            .skip(start)
            .take(10)
            .map(|(i, t)| (i, t.0, t.1.clone()))
            .collect();
        for (k, (i, done, text)) in items.iter().enumerate() {
            let col = (k / 5) as f32;
            let row = (k % 5) as f32;
            let r = R::new(ox + PAD + col * (colw + 10.0), oy + 104.0 + row * 30.0, colw, 26.0);
            let h = Hit::TodoItem(*i);
            let hot = self.hot();
            self.tile(r, 9.0, WHITE.a(0.07), hot, h);
            self.hit(r, h);
            let (cx, cy) = (r.x + 15.0, r.cy());
            if *done {
                self.circle(cx, cy, 8.0, self.acc());
                let fg = self.on_acc();
                self.icon('\u{E73E}', cx, cy, 9.0, fg);
            } else {
                self.ring(cx, cy, 7.5, WHITE.a(0.6), 1.5);
            }
            let del_hot = self.hover == Hit::TodoDel(*i);
            let show_del = self.hover == h || del_hot;
            let tw = r.w - 34.0 - if show_del { 30.0 } else { 10.0 };
            self.text(text, R::new(r.x + 30.0, r.y, tw, r.h), 12.0, 500, WHITE.a(if *done { 0.4 } else { 0.92 }), 0);
            if *done {
                // strike-through, sized to the visible text
                let len = (text.chars().count() as f32 * 6.3).min(tw);
                self.fill_rr(R::new(r.x + 30.0, r.cy() - 0.6, len, 1.2), 0.6, WHITE.a(0.4));
            }
            if show_del {
                let d = R::new(r.x + r.w - 28.0, r.y + 1.0, 24.0, 24.0);
                if del_hot {
                    self.circle(d.cx(), d.cy(), 10.0, Col::hex(0xE5534B, 0.85));
                }
                self.icon('\u{E711}', d.cx(), d.cy(), 9.0, WHITE.a(0.85));
                self.hit(d, Hit::TodoDel(*i));
            }
        }
        if max > 0 {
            let more = format!("{}/{}", self.todo_scroll + 1, max + 1);
            self.text(&more, R::new(ox + PANEL_W - PAD - 220.0, oy + PAD, 110.0, 32.0), 11.0, 500, WHITE.a(0.5), 2);
        }
    }
}

/// First line of a clipboard entry, whitespace collapsed, capped for drawing.
fn one_line(s: &str) -> String {
    let mut out = String::with_capacity(80);
    let mut space = false;
    for ch in s.chars().take(400) {
        if ch.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(ch);
        if out.len() > 120 {
            break;
        }
    }
    out
}
