//! Second page of the island ("Tools"): quote widget, notes, device batteries
//! and the tool views (converters, color picker, timer, QR code).

use super::*;
use crate::tools::{JobKind, JobState};

pub struct Tool {
    pub icon: char,
    pub label: &'static str,
    pub hint: &'static str,
}

pub const TOOLS: [Tool; 6] = [
    Tool { icon: '\u{E8D6}', label: "MP4 to MP3", hint: "MP4 to MP3: pull the audio out of a video" },
    Tool { icon: '\u{E73F}', label: "Shrink image", hint: "Shrink image: make a picture's file smaller" },
    Tool { icon: '\u{E714}', label: "Make a GIF", hint: "Make a GIF from a video or a picture" },
    Tool { icon: '\u{EF3C}', label: "Color picker", hint: "Color picker: grab any color on your screen" },
    Tool { icon: '\u{E916}', label: "Timer", hint: "Timer: the countdown shows in the island" },
    Tool { icon: '\u{ED14}', label: "QR code", hint: "QR code: turn a link into a code your phone can scan" },
];

const TIMER_PRESETS: [u32; 8] = [1, 3, 5, 10, 15, 25, 45, 60];
const IC_NOTES: char = '\u{E70B}';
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
        if self.notes_dirty {
            self.notes_dirty = false;
            sys::save_notes(&self.notes);
        }
    }

    pub fn tools_char(&mut self, c: u32) {
        let hwnd = self.hwnd;
        match self.focus {
            Field::Notes => match edit(&mut self.notes, &mut self.hi_sur, c, 20_000, true, hwnd) {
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
            self.notes = sys::load_notes();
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
            Hit::NotesCard => self.open_tool_view(View::Notes),
            Hit::DevicesCard => sys::launch("ms-settings:bluetooth"),
            Hit::Tool(i) => match i {
                0 | 1 | 2 => {
                    self.job_kind = [JobKind::Mp3, JobKind::Shrink, JobKind::Gif][i];
                    self.open_tool_view(View::Convert);
                }
                3 => self.open_tool_view(View::Picker),
                4 => self.open_tool_view(View::Timer),
                _ => self.open_tool_view(View::Qr),
            },
            Hit::NotesBox => self.focus_on(Field::Notes),
            Hit::NotesCopy => {
                if sys::set_clipboard_text(self.hwnd, &self.notes) {
                    self.toast("Notes copied");
                }
            }
            Hit::NotesOpen => {
                self.notes_dirty = false;
                sys::save_notes(&self.notes);
                if let Some(p) = sys::notes_path() {
                    sys::launch(&p.to_string_lossy());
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
            _ => {}
        }
    }

    pub fn tools_label(&self) -> Option<String> {
        Some(match self.hover {
            Hit::Quote => "From greatquotes.org  ·  click for another".into(),
            Hit::NotesCard => "Notes".into(),
            Hit::DevicesCard => "Device batteries  ·  open Bluetooth settings".into(),
            Hit::Tool(i) => TOOLS[i].hint.into(),
            Hit::Dot(0) => "Home".into(),
            Hit::Dot(_) => "Tools".into(),
            _ => match self.view {
                View::Notes => {
                    if self.focus == Field::Notes {
                        "Typing  ·  Enter for a new line, Esc to stop".into()
                    } else {
                        "Saved automatically".into()
                    }
                }
                View::Timer => "The countdown shows in the island while it runs".into(),
                View::Qr => "Scan it with your phone's camera to open the link".into(),
                View::Picker => {
                    if tools::picking() {
                        "Click anywhere to pick  ·  right-click cancels".into()
                    } else {
                        "Picked colors are copied as hex codes".into()
                    }
                }
                View::Convert => "Files are saved next to the original".into(),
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
        let (qw, nw) = if has_devs { (318.0, 172.0) } else { (458.0, 220.0) };
        let qr = R::new(ox + PAD, y1, qw, th);
        let nr = R::new(qr.x + qr.w + 10.0, y1, nw, th);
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
            while size > 11.0 && self.measure(&text, area.w, size, 600) > area.h {
                size -= 1.0;
            }
            self.wrapped(&text, area, size, 600, WHITE, false);
            self.text(&format!("— {}", author), R::new(qr.x + 18.0, qr.y + qr.h - 28.0, qr.w - 36.0, 18.0), 11.5, 500, WHITE.a(0.65), 0);
        } else {
            self.text("No quotes yet", R::new(qr.x, qr.y, qr.w, qr.h), 13.0, 500, WHITE.a(0.5), 1);
        }

        // notes card
        self.tile(nr, 22.0, tb, hot, Hit::NotesCard);
        self.hit(nr, Hit::NotesCard);
        self.icon(IC_NOTES, nr.x + 22.0, nr.y + 22.0, 14.0, WHITE);
        self.text("Notes", R::new(nr.x + 38.0, nr.y + 12.0, nr.w - 50.0, 20.0), 13.0, 650, WHITE, 0);
        let preview = if self.notes.trim().is_empty() { "Click to write something".to_string() } else { self.notes.clone() };
        let dim = if self.notes.trim().is_empty() { 0.5 } else { 0.85 };
        let pv: String = preview.chars().take(400).collect();
        self.wrapped(&pv, R::new(nr.x + 14.0, nr.y + 40.0, nr.w - 28.0, nr.h - 52.0), 11.5, 400, WHITE.a(dim), false);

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
        for (i, t) in TOOLS.iter().enumerate() {
            let r = R::new(ox + PAD + i as f32 * (bw + 10.0), y2, bw, 86.0);
            let h = Hit::Tool(i);
            self.tile(r, 20.0, tb, hot, h);
            self.hit(r, h);
            let a = self.hv(h);
            self.icon(t.icon, r.cx(), r.cy() - 11.0, 19.0 + 2.0 * a, WHITE.a(0.92));
            self.text(t.label, R::new(r.x + 4.0, r.cy() + 12.0, r.w - 8.0, 18.0), 11.5, 600, WHITE.a(0.85), 1);
            if i == 4 && self.timer_end.is_some() {
                self.circle(r.x + r.w - 14.0, r.y + 14.0, 4.0, self.acc().mix(WHITE, 0.3));
            }
        }
    }

    pub fn draw_notes(&mut self, ox: f32, oy: f32) {
        self.header(ox, oy, "Notes", false, false);
        let right = ox + PANEL_W - PAD;
        let open = R::new(right - 140.0, oy + PAD, 140.0, 32.0);
        let copy = R::new(open.x - 90.0, oy + PAD, 80.0, 32.0);
        self.small_btn(open, Hit::NotesOpen);
        self.text("Open in Notepad", open, 12.0, 600, WHITE, 1);
        self.small_btn(copy, Hit::NotesCopy);
        self.text("Copy all", copy, 12.0, 600, WHITE, 1);
        let focused = self.focus == Field::Notes;
        let bx = R::new(ox + PAD, oy + 58.0, PANEL_W - 2.0 * PAD, 192.0);
        self.fill_rr(bx, 14.0, WHITE.a(if focused { 0.1 } else { 0.06 }));
        if focused {
            self.stroke_rr(bx.inset(0.75), 14.0, self.acc().mix(WHITE, 0.3), 1.5);
        }
        self.hit(bx, Hit::NotesBox);
        let area = bx.inset(14.0);
        if self.notes.is_empty() && !focused {
            self.text("Click here and start typing. Notes save by themselves.", R::new(area.x, area.y, area.w, 20.0), 13.0, 400, WHITE.a(0.45), 0);
        } else {
            let shown = format!("{}{}", self.notes, if focused { "|" } else { "" });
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
            self.text(&t, R::new(panel.x + panel.w - 70.0, panel.y, 58.0, panel.h), 12.0, 650, col, 2);
        } else {
            self.icon('\u{E916}', panel.x + 22.0, panel.cy(), 12.0, col);
            self.text(&t, R::new(panel.x + 34.0, panel.y, panel.w - 46.0, panel.h), 12.5, 650, WHITE, 1);
        }
    }
}
