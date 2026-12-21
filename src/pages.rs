//! Second page of the island ("Tools"): quote widget, notes, device batteries
//! and the tool views (converters, color picker, timer, QR code).

use super::*;
use crate::tools::{JobKind, JobState};

pub struct Tool {
    pub icon: char,
    pub label: &'static str,
    pub hint: &'static str,
}

pub const TOOLS: [Tool; 9] = [
    Tool { icon: '\u{E8D6}', label: "MP4 to MP3", hint: "MP4 to MP3: pull the audio out of a video" },
    Tool { icon: '\u{E73F}', label: "Shrink image", hint: "Shrink image: make a picture's file smaller" },
    Tool { icon: '\u{E714}', label: "Make a GIF", hint: "Make a GIF from a video or a picture" },
    Tool { icon: '\u{EF3C}', label: "Color picker", hint: "Color picker: grab any color on your screen" },
    Tool { icon: '\u{E916}', label: "Timer", hint: "Timer: the countdown shows in the island" },
    Tool { icon: '\u{ED14}', label: "QR code", hint: "QR code: turn a link into a code your phone can scan" },
    Tool { icon: '\u{E8C7}', label: "Currency", hint: "Currency converter with your favorite currencies" },
    Tool { icon: '\u{E70B}', label: "Notes", hint: "Notes: as many notes as you like, saved automatically" },
    Tool { icon: '\u{E825}', label: "Wallets", hint: "Wallet lookup: see what a Bitcoin, Ethereum, Solana or Tron address holds" },
];

const TIMER_PRESETS: [u32; 8] = [1, 3, 5, 10, 15, 25, 45, 60];
const IC_DEVICES: char = '\u{E772}';

pub enum Edit {
    Changed,
    Enter,
    Esc,
    Nothing,
}

/// Shared text editing for the input boxes (typing at the end, Backspace, Ctrl+V).
pub fn edit(buf: &mut String, hi: &mut Option<u16>, c: u32, max: usize, multiline: bool, hwnd: HWND) -> Edit {
    let push = |buf: &mut String, ch: char| {
        if buf.chars().count() < max {
            buf.push(ch);
        }
    };
    match c {
        8 => {
            buf.pop();
        }
        13 if multiline => push(buf, '\n'),
        13 => return Edit::Enter,
        27 => return Edit::Esc,
        22 => {
            if let Some(t) = sys::clipboard_text(hwnd) {
                let t = t.replace("\r\n", "\n");
                let t = if multiline { t } else { t.lines().next().unwrap_or("").trim().to_string() };
                for ch in t.chars() {
                    push(buf, ch);
                }
            }
        }
        0xD800..=0xDBFF => {
            *hi = Some(c as u16);
            return Edit::Nothing;
        }
        0xDC00..=0xDFFF => {
            if let Some(h) = hi.take() {
                if let Some(Ok(ch)) = char::decode_utf16([h, c as u16]).next() {
                    push(buf, ch);
                }
            }
        }
        9 if multiline => push(buf, '\t'),
        _ if c < 32 || c == 127 => return Edit::Nothing,
        _ => {
            if let Some(ch) = char::from_u32(c) {
                push(buf, ch);
            }
        }
    }
    Edit::Changed
}

impl App {
    // ---------- state ----------

    pub fn next_quote(&mut self) {
        let n = self.quotes.lock().map(|q| q.len()).unwrap_or(0);
        if n == 0 {
            return;
        }
        if self.q_order.len() != n || self.q_pos + 1 >= self.q_order.len() {
            // reshuffle (Fisher-Yates), like the site does
            self.q_order = (0..n).collect();
            let mut seed = self.t0.elapsed().as_nanos() as u64 ^ 0x9E37_79B9_7F4A_7C15 ^ (n as u64);
            for i in (1..n).rev() {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let j = (seed % (i as u64 + 1)) as usize;
                self.q_order.swap(i, j);
            }
            self.q_pos = 0;
        } else {
            self.q_pos += 1;
        }
    }

    fn quote(&self) -> Option<(String, String)> {
        let q = self.quotes.lock().ok()?;
        let i = *self.q_order.get(self.q_pos)?;
        q.get(i).cloned()
    }

    pub fn timer_remaining(&self) -> f32 {
        match self.timer_end {
            Some(end) => end.saturating_duration_since(Instant::now()).as_secs_f32(),
            None => self.timer_left,
        }
    }

    pub fn timer_flashing(&self) -> bool {
        self.timer_done.map(|t| t.elapsed().as_secs_f32() < 8.0).unwrap_or(false)
    }

    /// Called every second.
    pub fn tools_tick(&mut self) {
        if let Some(end) = self.timer_end {
            if Instant::now() >= end {
                self.timer_end = None;
                self.timer_left = self.timer_total as f32;
                self.timer_done = Some(Instant::now());
                self.toast("Time's up!");
                unsafe {
                    let _ = windows::Win32::System::Diagnostics::Debug::MessageBeep(MB_ICONEXCLAMATION);
                }
                self.kick();
            }
        }
        self.save_note();
    }

    /// Write the open note if it changed.
    pub fn save_note(&mut self) {
        if !self.notes_dirty {
            return;
        }
        self.notes_dirty = false;
        if let Some(n) = self.notes.get_mut(self.note_sel) {
            n.modified = sys::unix_now();
            if n.text.trim().is_empty() {
                sys::delete_note(&n.id);
            } else {
                sys::save_note(n);
            }
        }
    }

    /// Leave the open note: save it, and drop it if it's empty.
    fn leave_note(&mut self) {
        self.save_note();
        if let Some(n) = self.notes.get(self.note_sel) {
            if n.text.trim().is_empty() && self.notes.len() > 1 {
                sys::delete_note(&n.id);
                self.notes.remove(self.note_sel);
                self.note_sel = self.note_sel.min(self.notes.len().saturating_sub(1));
            }
        }
    }

    fn new_note(&mut self) {
        if self.focus != Field::None {
            self.blur();
        }
        self.leave_note();
        if let Some(n) = self.notes.first() {
            if n.text.trim().is_empty() {
                self.note_sel = 0;
                self.note_scroll = 0;
                self.focus_on(Field::Notes);
                return;
            }
        }
        self.notes.insert(0, sys::Note { id: sys::new_note_id(), text: String::new(), modified: sys::unix_now() });
        self.note_sel = 0;
        self.note_scroll = 0;
        self.focus_on(Field::Notes);
    }

    pub fn tools_char(&mut self, c: u32) {
        let hwnd = self.hwnd;
        match self.focus {
            Field::Notes if self.notes.is_empty() => {}
            Field::Notes => match edit(&mut self.notes[self.note_sel].text, &mut self.hi_sur, c, 20_000, true, hwnd) {
                Edit::Esc => self.blur(),
                Edit::Changed => self.notes_dirty = true,
                _ => {}
            },
            Field::Qr => match edit(&mut self.qr_text, &mut self.hi_sur, c, 1000, false, hwnd) {
                Edit::Esc | Edit::Enter => self.blur(),
                Edit::Changed => {
                    let t = self.qr_text.trim().to_string();
                    self.qr = if t.is_empty() { None } else { tools::qr(&t) };
                }
                Edit::Nothing => {}
            },
            Field::City => match edit(&mut self.wx_query, &mut self.hi_sur, c, 80, false, hwnd) {
                Edit::Esc => self.blur(),
                Edit::Enter => self.click_tools(Hit::WxGo),
                _ => {}
            },
            Field::Wallet => match edit(&mut self.wal_addr, &mut self.hi_sur, c, 120, false, hwnd) {
                Edit::Esc => self.blur(),
                Edit::Enter => self.click_tools(Hit::WalletGo),
                _ => {}
            },
            _ => {}
        }
        self.render();
    }

    pub fn finish_pick(&mut self, ok: bool) {
        tools::stop_pick();
        if ok {
            let c = tools::pixel_under_cursor();
            self.picked = Some(c);
            self.pick_hist.retain(|x| *x != c);
            self.pick_hist.insert(0, c);
            self.pick_hist.truncate(8);
            let hex = format!("#{:06X}", c);
            sys::set_clipboard_text(self.hwnd, &hex);
            self.toast(&format!("Copied {}", hex));
        }
        if !self.hovering {
            unsafe {
                SetTimer(Some(self.hwnd), T_COLLAPSE, 1500, None);
            }
        }
        self.kick();
    }

    pub fn open_tool_view(&mut self, v: View) {
        if v == View::Notes && !self.notes_dirty {
            self.notes = sys::load_all_notes();
            self.note_sel = 0;
            self.note_scroll = 0;
        }
        if v == View::Convert {
            let st = self.job.lock().map(|g| g.clone()).unwrap_or(JobState::Idle);
            if !matches!(st, JobState::Working(_) | JobState::Choosing) {
                if let Ok(mut g) = self.job.lock() {
                    *g = JobState::Idle;
                }
                self.job_state = JobState::Idle;
            } else {
                self.job_state = st;
            }
        }
        self.go(v);
    }

    /// Clicks on everything the Tools page added.
    pub fn click_tools(&mut self, h: Hit) {
        match h {
            Hit::Dot(i) => self.page.set(i as f32, 0.86),
            Hit::Quote => self.next_quote(),
            Hit::Markets => markets::refresh(true, self.hwnd.0 as isize, WM_APP_MARKETS, self.markets.clone()),
            Hit::DevicesCard => sys::launch("ms-settings:bluetooth"),
            Hit::ShotArea => self.start_shot(snip::Mode::Area),
            Hit::ShotFull => self.start_shot(snip::Mode::Full),
            Hit::ShotEdit => snip::open_picture(self.accent_rgb()),
            Hit::ShotFolder => sys::launch(&snip::shots_dir().to_string_lossy()),
            Hit::WeatherCard => {
                self.go(View::Weather);
                if self.wx.place.is_none() {
                    self.focus_on(Field::City);
                }
            }
            Hit::WxBox => self.focus_on(Field::City),
            Hit::WxChange => {
                self.wx_query.clear();
                if let Ok(mut g) = self.wx_st.lock() {
                    g.results.clear();
                    g.searched = false;
                    g.error = None;
                    self.wx = g.clone();
                }
                self.focus_on(Field::City);
            }
            Hit::WxGo => {
                let q = self.wx_query.trim().to_string();
                if q.chars().count() >= 2 {
                    weather::search(q, self.hwnd.0 as isize, WM_APP_WX, self.wx_st.clone());
                }
            }
            Hit::WxResult(i) => {
                if let Some(p) = self.wx.results.get(i).cloned() {
                    if self.focus != Field::None {
                        self.blur();
                    }
                    if let Ok(mut g) = self.wx_st.lock() {
                        g.place = Some(p);
                        g.now = None;
                        g.results.clear();
                        g.searched = false;
                        weather::save(&g);
                    }
                    self.wx_query.clear();
                    weather::fetch(self.hwnd.0 as isize, WM_APP_WX, self.wx_st.clone());
                    if let Ok(g) = self.wx_st.lock() {
                        self.wx = g.clone();
                    }
                }
            }
            Hit::WxUnits => {
                if let Ok(mut g) = self.wx_st.lock() {
                    g.fahrenheit = !g.fahrenheit;
                    g.now = None;
                    weather::save(&g);
                }
                weather::fetch(self.hwnd.0 as isize, WM_APP_WX, self.wx_st.clone());
                if let Ok(g) = self.wx_st.lock() {
                    self.wx = g.clone();
                }
            }
            Hit::WalletBox => self.focus_on(Field::Wallet),
            Hit::WalletPaste => {
                if let Some(t) = sys::clipboard_text(self.hwnd) {
                    self.wal_addr = t.trim().chars().take(120).collect();
                    self.click_tools(Hit::WalletGo);
                }
            }
            Hit::WalletGo => {
                let a = self.wal_addr.trim().to_string();
                if !a.is_empty() {
                    if self.focus != Field::None {
                        self.blur();
                    }
                    wallet::lookup(a, self.hwnd.0 as isize, WM_APP_WALLET, self.wal_st.clone());
                    if let Ok(g) = self.wal_st.lock() {
                        self.wal = g.clone();
                    }
                }
            }
            Hit::Tool(i) => match i {
                0 | 1 | 2 => {
                    self.job_kind = [JobKind::Mp3, JobKind::Shrink, JobKind::Gif][i];
                    self.open_tool_view(View::Convert);
                }
                3 => self.open_tool_view(View::Picker),
                4 => self.open_tool_view(View::Timer),
                5 => self.open_tool_view(View::Qr),
                6 => self.open_currency(),
                7 => self.open_tool_view(View::Notes),
                _ => {
                    self.open_tool_view(View::Wallet);
                    if self.wal.report.is_none() {
                        self.focus_on(Field::Wallet);
                    }
                }
            },
            Hit::NotesBox => {
                if self.notes.is_empty() {
                    self.new_note();
                } else {
                    self.focus_on(Field::Notes);
                }
            }
            Hit::NoteNew => self.new_note(),
            Hit::NoteItem(i) => {
                if i != self.note_sel {
                    if self.focus != Field::None {
                        self.blur();
                    }
                    let id = self.notes.get(i).map(|n| n.id.clone());
                    self.leave_note();
                    self.note_sel = id.and_then(|id| self.notes.iter().position(|n| n.id == id)).unwrap_or(0);
                }
            }
            Hit::NoteDel => {
                if self.focus != Field::None {
                    self.blur();
                }
                if self.note_sel < self.notes.len() {
                    let n = self.notes.remove(self.note_sel);
                    self.notes_dirty = false;
                    sys::delete_note(&n.id);
                    self.note_sel = self.note_sel.min(self.notes.len().saturating_sub(1));
                    self.toast("Note moved to the Recycle Bin");
                }
            }
            Hit::NotesCopy => {
                if let Some(n) = self.notes.get(self.note_sel) {
                    if sys::set_clipboard_text(self.hwnd, &n.text) {
                        self.toast("Note copied");
                    }
                }
            }
            Hit::NotesOpen => {
                self.save_note();
                if let Some(p) = self.notes.get(self.note_sel).and_then(|n| sys::note_path(&n.id)) {
                    if p.exists() {
                        sys::launch(&p.to_string_lossy());
                    }
                }
            }
            Hit::TimerPreset(i) => {
                self.timer_total = TIMER_PRESETS[i] * 60;
                self.timer_left = self.timer_total as f32;
                self.timer_end = None;
            }
            Hit::TimerMinus | Hit::TimerPlus => {
                let d: f32 = if h == Hit::TimerPlus { 60.0 } else { -60.0 };
                match self.timer_end {
                    Some(end) => {
                        let left = (self.timer_remaining() + d).max(1.0);
                        let _ = end;
                        self.timer_end = Some(Instant::now() + std::time::Duration::from_secs_f32(left));
                    }
                    None => {
                        self.timer_left = (self.timer_left + d).clamp(60.0, 24.0 * 3600.0);
                        self.timer_total = self.timer_left.round() as u32;
                    }
                }
            }
            Hit::TimerStart => match self.timer_end {
                Some(_) => {
                    self.timer_left = self.timer_remaining();
                    self.timer_end = None;
                }
                None => {
                    if self.timer_left < 1.0 {
                        self.timer_left = self.timer_total as f32;
                    }
                    self.timer_done = None;
                    self.timer_end = Some(Instant::now() + std::time::Duration::from_secs_f32(self.timer_left));
                }
            },
            Hit::TimerReset => {
                self.timer_end = None;
                self.timer_left = self.timer_total as f32;
                self.timer_done = None;
            }
            Hit::QrBox => self.focus_on(Field::Qr),
            Hit::QrSave => match &self.qr {
                Some((cells, w)) => match tools::save_qr_png(cells, *w) {
                    Ok(p) => {
                        self.toast("Saved to your Pictures folder");
                        tools::show_in_folder(&p);
                    }
                    Err(_) => self.toast("Couldn't save the picture"),
                },
                None => self.toast("Type a link first"),
            },
            Hit::QrCopy => {
                if !self.qr_text.trim().is_empty() && sys::set_clipboard_text(self.hwnd, self.qr_text.trim()) {
                    self.toast("Link copied");
                }
            }
            Hit::PickStart => {
                if tools::picking() {
                    tools::stop_pick();
                } else if tools::start_pick(self.hwnd, WM_APP_PICK) {
                    self.pick_live = tools::pixel_under_cursor();
                }
            }
            Hit::PickCopy => {
                if let Some(c) = self.picked {
                    sys::set_clipboard_text(self.hwnd, &format!("#{:06X}", c));
                    self.toast(&format!("Copied #{:06X}", c));
                }
            }
            Hit::PickAccent => {
                if let Some(c) = self.picked {
                    self.apply_accent(c);
                }
            }
            Hit::PickRecent(i) => {
                if let Some(c) = self.pick_hist.get(i).copied() {
                    self.picked = Some(c);
                    sys::set_clipboard_text(self.hwnd, &format!("#{:06X}", c));
                    self.toast(&format!("Copied #{:06X}", c));
                }
            }
            Hit::JobChoose => {
                if !matches!(self.job_state, JobState::Working(_) | JobState::Choosing) {
                    tools::spawn_job(self.job_kind, self.hwnd.0 as isize, WM_APP_JOB, self.job.clone());
                }
            }
            Hit::JobShow => {
                if let JobState::Done(p, _) = &self.job_state {
                    tools::show_in_folder(p);
                }
            }
            other => self.click_currency(other),
        }
    }

    pub fn tools_label(&self) -> Option<String> {
        Some(match self.hover {
            Hit::Quote => "From greatquotes.org  ·  click for another".into(),
            Hit::Markets => {
                let age = self.board.fetched.map(|t| t.elapsed().as_secs() / 60);
                match age {
                    Some(0) => "Yahoo Finance  ·  stocks delayed ~15 min  ·  updated just now".into(),
                    Some(m) => format!("Yahoo Finance  ·  stocks delayed ~15 min  ·  updated {} min ago  ·  click to refresh", m),
                    None => "Yahoo Finance  ·  loading prices…".into(),
                }
            }
            Hit::DevicesCard => "Device batteries  ·  open Bluetooth settings".into(),
            Hit::ShotArea => "Drag over an area, or click a window".into(),
            Hit::ShotFull => "Every screen at once".into(),
            Hit::ShotEdit => "Blur, paint, crop, add arrows or text to any picture".into(),
            Hit::ShotFolder => "Open your Screenshots folder".into(),
            Hit::WeatherCard => match &self.wx.place {
                Some(p) => format!("Weather in {}  ·  Open-Meteo.com", p.label()),
                None => "Weather: search any city. BioIsland never uses your location".into(),
            },
            Hit::WxUnits => "Switch between °C and °F".into(),
            Hit::WxChange => "Search another city".into(),
            Hit::WxResult(_) => "Show the weather here".into(),
            Hit::WalletPaste => "Paste an address from your clipboard and look it up".into(),
            Hit::Tool(i) => TOOLS[i].hint.into(),
            Hit::Dot(0) => "Home".into(),
            Hit::Dot(_) => "Tools".into(),
            _ => match self.view {
                View::Notes => {
                    if self.focus == Field::Notes {
                        "Typing  ·  Enter for a new line, Esc to stop".into()
                    } else {
                        match self.notes.len() {
                            0 => "Notes save by themselves".into(),
                            1 => "1 note  ·  saved automatically".into(),
                            n => format!("{} notes  ·  saved automatically  ·  scroll the list for more", n),
                        }
                    }
                }
                View::Timer => "The countdown shows in the island while it runs".into(),
                View::Weather => "Weather data by Open-Meteo.com  ·  places from GeoNames  ·  your location is never used".into(),
                View::Wallet => "Public data only: an address is all it needs. Never type a recovery phrase or private key anywhere".into(),
                View::Qr => "Scan it with your phone's camera to open the link".into(),
                View::Picker => {
                    if tools::picking() {
                        "Click anywhere to pick  ·  right-click cancels".into()
                    } else {
                        "Picked colors are copied as hex codes".into()
                    }
                }
                View::Convert => "Files are saved next to the original".into(),
                View::Currency => self.currency_label(),
                View::Main if self.page.p > 0.5 => "Scroll or click the dots to switch pages".into(),
                _ => return None,
            },
        })
    }

    // ---------- drawing ----------

    /// Wrapped text. With `bottom`, overflowing text keeps its last lines visible.
    pub fn wrapped(&mut self, s: &str, r: R, size: f32, weight: i32, c: Col, bottom: bool) -> f32 {
        let f = self.fmt(size, weight, 10, false);
        let ws = wide(s);
        unsafe {
            let Ok(layout) = self.dw.CreateTextLayout(&ws, &f, r.w, 10_000.0) else { return 0.0 };
            let mut m = DWRITE_TEXT_METRICS::default();
            let _ = layout.GetMetrics(&mut m);
            let y = if bottom && m.height > r.h { r.y + r.h - m.height } else { r.y };
            let rt = self.rt().clone();
            rt.PushAxisAlignedClip(&r.d2(), D2D1_ANTIALIAS_MODE_ALIASED);
            rt.DrawTextLayout(Vector2 { x: r.x, y }, &layout, self.color(c), D2D1_DRAW_TEXT_OPTIONS_NONE);
            rt.PopAxisAlignedClip();
            m.height
        }
    }

    fn measure(&mut self, s: &str, w: f32, size: f32, weight: i32) -> f32 {
        let f = self.fmt(size, weight, 10, false);
        let ws = wide(s);
        unsafe {
            let Ok(layout) = self.dw.CreateTextLayout(&ws, &f, w, 10_000.0) else { return 0.0 };
            let mut m = DWRITE_TEXT_METRICS::default();
            let _ = layout.GetMetrics(&mut m);
            m.height
        }
    }

    /// Home page and Tools page side by side; `page` slides between them.
    pub fn draw_pages(&mut self, ox: f32, oy: f32) {
        let p = self.page.p;
        if p < 0.999 {
            self.draw_main(ox - p * PANEL_W, oy);
        }
        if p > 0.001 {
            self.draw_tools(ox + (1.0 - p) * PANEL_W, oy);
        }
        if self.page.moving() {
            self.hits.clear();
        }
    }

    fn draw_tools(&mut self, ox: f32, oy: f32) {
        let y1 = oy + PAD;
        let th = 130.0;
        let devs = self.devs.clone();
        let has_devs = !devs.is_empty();
        let (qw, ww, nw) = if has_devs { (176.0, 150.0, 210.0) } else { (300.0, 158.0, 210.0) };
        let qr = R::new(ox + PAD, y1, qw, th);
        let wr = R::new(qr.x + qr.w + 10.0, y1, ww, th);
        let nr = R::new(wr.x + wr.w + 10.0, y1, nw, th);
        let dr = R::new(nr.x + nr.w + 10.0, y1, ox + PANEL_W - PAD - (nr.x + nr.w + 10.0), th);

        // quote card
        let (tb, hot) = (self.tile_bg(), self.hot());
        self.tile(qr, 22.0, tb, hot, Hit::Quote);
        self.hit(qr, Hit::Quote);
        let mark = self.acc().mix(WHITE, 0.35);
        self.text("\u{201C}", R::new(qr.x + 12.0, qr.y + 2.0, 40.0, 44.0), 40.0, 700, mark, 0);
        if let Some((text, author)) = self.quote() {
            let area = R::new(qr.x + 18.0, qr.y + 34.0, qr.w - 36.0, qr.h - 62.0);
            let mut size = 15.0;
            while size > 10.5 && self.measure(&text, area.w, size, 600) > area.h {
                size -= 0.5;
            }
            self.wrapped(&text, area, size, 600, WHITE, false);
            self.text(&format!("— {}", author), R::new(qr.x + 18.0, qr.y + qr.h - 28.0, qr.w - 36.0, 18.0), 11.5, 500, WHITE.a(0.65), 0);
        } else {
            self.text("No quotes yet", R::new(qr.x, qr.y, qr.w, qr.h), 13.0, 500, WHITE.a(0.5), 1);
        }

        self.draw_weather_card(wr, tb, hot);

        // markets card
        self.tile(nr, 22.0, tb, hot, Hit::Markets);
        self.hit(nr, Hit::Markets);
        self.icon('\u{E9D2}', nr.x + 22.0, nr.y + 22.0, 13.0, WHITE);
        self.text("Markets", R::new(nr.x + 38.0, nr.y + 12.0, nr.w - 50.0, 20.0), 13.0, 650, WHITE, 0);
        let board = self.board.clone();
        for (i, t) in markets::TICKERS.iter().enumerate() {
            let y = nr.y + 40.0 + i as f32 * 21.0;
            self.text(t.name, R::new(nr.x + 14.0, y, 84.0, 18.0), 11.5, 600, WHITE.a(0.85), 0);
            match board.prices[i] {
                Some(p) => {
                    let ch = p.change_pct();
                    let up = ch >= 0.0;
                    let col = if p.prev <= 0.0 {
                        WHITE.a(0.5)
                    } else if up {
                        Col::hex(0x4CD964, 1.0)
                    } else {
                        Col::hex(0xFF6B6B, 1.0)
                    };
                    self.text(&format!("${}", currency::money_2(p.price)), R::new(nr.x + 96.0, y, 60.0, 18.0), 11.5, 600, WHITE, 2);
                    let pct = if p.prev > 0.0 { format!("{}{:.2}%", if up { "+" } else { "" }, ch) } else { "–".into() };
                    self.text(&pct, R::new(nr.x + 156.0, y, nr.w - 166.0, 18.0), 11.0, 650, col, 2);
                }
                None => {
                    let s = if board.busy || board.fetched.is_none() { "…" } else { "n/a" };
                    self.text(s, R::new(nr.x + 96.0, y, nr.w - 106.0, 18.0), 11.5, 500, WHITE.a(0.5), 2);
                }
            }
        }

        // device batteries (only devices that report one)
        if has_devs {
            self.tile(dr, 22.0, tb, hot, Hit::DevicesCard);
            self.hit(dr, Hit::DevicesCard);
            self.icon(IC_DEVICES, dr.x + 22.0, dr.y + 22.0, 14.0, WHITE);
            self.text("Devices", R::new(dr.x + 38.0, dr.y + 12.0, dr.w - 50.0, 20.0), 13.0, 650, WHITE, 0);
            for (i, d) in devs.iter().take(3).enumerate() {
                let y = dr.y + 42.0 + i as f32 * 28.0;
                self.icon(battery::icon_for(&d.name), dr.x + 20.0, y + 9.0, 12.0, WHITE.a(0.85));
                self.text(&d.name, R::new(dr.x + 34.0, y, dr.w - 80.0, 18.0), 11.5, 500, WHITE.a(0.9), 0);
                let low = d.percent <= 20;
                let col = if low { Col::hex(0xE5534B, 1.0) } else { self.acc().mix(WHITE, 0.45) };
                self.text(&format!("{}%", d.percent), R::new(dr.x + dr.w - 50.0, y, 38.0, 18.0), 11.5, 650, col, 2);
                let bar = R::new(dr.x + 34.0, y + 19.0, dr.w - 48.0, 3.0);
                self.fill_rr(bar, 1.5, WHITE.a(0.15));
                self.fill_rr(R::new(bar.x, bar.y, (bar.w * d.percent as f32 / 100.0).max(3.0), bar.h), 1.5, col);
            }
        }

        // tool tiles
        let y2 = y1 + th + 10.0;
        let n = TOOLS.len() as f32;
        let bw = (PANEL_W - 2.0 * PAD - 10.0 * (n - 1.0)) / n;
        let x0 = ox + PAD;
        let stride = bw + 10.0;
        let order = self.tool_order.clone();
        let mut lifted = None;
        for (slot, &i) in order.iter().enumerate() {
            let r = R::new(x0 + slot as f32 * stride, y2, bw, 86.0);
            if let Some(x) = self.drag_x(Row::Tools, i, x0, stride, order.len()) {
                lifted = Some((i, R::new(x, y2 - 3.0, bw, 86.0)));
                continue;
            }
            self.draw_tool_btn(i, r, bw, tb, hot);
            self.hit(r, Hit::Tool(i));
        }
        if let Some((i, r)) = lifted {
            self.fill_rr(R::new(r.x + 2.0, r.y + 6.0, r.w, r.h), 20.0, Col(0.0, 0.0, 0.0, 0.35));
            self.draw_tool_btn(i, r, bw, tb, hot);
        }
    }

    fn draw_tool_btn(&mut self, i: usize, r: R, bw: f32, tb: Col, hot: Col) {
        let t = &TOOLS[i];
        let label_size = if bw < 75.0 { 10.0 } else if bw < 100.0 { 10.5 } else { 11.5 };
        let h = Hit::Tool(i);
        self.tile(r, 20.0, tb, hot, h);
        let a = self.hv(h);
        self.icon(t.icon, r.cx(), r.cy() - 11.0, 19.0 + 2.0 * a, WHITE.a(0.92));
        self.text(t.label, R::new(r.x + 2.0, r.cy() + 12.0, r.w - 4.0, 18.0), label_size, 600, WHITE.a(0.85), 1);
        if i == 4 && self.timer_end.is_some() {
            self.circle(r.x + r.w - 14.0, r.y + 14.0, 4.0, self.acc().mix(WHITE, 0.3));
        }
    }

    pub fn draw_notes(&mut self, ox: f32, oy: f32) {
        self.header(ox, oy, "Notes", false, false);
        let right = ox + PANEL_W - PAD;
        let has = self.note_sel < self.notes.len();
        // buttons: New note (accent), Open in Notepad, Copy, Delete
        let new = R::new(right - 110.0, oy + PAD, 110.0, 32.0);
        let (acc, hot) = (self.acc(), self.acc().mix(WHITE, 0.15));
        self.tile(new, 16.0, acc, hot, Hit::NoteNew);
        self.hit(new, Hit::NoteNew);
        let fg = self.on_acc();
        self.icon('\u{E710}', new.x + 20.0, new.cy(), 12.0, fg);
        self.text("New note", R::new(new.x + 30.0, new.y, new.w - 36.0, new.h), 12.5, 650, fg, 1);
        if has {
            let del = R::new(new.x - 42.0, oy + PAD, 32.0, 32.0);
            self.small_btn(del, Hit::NoteDel);
            self.icon('\u{E74D}', del.cx(), del.cy(), 13.0, WHITE.a(0.9));
            let copy = R::new(del.x - 70.0, oy + PAD, 62.0, 32.0);
            self.small_btn(copy, Hit::NotesCopy);
            self.text("Copy", copy, 12.0, 600, WHITE, 1);
            let open = R::new(copy.x - 128.0, oy + PAD, 120.0, 32.0);
            self.small_btn(open, Hit::NotesOpen);
            self.text("Open in Notepad", open, 12.0, 600, WHITE, 1);
        }

        // list of notes on the left
        let list = R::new(ox + PAD, oy + 58.0, 214.0, 192.0);
        self.fill_rr(list, 14.0, WHITE.a(0.05));
        let row_h = 46.0;
        let n = self.notes.len();
        self.note_scroll = self.note_scroll.min(n.saturating_sub(4));
        if n == 0 {
            self.text("No notes yet", R::new(list.x, list.y, list.w, list.h), 12.5, 500, WHITE.a(0.45), 1);
        }
        for vi in 0..4 {
            let i = self.note_scroll + vi;
            if i >= n {
                break;
            }
            let r = R::new(list.x + 4.0, list.y + 4.0 + vi as f32 * (row_h + 1.0), list.w - 8.0, row_h);
            let h = Hit::NoteItem(i);
            let sel = i == self.note_sel;
            let a = self.hv(h);
            if sel {
                self.fill_rr(r, 10.0, self.acc().a(0.32));
            } else if a > 0.0 {
                self.fill_rr(r, 10.0, WHITE.a(0.07 * a));
            }
            self.hit(r, h);
            let (title, when, prev) = {
                let note = &self.notes[i];
                (note.title(), sys::when(note.modified), note.preview())
            };
            self.text(&title, R::new(r.x + 10.0, r.y + 5.0, r.w - 20.0, 18.0), 12.5, 650, WHITE.a(0.95), 0);
            self.text(&format!("{}   {}", when, prev), R::new(r.x + 10.0, r.y + 24.0, r.w - 20.0, 16.0), 11.0, 500, WHITE.a(0.5), 0);
        }
        if n > 4 {
            // a thin scroll hint
            let track = R::new(list.x + list.w - 5.0, list.y + 10.0, 2.5, list.h - 20.0);
            let k = 4.0 / n as f32;
            let pos = self.note_scroll as f32 / (n - 4) as f32;
            let th = (track.h * k).max(18.0);
            self.fill_rr(R::new(track.x, track.y + (track.h - th) * pos, track.w, th), 1.25, WHITE.a(0.3));
        }

        // the open note on the right
        let focused = self.focus == Field::Notes;
        let bx = R::new(list.x + list.w + 10.0, oy + 58.0, right - (list.x + list.w + 10.0), 192.0);
        self.fill_rr(bx, 14.0, WHITE.a(if focused { 0.1 } else { 0.06 }));
        if focused {
            self.stroke_rr(bx.inset(0.75), 14.0, self.acc().mix(WHITE, 0.3), 1.5);
        }
        self.hit(bx, Hit::NotesBox);
        let area = bx.inset(14.0);
        let text = self.notes.get(self.note_sel).map(|n| n.text.clone()).unwrap_or_default();
        if text.is_empty() && !focused {
            let msg = if n == 0 { "Click here or New note to start writing." } else { "Empty note. Click here and type." };
            self.text(msg, R::new(area.x, area.y, area.w, 20.0), 13.0, 400, WHITE.a(0.45), 0);
        } else {
            // long notes show their end while you type, like a real editor scrolled down
            let lines: Vec<&str> = text.split('\n').collect();
            let shown = if focused && lines.len() > 9 { lines[lines.len() - 9..].join("\n") } else { text.clone() };
            let shown = format!("{}{}", shown, if focused { "|" } else { "" });
            self.wrapped(&shown, area, 13.0, 400, WHITE.a(0.92), true);
        }
    }

    pub fn draw_timer(&mut self, ox: f32, oy: f32) {
        self.header(ox, oy, "Timer", false, false);
        let left = self.timer_remaining().ceil() as u64;
        let t = if left >= 3600 {
            format!("{}:{:02}:{:02}", left / 3600, (left / 60) % 60, left % 60)
        } else {
            format!("{:02}:{:02}", left / 60, left % 60)
        };
        let running = self.timer_end.is_some();
        let col = if self.timer_flashing() { self.acc().mix(WHITE, 0.4) } else { WHITE };
        self.text(&t, R::new(ox, oy + 46.0, PANEL_W, 66.0), 52.0, 300, col, 1);
        let bar = R::new(ox + (PANEL_W - 300.0) / 2.0, oy + 116.0, 300.0, 4.0);
        self.fill_rr(bar, 2.0, WHITE.a(0.15));
        let f = if self.timer_total > 0 { (self.timer_remaining() / self.timer_total as f32).clamp(0.0, 1.0) } else { 0.0 };
        self.fill_rr(R::new(bar.x, bar.y, (bar.w * f).max(4.0), bar.h), 2.0, self.acc().mix(WHITE, 0.3));

        let cw = 62.0;
        let gap = 8.0;
        let total = TIMER_PRESETS.len() as f32 * cw + (TIMER_PRESETS.len() as f32 - 1.0) * gap;
        let x0 = ox + (PANEL_W - total) / 2.0;
        for (i, m) in TIMER_PRESETS.iter().enumerate() {
            let r = R::new(x0 + i as f32 * (cw + gap), oy + 134.0, cw, 30.0);
            let h = Hit::TimerPreset(i);
            let sel = self.timer_total == m * 60;
            let (base, hot) = if sel { (self.acc(), self.acc().mix(WHITE, 0.15)) } else { (WHITE.a(0.08), self.hot()) };
            self.tile(r, 15.0, base, hot, h);
            self.hit(r, h);
            let fg = if sel { self.on_acc() } else { WHITE };
            self.text(&format!("{} min", m), r, 12.0, 600, fg, 1);
        }

        let widths = [84.0, 150.0, 84.0, 84.0];
        let total: f32 = widths.iter().sum::<f32>() + 30.0;
        let mut x = ox + (PANEL_W - total) / 2.0;
        let y = oy + 182.0;
        let labels = ["− 1 min", if running { "Pause" } else { "Start" }, "Reset", "+ 1 min"];
        let hits = [Hit::TimerMinus, Hit::TimerStart, Hit::TimerReset, Hit::TimerPlus];
        for i in 0..4 {
            let r = R::new(x, y, widths[i], 40.0);
            if i == 1 {
                let (acc, hot) = (self.acc(), self.acc().mix(WHITE, 0.15));
                self.tile(r, 20.0, acc, hot, hits[i]);
                self.hit(r, hits[i]);
                let fg = self.on_acc();
                self.text(labels[i], r, 14.0, 650, fg, 1);
            } else {
                self.small_btn(r, hits[i]);
                self.text(labels[i], r, 12.5, 600, WHITE, 1);
            }
            x += widths[i] + 10.0;
        }
    }

    pub fn draw_qr(&mut self, ox: f32, oy: f32) {
        self.header(ox, oy, "QR code", false, false);
        let focused = self.focus == Field::Qr;
        let bx = R::new(ox + PAD, oy + 64.0, 440.0, 40.0);
        self.fill_rr(bx, 13.0, WHITE.a(if focused { 0.12 } else { 0.08 }));
        if focused {
            self.stroke_rr(bx.inset(0.75), 13.0, self.acc().mix(WHITE, 0.3), 1.5);
        }
        self.hit(bx, Hit::QrBox);
        let tr = R::new(bx.x + 14.0, bx.y, bx.w - 28.0, bx.h);
        if self.qr_text.is_empty() && !focused {
            self.text("Click here and paste or type a link", tr, 13.0, 400, WHITE.a(0.45), 0);
        } else {
            let n = self.qr_text.chars().count();
            let tail: String = self.qr_text.chars().skip(n.saturating_sub(60)).collect();
            self.text(&format!("{}{}", tail, if focused { "|" } else { "" }), tr, 13.0, 500, WHITE, 0);
        }
        let save = R::new(bx.x, bx.y + 54.0, 130.0, 38.0);
        let (acc, hot) = (self.acc(), self.acc().mix(WHITE, 0.15));
        self.tile(save, 19.0, acc, hot, Hit::QrSave);
        self.hit(save, Hit::QrSave);
        let fg = self.on_acc();
        self.text("Save picture", save, 12.5, 650, fg, 1);
        let copy = R::new(save.x + save.w + 10.0, save.y, 100.0, 38.0);
        self.small_btn(copy, Hit::QrCopy);
        self.text("Copy link", copy, 12.5, 600, WHITE, 1);
        self.wrapped(
            "Click the box, press Ctrl+V to paste a link, then save the code as a picture. It goes to your Pictures folder.",
            R::new(bx.x, save.y + 52.0, 430.0, 40.0),
            11.5,
            400,
            WHITE.a(0.55),
            false,
        );

        let side = 180.0;
        let q = R::new(ox + PANEL_W - PAD - side, oy + 60.0, side, side);
        if let Some((cells, w)) = self.qr.clone() {
            self.fill_rr(q, 16.0, WHITE);
            let inner = q.inset(12.0);
            let m = inner.w / w as f32;
            let dark = Col(0.05, 0.05, 0.07, 1.0);
            for y in 0..w {
                let mut x = 0;
                while x < w {
                    if cells[y * w + x] {
                        // merge runs of dark modules into one rectangle
                        let start = x;
                        while x < w && cells[y * w + x] {
                            x += 1;
                        }
                        let r = R::new(inner.x + start as f32 * m, inner.y + y as f32 * m, (x - start) as f32 * m + 0.4, m + 0.4);
                        self.fill_rr(r, 0.0, dark);
                    } else {
                        x += 1;
                    }
                }
            }
        } else {
            self.fill_rr(q, 16.0, WHITE.a(0.06));
            self.icon('\u{ED14}', q.cx(), q.cy() - 8.0, 34.0, WHITE.a(0.35));
            self.text("Your code appears here", R::new(q.x, q.cy() + 26.0, q.w, 18.0), 11.5, 500, WHITE.a(0.45), 1);
        }
    }

    pub fn draw_picker(&mut self, ox: f32, oy: f32) {
        self.header(ox, oy, "Color picker", false, false);
        let picking = tools::picking();
        let c = if picking { self.pick_live } else { self.picked.unwrap_or(self.accent) };
        let col = Col::hex(c, 1.0);
        let (cx, cy) = (ox + PAD + 70.0, oy + 140.0);
        self.circle(cx, cy, 62.0, col);
        self.ring(cx, cy, 63.0, WHITE.a(0.25), 1.5);
        let x = ox + 190.0;
        self.text(&format!("#{:06X}", c), R::new(x, oy + 66.0, 300.0, 36.0), 28.0, 650, WHITE, 0);
        let (r, g, b) = ((c >> 16) & 255, (c >> 8) & 255, c & 255);
        self.text(&format!("RGB {}, {}, {}", r, g, b), R::new(x, oy + 102.0, 300.0, 20.0), 13.0, 500, WHITE.a(0.65), 0);

        let start = R::new(x, oy + 134.0, 190.0, 40.0);
        let (acc, hot) = (self.acc(), self.acc().mix(WHITE, 0.15));
        self.tile(start, 20.0, acc, hot, Hit::PickStart);
        self.hit(start, Hit::PickStart);
        let fg = self.on_acc();
        self.text(if picking { "Click anywhere…" } else { "Pick from screen" }, start, 13.0, 650, fg, 1);
        if self.picked.is_some() && !picking {
            let copy = R::new(start.x + start.w + 10.0, start.y, 100.0, 40.0);
            self.small_btn(copy, Hit::PickCopy);
            self.text("Copy hex", copy, 12.5, 600, WHITE, 1);
            let use_ = R::new(copy.x + copy.w + 10.0, start.y, 120.0, 40.0);
            self.small_btn(use_, Hit::PickAccent);
            self.text("Use as accent", use_, 12.5, 600, WHITE, 1);
        }
        let hist = self.pick_hist.clone();
        if !hist.is_empty() {
            self.text("Recent", R::new(x, oy + 190.0, 60.0, 30.0), 11.5, 600, WHITE.a(0.55), 0);
            for (i, hc) in hist.iter().enumerate() {
                let hx = x + 74.0 + i as f32 * 36.0;
                let h = Hit::PickRecent(i);
                let rr = 12.0 + 2.0 * self.hv(h);
                self.circle(hx, oy + 205.0, rr, Col::hex(*hc, 1.0));
                self.ring(hx, oy + 205.0, rr, WHITE.a(0.3), 1.0);
                self.hit(R::new(hx - 16.0, oy + 189.0, 32.0, 32.0), h);
            }
        }
    }

    pub fn draw_convert(&mut self, ox: f32, oy: f32) {
        let (title, desc) = match self.job_kind {
            JobKind::Mp3 => ("MP4 to MP3", "Pick a video or audio file. BioIsland saves an MP3 (256 kbps) right next to it."),
            JobKind::Shrink => (
                "Shrink image",
                "Pick a picture. BioIsland saves a smaller JPEG next to it, at most 1920 pixels on its longest side.",
            ),
            JobKind::Gif => (
                "Make a GIF",
                "Pick a video or a picture. Videos become a looping GIF (10 frames a second, 480 pixels wide, up to 15 seconds).",
            ),
        };
        self.header(ox, oy, title, false, false);
        self.wrapped(desc, R::new(ox + PAD, oy + 62.0, 560.0, 40.0), 13.0, 400, WHITE.a(0.7), false);
        let busy = matches!(self.job_state, JobState::Working(_) | JobState::Choosing);
        let choose = R::new(ox + PAD, oy + 110.0, 180.0, 40.0);
        let (acc, hot) = (self.acc(), self.acc().mix(WHITE, 0.15));
        let base = if busy { acc.a(0.45) } else { acc };
        self.tile(choose, 20.0, base, hot, Hit::JobChoose);
        self.hit(choose, Hit::JobChoose);
        let fg = self.on_acc();
        self.text("Choose a file…", choose, 13.0, 650, fg, 1);

        let sy = oy + 166.0;
        match self.job_state.clone() {
            JobState::Idle => {}
            JobState::Choosing => {
                self.text("Waiting for you to pick a file…", R::new(ox + PAD, sy, 600.0, 22.0), 13.0, 500, WHITE.a(0.7), 0)
            }
            JobState::Working(p) => {
                let bar = R::new(ox + PAD, sy + 8.0, 420.0, 6.0);
                self.fill_rr(bar, 3.0, WHITE.a(0.15));
                self.fill_rr(R::new(bar.x, bar.y, (bar.w * p).max(6.0), bar.h), 3.0, self.acc().mix(WHITE, 0.3));
                self.text(&format!("Working… {}%", (p * 100.0).round() as i32), R::new(bar.x + bar.w + 14.0, sy, 160.0, 22.0), 13.0, 600, WHITE, 0);
            }
            JobState::Done(path, msg) => {
                let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                self.icon('\u{E73E}', ox + PAD + 9.0, sy + 11.0, 13.0, self.acc().mix(WHITE, 0.4));
                self.text(&msg, R::new(ox + PAD + 26.0, sy, 480.0, 22.0), 13.0, 600, WHITE, 0);
                self.text(&name, R::new(ox + PAD + 26.0, sy + 22.0, 480.0, 20.0), 12.0, 400, WHITE.a(0.6), 0);
                let show = R::new(ox + PANEL_W - PAD - 130.0, sy + 2.0, 130.0, 36.0);
                self.small_btn(show, Hit::JobShow);
                self.text("Show in folder", show, 12.5, 600, WHITE, 1);
            }
            JobState::Failed(e) => {
                self.wrapped(&format!("Couldn't do it: {}", e), R::new(ox + PAD, sy, PANEL_W - 2.0 * PAD, 44.0), 12.5, 500, Col::hex(0xFF8A80, 1.0), false);
            }
        }
    }

    /// Timer in the resting pill.
    pub fn draw_pill_timer(&mut self, panel: R, with_media: bool) {
        let flashing = self.timer_flashing();
        if self.timer_end.is_none() && !flashing {
            return;
        }
        let left = self.timer_remaining().ceil() as u64;
        let t = if flashing && self.timer_end.is_none() {
            "Time's up".to_string()
        } else if left >= 3600 {
            format!("{}:{:02}:{:02}", left / 3600, (left / 60) % 60, left % 60)
        } else {
            format!("{}:{:02}", left / 60, left % 60)
        };
        let col = self.acc().mix(WHITE, 0.5);
        if with_media {
            self.text(&t, R::new(panel.x + panel.w - 84.0, panel.y, 70.0, panel.h), 13.5, 650, col, 2);
        } else {
            self.icon('\u{E916}', panel.x + 25.0, panel.cy(), 13.5, col);
            self.text(&t, R::new(panel.x + 39.0, panel.y, panel.w - 52.0, panel.h), 14.0, 650, WHITE, 1);
        }
    }
}

// ---------------- currency converter ----------------

const IC_STAR: char = '\u{E734}';
const IC_STAR_FILLED: char = '\u{E735}';
const IC_SWAP: char = '\u{E8AB}';
const IC_DOWN: char = '\u{E70D}';

fn civil_date(unix: u64) -> String {
    // days since 1970-01-01 -> y/m/d (Howard Hinnant's algorithm)
    let z = (unix / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{} {}, {}", &cal::MONTHS[(m - 1) as usize][..3], d, y)
}

impl App {
    pub fn cur_amount_value(&self) -> f64 {
        self.cur_amount.replace(',', "").trim().parse().unwrap_or(0.0)
    }

    pub fn save_currency_prefs(&self) {
        sys::set_setting("cur_from", &self.cur_from);
        sys::set_setting("cur_to", &self.cur_to);
        sys::set_setting("cur_favs", &self.cur_favs.join(","));
    }

    pub fn open_currency(&mut self) {
        let cur = self.rates.lock().map(|g| g.clone()).unwrap_or_default();
        self.cur_rates = cur.clone();
        currency::refresh_if_stale(&cur, self.rates_busy.clone(), self.hwnd.0 as isize, WM_APP_RATES, self.rates.clone());
        self.cur_pick = None;
        self.go(View::Currency);
    }

    /// Codes shown in the picker: favorites first, then A to Z, filtered by the search box.
    pub fn cur_list(&self) -> Vec<String> {
        let q = self.cur_search.trim().to_lowercase();
        let mut codes: Vec<String> = if self.cur_rates.per_usd.is_empty() {
            currency::NAMES.iter().map(|(c, _)| c.to_string()).collect()
        } else {
            self.cur_rates.per_usd.iter().map(|(c, _)| c.clone()).collect()
        };
        codes.sort();
        codes.retain(|c| q.is_empty() || c.to_lowercase().contains(&q) || currency::name(c).to_lowercase().contains(&q));
        let (mut favs, rest): (Vec<String>, Vec<String>) = codes.into_iter().partition(|c| self.cur_favs.contains(c));
        favs.extend(rest);
        favs
    }

    pub fn currency_char(&mut self, c: u32) {
        let hwnd = self.hwnd;
        match self.focus {
            Field::Amount => match c {
                8 => {
                    self.cur_amount.pop();
                }
                13 | 27 => self.blur(),
                22 => {
                    if let Some(t) = sys::clipboard_text(hwnd) {
                        let t: String = t.chars().filter(|c| c.is_ascii_digit() || *c == '.' || *c == ',').take(18).collect();
                        if !t.is_empty() {
                            self.cur_amount = t;
                        }
                    }
                }
                _ => {
                    if let Some(ch) = char::from_u32(c) {
                        let ok = ch.is_ascii_digit() || ((ch == '.') && !self.cur_amount.contains('.')) || ch == ',';
                        if ok && self.cur_amount.len() < 18 {
                            self.cur_amount.push(ch);
                        }
                    }
                }
            },
            Field::CurSearch => match edit(&mut self.cur_search, &mut self.hi_sur, c, 30, false, hwnd) {
                Edit::Esc => self.blur(),
                Edit::Enter => {
                    if let Some(first) = self.cur_list().first().cloned() {
                        self.pick_currency(first);
                    }
                }
                Edit::Changed => self.cur_scroll = 0,
                Edit::Nothing => {}
            },
            _ => {}
        }
        self.render();
    }

    fn pick_currency(&mut self, code: String) {
        match self.cur_pick {
            Some(true) => self.cur_from = code,
            _ => self.cur_to = code,
        }
        self.cur_pick = None;
        self.cur_search.clear();
        if self.focus == Field::CurSearch {
            self.blur();
        }
        self.save_currency_prefs();
    }

    pub fn click_currency(&mut self, h: Hit) {
        match h {
            Hit::CurAmount => {
                self.cur_pick = None;
                self.focus_on(Field::Amount);
            }
            Hit::CurFrom | Hit::CurTo => {
                let from = h == Hit::CurFrom;
                if self.cur_pick == Some(from) {
                    self.cur_pick = None;
                } else {
                    self.cur_pick = Some(from);
                    self.cur_search.clear();
                    self.cur_scroll = 0;
                    self.focus_on(Field::CurSearch);
                }
            }
            Hit::CurSwap => {
                std::mem::swap(&mut self.cur_from, &mut self.cur_to);
                self.save_currency_prefs();
            }
            Hit::CurStar => {
                let c = self.cur_to.clone();
                if let Some(i) = self.cur_favs.iter().position(|f| *f == c) {
                    self.cur_favs.remove(i);
                    self.toast(&format!("Removed {} from favorites", c));
                } else {
                    self.cur_favs.push(c.clone());
                    self.toast(&format!("Added {} to favorites", c));
                }
                self.save_currency_prefs();
            }
            Hit::CurFav(i) => {
                if let Some(c) = self.cur_favs.get(i).cloned() {
                    if c == self.cur_to {
                        // clicking the one already shown swaps it into "from"
                        std::mem::swap(&mut self.cur_from, &mut self.cur_to);
                    } else {
                        self.cur_to = c;
                    }
                    self.save_currency_prefs();
                }
            }
            Hit::CurItem(i) => {
                if let Some(c) = self.cur_list().get(i).cloned() {
                    self.pick_currency(c);
                }
            }
            Hit::CurClose => {
                self.cur_pick = None;
                if self.focus == Field::CurSearch {
                    self.blur();
                }
            }
            Hit::CurSearchBox => self.focus_on(Field::CurSearch),
            Hit::CurLink => sys::launch("https://www.exchangerate-api.com"),
            _ => {}
        }
    }

    pub fn currency_label(&self) -> String {
        let busy = self.rates_busy.lock().map(|b| *b).unwrap_or(false);
        if self.cur_rates.per_usd.is_empty() {
            if busy {
                "Loading exchange rates…".into()
            } else {
                "Couldn't load exchange rates. Check your internet connection.".into()
            }
        } else {
            format!("Rates By Exchange Rate API  ·  updated {}", civil_date(self.cur_rates.updated))
        }
    }

    fn cur_chip(&mut self, r: R, code: &str, h: Hit, open: bool) {
        let (base, hot) = if open { (self.acc(), self.acc().mix(WHITE, 0.15)) } else { (WHITE.a(0.09), self.hot()) };
        self.tile(r, 14.0, base, hot, h);
        self.hit(r, h);
        let fg = if open { self.on_acc() } else { WHITE };
        self.text(code, R::new(r.x + 12.0, r.y, r.w - 30.0, r.h), 15.0, 700, fg, 0);
        self.icon(IC_DOWN, r.x + r.w - 16.0, r.cy(), 9.0, fg.a(0.8));
    }

    pub fn draw_currency(&mut self, ox: f32, oy: f32) {
        self.header(ox, oy, "Currency", false, false);
        let link = R::new(ox + PANEL_W - PAD - 200.0, oy + PAD, 200.0, 32.0);
        let lc = if self.hov(Hit::CurLink) { WHITE } else { self.acc().mix(WHITE, 0.55) };
        self.text("Rates By Exchange Rate API", link, 11.5, 600, lc, 2);
        self.hit(link, Hit::CurLink);

        let y = oy + 60.0;
        let focused = self.focus == Field::Amount;
        let amt = R::new(ox + PAD, y, 170.0, 44.0);
        self.fill_rr(amt, 14.0, WHITE.a(if focused { 0.12 } else { 0.08 }));
        if focused {
            self.stroke_rr(amt.inset(0.75), 14.0, self.acc().mix(WHITE, 0.3), 1.5);
        }
        let shown = format!("{}{}", self.cur_amount, if focused { "|" } else { "" });
        self.text(&shown, R::new(amt.x + 14.0, amt.y, amt.w - 28.0, amt.h), 19.0, 600, WHITE, 0);
        self.hit(amt, Hit::CurAmount);

        let from = R::new(amt.x + amt.w + 10.0, y + 2.0, 96.0, 40.0);
        let code_f = self.cur_from.clone();
        self.cur_chip(from, &code_f, Hit::CurFrom, self.cur_pick == Some(true));
        let swap = R::new(from.x + from.w + 8.0, y + 4.0, 36.0, 36.0);
        self.small_btn(swap, Hit::CurSwap);
        self.icon(IC_SWAP, swap.cx(), swap.cy(), 13.0, WHITE);
        let to = R::new(swap.x + swap.w + 8.0, y + 2.0, 96.0, 40.0);
        let code_t = self.cur_to.clone();
        self.cur_chip(to, &code_t, Hit::CurTo, self.cur_pick == Some(false));
        let star = R::new(to.x + to.w + 8.0, y + 4.0, 36.0, 36.0);
        self.small_btn(star, Hit::CurStar);
        let fav = self.cur_favs.contains(&self.cur_to);
        let sc = if fav { Col::hex(0xF6D55C, 1.0) } else { WHITE };
        self.icon(if fav { IC_STAR_FILLED } else { IC_STAR }, star.cx(), star.cy(), 14.0, sc);

        let amount = self.cur_amount_value();
        let result = self.cur_rates.convert(amount, &self.cur_from, &self.cur_to);
        let rx = star.x + star.w + 12.0;
        let rr = R::new(rx, y, ox + PANEL_W - PAD - rx, 44.0);
        match result {
            Some(v) => self.text(&format!("{} {}", currency::money(v), self.cur_to), rr, 21.0, 700, WHITE, 2),
            None => self.text("…", rr, 21.0, 700, WHITE.a(0.5), 2),
        }

        if self.cur_pick.is_some() {
            self.draw_currency_picker(ox, oy);
            return;
        }

        let one = self.cur_rates.convert(1.0, &self.cur_from, &self.cur_to);
        let sub = match one {
            Some(v) => format!(
                "1 {} = {} {}    ·    {} → {}",
                self.cur_from,
                currency::money(v),
                self.cur_to,
                currency::name(&self.cur_from),
                currency::name(&self.cur_to)
            ),
            None => String::new(),
        };
        self.text(&sub, R::new(ox + PAD, y + 50.0, PANEL_W - 2.0 * PAD, 18.0), 11.5, 500, WHITE.a(0.6), 0);

        self.text("FAVORITES", R::new(ox + PAD, oy + 132.0, 200.0, 16.0), 10.5, 700, WHITE.a(0.5), 0);
        let favs = self.cur_favs.clone();
        if favs.is_empty() {
            self.text(
                "Tap the star next to a currency to pin it here.",
                R::new(ox + PAD, oy + 156.0, PANEL_W - 2.0 * PAD, 60.0),
                12.5,
                500,
                WHITE.a(0.5),
                1,
            );
            return;
        }
        let cols = 4.0;
        let cw = (PANEL_W - 2.0 * PAD - 10.0 * (cols - 1.0)) / cols;
        for (i, code) in favs.iter().take(8).enumerate() {
            let r = R::new(ox + PAD + (i % 4) as f32 * (cw + 10.0), oy + 152.0 + (i / 4) as f32 * 50.0, cw, 44.0);
            let h = Hit::CurFav(i);
            let selected = *code == self.cur_to;
            let (base, hot) = if selected { (self.acc().a(0.55), self.acc().mix(WHITE, 0.15).a(0.7)) } else { (WHITE.a(0.07), self.hot()) };
            self.tile(r, 14.0, base, hot, h);
            self.hit(r, h);
            self.text(code, R::new(r.x + 12.0, r.y, 44.0, r.h), 13.0, 700, WHITE, 0);
            let v = self.cur_rates.convert(amount, &self.cur_from, code).map(currency::money).unwrap_or_else(|| "…".into());
            self.text(&v, R::new(r.x + 54.0, r.y, r.w - 66.0, r.h), 13.0, 500, WHITE.a(0.85), 2);
        }
    }

    fn draw_currency_picker(&mut self, ox: f32, oy: f32) {
        let focused = self.focus == Field::CurSearch;
        let sb = R::new(ox + PAD, oy + 114.0, 300.0, 32.0);
        self.fill_rr(sb, 11.0, WHITE.a(if focused { 0.12 } else { 0.08 }));
        if focused {
            self.stroke_rr(sb.inset(0.75), 11.0, self.acc().mix(WHITE, 0.3), 1.5);
        }
        self.icon('\u{E721}', sb.x + 16.0, sb.cy(), 11.0, WHITE.a(0.6));
        let st = R::new(sb.x + 32.0, sb.y, sb.w - 44.0, sb.h);
        if self.cur_search.is_empty() && !focused {
            self.text("Search by code or name", st, 12.5, 400, WHITE.a(0.45), 0);
        } else {
            let s = format!("{}{}", self.cur_search, if focused { "|" } else { "" });
            self.text(&s, st, 12.5, 500, WHITE, 0);
        }
        self.hit(sb, Hit::CurSearchBox);
        let which = if self.cur_pick == Some(true) { "Convert from…" } else { "Convert to…" };
        self.text(which, R::new(sb.x + sb.w + 14.0, sb.y, 200.0, sb.h), 12.5, 600, WHITE.a(0.7), 0);
        let done = R::new(ox + PANEL_W - PAD - 70.0, sb.y, 70.0, 32.0);
        self.small_btn(done, Hit::CurClose);
        self.text("Done", done, 12.0, 600, WHITE, 1);

        let list = self.cur_list();
        let per_page = 9;
        let max_scroll = list.len().saturating_sub(per_page).div_ceil(3);
        self.cur_scroll = self.cur_scroll.min(max_scroll);
        let cw = (PANEL_W - 2.0 * PAD - 20.0) / 3.0;
        for (k, code) in list.iter().enumerate().skip(self.cur_scroll * 3).take(per_page) {
            let j = k - self.cur_scroll * 3;
            let r = R::new(ox + PAD + (j % 3) as f32 * (cw + 10.0), oy + 154.0 + (j / 3) as f32 * 32.0, cw, 28.0);
            let h = Hit::CurItem(k);
            self.tile(r, 9.0, WHITE.a(0.06), self.hot(), h);
            self.hit(r, h);
            let fav = self.cur_favs.contains(code);
            if fav {
                self.icon(IC_STAR_FILLED, r.x + 13.0, r.cy(), 9.0, Col::hex(0xF6D55C, 1.0));
            }
            self.text(code, R::new(r.x + 26.0, r.y, 40.0, r.h), 12.0, 700, WHITE, 0);
            self.text(currency::name(code), R::new(r.x + 66.0, r.y, r.w - 74.0, r.h), 11.5, 400, WHITE.a(0.7), 0);
        }
        if list.is_empty() {
            self.text("No currency matches that", R::new(ox, oy + 160.0, PANEL_W, 60.0), 12.5, 500, WHITE.a(0.5), 1);
        }
    }

    pub fn draw_shot(&mut self, ox: f32, oy: f32) {
        self.header(ox, oy, "Screenshot", false, false);
        let tb = self.tile_bg();
        let hot = self.hot();
        let items = [
            (Hit::ShotArea, '\u{E7A8}', "Area or window"),
            (Hit::ShotFull, '\u{E740}', "Full screen"),
            (Hit::ShotEdit, '\u{E70F}', "Edit a picture"),
        ];
        let gap = 12.0;
        let w = (PANEL_W - 2.0 * PAD - 2.0 * gap) / 3.0;
        for (i, (h, ic, label)) in items.iter().enumerate() {
            let r = R::new(ox + PAD + i as f32 * (w + gap), oy + 62.0, w, 112.0);
            self.tile(r, 22.0, tb, hot, *h);
            self.hit(r, *h);
            let a = self.hv(*h);
            self.icon(*ic, r.cx(), r.cy() - 14.0, 26.0 + 3.0 * a, WHITE.a(0.92));
            self.text(label, R::new(r.x, r.cy() + 16.0, r.w, 22.0), 13.5, 650, WHITE.a(0.9), 1);
        }
        let y = oy + 188.0;
        self.text(
            "Copied as soon as you take it, and saved in your Screenshots folder.  Ctrl+PrtScn works from anywhere.",
            R::new(ox + PAD, y, PANEL_W - 2.0 * PAD - 190.0, 40.0),
            12.0,
            500,
            WHITE.a(0.6),
            10,
        );
        let f = R::new(ox + PANEL_W - PAD - 176.0, y, 176.0, 34.0);
        self.small_btn(f, Hit::ShotFolder);
        self.text("Open Screenshots folder", f, 12.0, 600, WHITE, 1);
    }

    fn temp(&self, t: f64) -> String {
        if t.is_finite() {
            format!("{}°", t.round() as i64)
        } else {
            "–".into()
        }
    }

    fn draw_weather_card(&mut self, r: R, tb: Col, hot: Col) {
        self.tile(r, 22.0, tb, hot, Hit::WeatherCard);
        self.hit(r, Hit::WeatherCard);
        let wx = self.wx.clone();
        match (&wx.place, &wx.now) {
            (None, _) => {
                self.text("\u{26C5}", R::new(r.x + 14.0, r.y + 10.0, 30.0, 26.0), 18.0, 500, WHITE, 0);
                self.text("Weather", R::new(r.x + 40.0, r.y + 12.0, r.w - 50.0, 20.0), 13.0, 650, WHITE, 0);
                self.wrapped("Click to search a city", R::new(r.x + 14.0, r.y + 52.0, r.w - 28.0, 60.0), 12.0, 500, WHITE.a(0.55), false);
            }
            (Some(p), None) => {
                self.text(&p.name, R::new(r.x + 14.0, r.y + 12.0, r.w - 28.0, 20.0), 13.0, 650, WHITE, 0);
                let msg = if wx.busy { "Loading…" } else { wx.error.as_deref().unwrap_or("Click to refresh") };
                self.wrapped(msg, R::new(r.x + 14.0, r.y + 52.0, r.w - 28.0, 60.0), 11.5, 500, WHITE.a(0.55), false);
            }
            (Some(p), Some(n)) => {
                let (desc, sym) = weather::describe(n.code, n.day);
                self.text(&p.name, R::new(r.x + 14.0, r.y + 12.0, r.w - 28.0, 20.0), 13.0, 650, WHITE, 0);
                let t = self.temp(n.temp);
                self.text(&t, R::new(r.x + 14.0, r.y + 36.0, r.w - 60.0, 44.0), 34.0, 600, WHITE, 0);
                let sc = self.acc().mix(WHITE, 0.4);
                self.text(sym, R::new(r.x + r.w - 52.0, r.y + 38.0, 40.0, 40.0), 26.0, 500, sc, 2);
                self.text(desc, R::new(r.x + 14.0, r.y + 84.0, r.w - 28.0, 18.0), 11.5, 600, WHITE.a(0.8), 0);
                if let Some(d) = n.days.first() {
                    let hl = format!("H {}  L {}", self.temp(d.hi), self.temp(d.lo));
                    self.text(&hl, R::new(r.x + 14.0, r.y + 102.0, r.w - 28.0, 18.0), 11.0, 500, WHITE.a(0.6), 0);
                }
            }
        }
    }

    fn input_box(&mut self, bx: R, focused: bool, text: &str, placeholder: &str, h: Hit) {
        self.fill_rr(bx, 13.0, WHITE.a(if focused { 0.12 } else { 0.08 }));
        if focused {
            self.stroke_rr(bx.inset(0.75), 13.0, self.acc().mix(WHITE, 0.3), 1.5);
        }
        self.hit(bx, h);
        let tr = R::new(bx.x + 14.0, bx.y, bx.w - 28.0, bx.h);
        if text.is_empty() && !focused {
            self.text(placeholder, tr, 13.0, 400, WHITE.a(0.45), 0);
        } else {
            let n = text.chars().count();
            let tail: String = text.chars().skip(n.saturating_sub(56)).collect();
            self.text(&format!("{}{}", tail, if focused { "|" } else { "" }), tr, 13.0, 500, WHITE, 0);
        }
    }

    fn accent_btn(&mut self, r: R, label: &str, h: Hit) {
        let (acc, hot) = (self.acc(), self.acc().mix(WHITE, 0.15));
        self.tile(r, r.h / 2.0, acc, hot, h);
        self.hit(r, h);
        let fg = self.on_acc();
        self.text(label, r, 12.5, 650, fg, 1);
    }

    pub fn draw_weather(&mut self, ox: f32, oy: f32) {
        self.header(ox, oy, "Weather", false, false);
        let wx = self.wx.clone();
        let right = ox + PANEL_W - PAD;
        let unit = R::new(right - 64.0, oy + PAD, 64.0, 32.0);
        self.small_btn(unit, Hit::WxUnits);
        self.text(if wx.fahrenheit { "°F" } else { "°C" }, unit, 12.5, 650, WHITE, 1);
        let searching = self.focus == Field::City || wx.place.is_none() || wx.searched;
        if searching {
            let bx = R::new(ox + PAD, oy + 60.0, 470.0, 40.0);
            let q = self.wx_query.clone();
            let f = self.focus == Field::City;
            self.input_box(bx, f, &q, "Type a city, then press Enter", Hit::WxBox);
            self.accent_btn(R::new(bx.x + bx.w + 10.0, bx.y, 100.0, 40.0), if wx.busy { "Searching…" } else { "Search" }, Hit::WxGo);
            let y0 = bx.y + 52.0;
            if let Some(e) = &wx.error {
                self.text(e, R::new(bx.x, y0, 560.0, 20.0), 12.0, 500, Col::hex(0xFF6B6B, 1.0), 0);
            } else if wx.searched && wx.results.is_empty() && !wx.busy {
                self.text("No places found. Try another spelling", R::new(bx.x, y0, 560.0, 20.0), 12.0, 500, WHITE.a(0.55), 0);
            }
            for (i, p) in wx.results.iter().take(4).enumerate() {
                let r = R::new(bx.x, y0 + i as f32 * 34.0, PANEL_W - 2.0 * PAD, 30.0);
                let h = Hit::WxResult(i);
                let a = self.hv(h);
                self.fill_rr(r, 10.0, WHITE.a(0.05 + 0.08 * a));
                self.hit(r, h);
                self.text(&p.label(), R::new(r.x + 12.0, r.y, r.w - 24.0, r.h), 12.5, 600, WHITE.a(0.92), 0);
            }
            return;
        }
        let Some(p) = wx.place.clone() else { return };
        let ch = R::new(unit.x - 130.0, oy + PAD, 120.0, 32.0);
        self.small_btn(ch, Hit::WxChange);
        self.text("Change city", ch, 12.0, 600, WHITE, 1);
        self.text(&p.label(), R::new(ox + PAD, oy + 54.0, 420.0, 22.0), 14.0, 650, WHITE, 0);
        match &wx.now {
            None => {
                let msg = if wx.busy { "Loading the weather…" } else { wx.error.as_deref().unwrap_or("No weather yet") };
                self.text(msg, R::new(ox + PAD, oy + 90.0, 500.0, 24.0), 13.0, 500, WHITE.a(0.6), 0);
            }
            Some(n) => {
                let (desc, sym) = weather::describe(n.code, n.day);
                let sc = self.acc().mix(WHITE, 0.4);
                self.text(sym, R::new(ox + PAD, oy + 84.0, 60.0, 60.0), 40.0, 500, sc, 0);
                let t = self.temp(n.temp);
                self.text(&t, R::new(ox + PAD + 64.0, oy + 80.0, 150.0, 64.0), 50.0, 600, WHITE, 0);
                let x = ox + PAD + 210.0;
                self.text(desc, R::new(x, oy + 84.0, 220.0, 22.0), 15.0, 650, WHITE, 0);
                let feels = format!("Feels like {}", self.temp(n.feels));
                self.text(&feels, R::new(x, oy + 108.0, 220.0, 18.0), 12.0, 500, WHITE.a(0.7), 0);
                let unit_w = if wx.fahrenheit { "mph" } else { "km/h" };
                let extra = format!("Humidity {}%  ·  Wind {} {}", n.humidity.round(), n.wind.round(), unit_w);
                self.text(&extra, R::new(x, oy + 126.0, 300.0, 18.0), 12.0, 500, WHITE.a(0.7), 0);
                // the next days
                let days: Vec<weather::Day> = n.days.iter().take(6).cloned().collect();
                let w = (PANEL_W - 2.0 * PAD - 5.0 * 8.0) / 6.0;
                for (i, d) in days.iter().enumerate() {
                    let r = R::new(ox + PAD + i as f32 * (w + 8.0), oy + 158.0, w, 84.0);
                    self.fill_rr(r, 14.0, WHITE.a(0.06));
                    let name = if i == 0 { "Today" } else { weather::weekday(&d.date) };
                    self.text(name, R::new(r.x, r.y + 6.0, r.w, 18.0), 11.5, 650, WHITE.a(0.8), 1);
                    let (_, sym) = weather::describe(d.code, true);
                    self.text(sym, R::new(r.x, r.y + 24.0, r.w, 28.0), 19.0, 500, sc, 1);
                    let hl = format!("{}  {}", self.temp(d.hi), self.temp(d.lo));
                    self.text(&hl, R::new(r.x, r.y + 56.0, r.w, 18.0), 11.5, 600, WHITE.a(0.85), 1);
                }
            }
        }
    }

    pub fn draw_wallet(&mut self, ox: f32, oy: f32) {
        self.header(ox, oy, "Wallet lookup", false, false);
        let st = self.wal.clone();
        let bx = R::new(ox + PAD, oy + 58.0, 446.0, 38.0);
        let a = self.wal_addr.clone();
        let f = self.focus == Field::Wallet;
        self.input_box(bx, f, &a, "Paste a BTC, ETH, SOL or Tron address", Hit::WalletBox);
        let go = R::new(bx.x + bx.w + 10.0, bx.y, 104.0, 38.0);
        self.accent_btn(go, if st.busy { "Looking…" } else { "Look up" }, Hit::WalletGo);
        let paste = R::new(go.x + go.w + 10.0, bx.y, ox + PANEL_W - PAD - (go.x + go.w + 10.0), 38.0);
        self.small_btn(paste, Hit::WalletPaste);
        self.text("Paste", paste, 12.5, 600, WHITE, 1);
        let y = bx.y + 50.0;
        if let Some(e) = &st.error {
            self.text(e, R::new(bx.x, y, PANEL_W - 2.0 * PAD, 20.0), 12.5, 500, Col::hex(0xFF6B6B, 1.0), 0);
            return;
        }
        let Some(r) = st.report.clone() else {
            if !a.trim().is_empty() {
                let what = match wallet::detect(&a) {
                    Some(c) => format!("Looks like a {} address. Press Enter to look it up", c.name()),
                    None => "Bitcoin, Ethereum, Solana and Tron addresses work, and USDT on Ethereum, Solana and Tron".into(),
                };
                self.text(&what, R::new(bx.x, y, PANEL_W - 2.0 * PAD, 20.0), 12.0, 500, WHITE.a(0.55), 0);
            } else {
                self.wrapped(
                    "Shows what a public address holds, and for Bitcoin how much it has received and sent in total. Only the public address is needed.",
                    R::new(bx.x, y, PANEL_W - 2.0 * PAD, 40.0),
                    12.0,
                    500,
                    WHITE.a(0.55),
                    false,
                );
            }
            return;
        };
        let Some(chain) = r.chain else { return };
        let short = if r.address.len() > 20 { format!("{}…{}", &r.address[..10], &r.address[r.address.len() - 8..]) } else { r.address.clone() };
        let hc = self.acc().mix(WHITE, 0.45);
        self.text(&format!("{}  ·  {}", chain.name(), short), R::new(bx.x, y - 2.0, 500.0, 20.0), 12.5, 650, hc, 0);
        let price = r.price;
        let usd = |v: f64| price.map(|p| format!("${}", currency::money_2(v * p)));
        let coin = |v: f64| {
            let s = if v.abs() >= 1000.0 { format!("{:.2}", v) } else if v.abs() >= 1.0 { format!("{:.4}", v) } else { format!("{:.8}", v) };
            let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
            format!("{} {}", s, chain.coin())
        };
        let mut cards: Vec<(String, String, String)> = Vec::new();
        cards.push(("Holding".into(), coin(r.balance), usd(r.balance).unwrap_or_default()));
        if let Some(u) = r.usdt {
            cards.push(("USDT".into(), format!("{} USDT", currency::money_2(u)), "≈ $1 each".into()));
        }
        match (r.received, r.sent) {
            (Some(rc), Some(sn)) => {
                cards.push(("Received in total".into(), coin(rc), usd(rc).map(|s| format!("{} at today's price", s)).unwrap_or_default()));
                cards.push(("Sent in total".into(), coin(sn), usd(sn).map(|s| format!("{} at today's price", s)).unwrap_or_default()));
            }
            _ => cards.push(("Sent / received".into(), "Not available".into(), "no free source for this network".into())),
        }
        if let Some(t) = &r.txs {
            cards.push(("Transactions".into(), t.clone(), String::new()));
        }
        let n = cards.len().min(5) as f32;
        let w = (PANEL_W - 2.0 * PAD - (n - 1.0) * 8.0) / n;
        for (i, (k, v, sub)) in cards.iter().take(5).enumerate() {
            let c = R::new(ox + PAD + i as f32 * (w + 8.0), y + 24.0, w, 76.0);
            self.fill_rr(c, 14.0, WHITE.a(0.06));
            self.text(k, R::new(c.x + 12.0, c.y + 8.0, c.w - 24.0, 16.0), 11.0, 600, WHITE.a(0.6), 0);
            let mut size = 15.0;
            while size > 10.0 && self.measure(v, 10_000.0, size, 650) > c.w - 24.0 {
                size -= 0.5;
            }
            self.text(v, R::new(c.x + 12.0, c.y + 26.0, c.w - 24.0, 24.0), size, 650, WHITE, 0);
            self.text(sub, R::new(c.x + 12.0, c.y + 52.0, c.w - 24.0, 16.0), 10.5, 500, WHITE.a(0.55), 0);
        }
        if let Some(note) = r.notes.first() {
            self.text(note, R::new(bx.x, y + 106.0, PANEL_W - 2.0 * PAD, 18.0), 11.0, 500, WHITE.a(0.5), 0);
        }
    }
}
