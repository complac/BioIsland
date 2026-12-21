//! Screenshots and the picture editor (ShareX style).
//!
//! A capture freezes the screen, lets you drag an area or click a window, then
//! copies the picture to the clipboard, saves it in your Screenshots folder and
//! opens the editor. The editor paints arrows, boxes, text, numbered steps,
//! highlights and freehand strokes, blurs or pixelates parts of the picture and
//! crops it. Every change is copied again (and saved again for screenshots), so
//! you can paste the latest version anywhere. Each capture and editor runs on
//! its own thread so the island never stutters.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use windows::core::{w, BOOL, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_DIB;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::{Matrix3x2, Vector2};

/// Mirrors the island's "Hide from screen shares and recordings" switch.
pub static NO_CAPTURE: AtomicBool = AtomicBool::new(false);

unsafe fn guard(hwnd: HWND) {
    if NO_CAPTURE.load(Ordering::Relaxed) {
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Area,
    Full,
}

#[derive(Clone)]
pub struct Img {
    pub w: i32,
    pub h: i32,
    /// BGRA, top-down, alpha always 255
    pub px: Vec<u8>,
}

impl Img {
    fn crop(&self, x: i32, y: i32, w: i32, h: i32) -> Img {
        let x = x.clamp(0, self.w - 1);
        let y = y.clamp(0, self.h - 1);
        let w = w.clamp(1, self.w - x);
        let h = h.clamp(1, self.h - y);
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for row in y..y + h {
            let s = ((row * self.w + x) * 4) as usize;
            px.extend_from_slice(&self.px[s..s + (w * 4) as usize]);
        }
        Img { w, h, px }
    }
}

// ============================================================ entry points

/// Take a screenshot on a new thread. `island`/`done_msg` is posted once the
/// screen has been grabbed (or the capture was cancelled) so the island can
/// come back; it hides itself before calling this so it isn't in the picture.
pub fn capture(mode: Mode, island: isize, done_msg: u32, accent: u32) {
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        // give the window manager a moment to take the island off the screen
        std::thread::sleep(std::time::Duration::from_millis(180));
        let shot = grab_screen();
        let island_back = || {
            let _ = PostMessageW(Some(HWND(island as _)), done_msg, WPARAM(0), LPARAM(0));
        };
        let Some((full, origin)) = shot else {
            island_back();
            return;
        };
        let img = match mode {
            Mode::Full => {
                island_back();
                Some(full)
            }
            Mode::Area => {
                let r = select_area(&full, origin, accent);
                island_back();
                r.map(|r| full.crop(r.left, r.top, r.right - r.left, r.bottom - r.top))
            }
        };
        if let Some(img) = img {
            let path = save_png_unique(&img);
            copy_image(HWND::default(), &img);
            run_editor(img, path, None, accent);
        }
        CoUninitialize();
    });
}

/// Ask for a picture and open it in the editor.
pub fn open_picture(accent: u32) {
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        if let Some(p) = crate::tools::pick_file("Pictures", "*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.tif;*.tiff;*.webp;*.heic") {
            open_path(&p, accent);
        }
        CoUninitialize();
    });
}

unsafe fn open_path(p: &Path, accent: u32) {
    match load_image(p) {
        Some(img) => run_editor(img, None, Some(p.to_path_buf()), accent),
        None => {
            let _ = MessageBoxW(None, w!("Windows couldn't open that picture."), w!("BioIsland"), MB_OK | MB_ICONWARNING);
        }
    }
}

/// The Screenshots folder Windows uses (it can live in OneDrive), created if needed.
pub fn shots_dir() -> PathBuf {
    let mut dir = unsafe {
        SHGetKnownFolderPath(&FOLDERID_Screenshots, KF_FLAG_CREATE, None)
            .ok()
            .and_then(|p| {
                let s = p.to_string().ok();
                CoTaskMemFree(Some(p.0 as *const _));
                s
            })
            .map(PathBuf::from)
    };
    if dir.is_none() {
        dir = std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("Pictures").join("Screenshots"));
    }
    let dir = dir.unwrap_or_else(|| PathBuf::from("."));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn save_png_unique(img: &Img) -> Option<PathBuf> {
    let t = unsafe { GetLocalTime() };
    let base = format!(
        "Screenshot {:04}-{:02}-{:02} {:02}{:02}{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
    let dir = shots_dir();
    let mut p = dir.join(format!("{}.png", base));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{} ({}).png", base, n));
        n += 1;
    }
    let bytes = png_bytes(img)?;
    std::fs::write(&p, bytes).ok()?;
    Some(p)
}

// ============================================================ screen grab

fn bmi(w: i32, h: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Copies every monitor into one picture; returns it with the virtual screen's top-left.
unsafe fn grab_screen() -> Option<(Img, POINT)> {
    let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
    let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
    let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
    let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
    if w <= 0 || h <= 0 {
        return None;
    }
    let sdc = GetDC(None);
    let mdc = CreateCompatibleDC(Some(sdc));
    let info = bmi(w, h);
    let mut bits = std::ptr::null_mut();
    let res = match CreateDIBSection(Some(mdc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
        Ok(hbm) => {
            let old = SelectObject(mdc, hbm.into());
            let _ = BitBlt(mdc, 0, 0, w, h, Some(sdc), x, y, SRCCOPY | CAPTUREBLT);
            let _ = GdiFlush();
            let n = (w * h * 4) as usize;
            let mut px = std::slice::from_raw_parts(bits as *const u8, n).to_vec();
            for a in px.iter_mut().skip(3).step_by(4) {
                *a = 255;
            }
            SelectObject(mdc, old);
            let _ = DeleteObject(hbm.into());
            Some((Img { w, h, px }, POINT { x, y }))
        }
        Err(_) => None,
    };
    let _ = DeleteDC(mdc);
    ReleaseDC(None, sdc);
    res
}

/// Visible top-level windows, front to back, in screen coordinates.
unsafe fn window_rects() -> Vec<RECT> {
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> BOOL {
        let v = &mut *(lp.0 as *mut Vec<RECT>);
        if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() {
            return TRUE;
        }
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4);
        if cloaked != 0 {
            return TRUE;
        }
        let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        if ex & WS_EX_TRANSPARENT.0 != 0 {
            return TRUE;
        }
        let mut r = RECT::default();
        if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut _, std::mem::size_of::<RECT>() as u32)
            .is_err()
        {
            let _ = GetWindowRect(h, &mut r);
        }
        if r.right - r.left > 24 && r.bottom - r.top > 24 {
            v.push(r);
        }
        TRUE
    }
    let mut v: Vec<RECT> = Vec::new();
    let _ = EnumWindows(Some(cb), LPARAM(&mut v as *mut _ as isize));
    v
}

// ============================================================ area picker overlay

struct Over {
    w: i32,
    h: i32,
    orig_dc: HDC,
    dim_dc: HDC,
    back_dc: HDC,
    bitmaps: Vec<(HDC, HGDIOBJ, HBITMAP)>,
    wins: Vec<RECT>,
    down: Option<POINT>,
    drag: bool,
    sel: Option<RECT>,
    result: Option<Option<RECT>>,
    accent: u32,
    font: HFONT,
    hint_at: POINT,
}

fn norm(a: POINT, b: POINT) -> RECT {
    RECT { left: a.x.min(b.x), top: a.y.min(b.y), right: a.x.max(b.x) + 1, bottom: a.y.max(b.y) + 1 }
}

fn inflate(r: RECT, dx: i32, dy: i32) -> RECT {
    RECT { left: r.left - dx, top: r.top - dy, right: r.right + dx, bottom: r.bottom + dy }
}

fn union(a: RECT, b: RECT) -> RECT {
    RECT { left: a.left.min(b.left), top: a.top.min(b.top), right: a.right.max(b.right), bottom: a.bottom.max(b.bottom) }
}

fn clip(a: RECT, b: RECT) -> RECT {
    RECT { left: a.left.max(b.left), top: a.top.max(b.top), right: a.right.min(b.right), bottom: a.bottom.min(b.bottom) }
}

fn colorref(rgb: u32) -> COLORREF {
    COLORREF(((rgb >> 16) & 0xFF) | (rgb & 0xFF00) | ((rgb & 0xFF) << 16))
}

unsafe fn dib_dc(img: &Img, dim: bool, out: &mut Vec<(HDC, HGDIOBJ, HBITMAP)>) -> HDC {
    let dc = CreateCompatibleDC(None);
    let info = bmi(img.w, img.h);
    let mut bits = std::ptr::null_mut();
    if let Ok(hbm) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, img.px.len());
        if dim {
            for (d, s) in dst.iter_mut().zip(img.px.iter()) {
                *d = (*s as u16 * 115 / 255) as u8;
            }
        } else {
            dst.copy_from_slice(&img.px);
        }
        let old = SelectObject(dc, hbm.into());
        out.push((dc, old, hbm));
    }
    dc
}

/// Full-screen overlay over the frozen screenshot. Returns the chosen area in
/// picture coordinates, or None when cancelled.
unsafe fn select_area(img: &Img, origin: POINT, accent: u32) -> Option<RECT> {
    let hinst = GetModuleHandleW(None).unwrap_or_default();
    let cls = w!("BioIslandSnipOverlay");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(over_proc),
        hInstance: hinst.into(),
        lpszClassName: cls,
        hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
        ..Default::default()
    };
    RegisterClassW(&wc);

    let mut bitmaps = Vec::new();
    let orig_dc = dib_dc(img, false, &mut bitmaps);
    let dim_dc = dib_dc(img, true, &mut bitmaps);
    let back_dc = dib_dc(img, false, &mut bitmaps);
    let wins = window_rects()
        .into_iter()
        .map(|r| RECT { left: r.left - origin.x, top: r.top - origin.y, right: r.right - origin.x, bottom: r.bottom - origin.y })
        .map(|r| clip(r, RECT { left: 0, top: 0, right: img.w, bottom: img.h }))
        .filter(|r| r.right > r.left && r.bottom > r.top)
        .collect();

    // hint goes at the top middle of the main monitor
    let pw = GetSystemMetrics(SM_CXSCREEN);
    let hint_at = POINT { x: -origin.x + pw / 2, y: -origin.y + 28 };
    let sdc = GetDC(None);
    let dpi = GetDeviceCaps(Some(sdc), LOGPIXELSY);
    ReleaseDC(None, sdc);
    let font = CreateFontW(-(11 * dpi / 72), 0, 0, 0, 600, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"));

    let mut st = Over {
        w: img.w,
        h: img.h,
        orig_dc,
        dim_dc,
        back_dc,
        bitmaps,
        wins,
        down: None,
        drag: false,
        sel: None,
        result: None,
        accent,
        font,
        hint_at,
    };
    let hwnd = match CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        cls,
        w!("BioIsland screenshot"),
        WS_POPUP,
        origin.x,
        origin.y,
        img.w,
        img.h,
        None,
        None,
        Some(hinst.into()),
        None,
    ) {
        Ok(h) => h,
        Err(_) => return None,
    };
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut st as *mut Over as isize);
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    st.sel = st.window_at(POINT { x: pt.x - origin.x, y: pt.y - origin.y });
    let _ = ShowWindow(hwnd, SW_SHOW);
    let _ = SetForegroundWindow(hwnd);
    let _ = SetFocus(Some(hwnd));
    let mut msg = MSG::default();
    while st.result.is_none() && GetMessageW(&mut msg, None, 0, 0).as_bool() {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    let _ = DestroyWindow(hwnd);
    for (dc, old, hbm) in st.bitmaps.drain(..) {
        SelectObject(dc, old);
        let _ = DeleteObject(hbm.into());
        let _ = DeleteDC(dc);
    }
    let _ = DeleteObject(st.font.into());
    st.result.flatten()
}

impl Over {
    fn window_at(&self, p: POINT) -> Option<RECT> {
        self.wins.iter().copied().find(|r| p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom)
    }

    fn label_rect(&self, s: RECT) -> RECT {
        let (w, h) = (130, 30);
        let mut y = s.bottom + 8;
        if y + h > self.h {
            y = (s.top - h - 8).max(0);
            if s.top - h - 8 < 0 {
                y = s.top + 8;
            }
        }
        let x = s.left.clamp(0, (self.w - w).max(0));
        RECT { left: x, top: y, right: x + w, bottom: y + h }
    }

    fn area(&self, s: Option<RECT>) -> RECT {
        match s {
            Some(s) => union(inflate(s, 4, 4), inflate(self.label_rect(s), 2, 2)),
            None => RECT::default(),
        }
    }

    unsafe fn set_sel(&mut self, hwnd: HWND, s: Option<RECT>) {
        if s == self.sel {
            return;
        }
        let a = union(self.area(self.sel), self.area(s));
        self.sel = s;
        let _ = InvalidateRect(Some(hwnd), Some(&a), false);
    }

    unsafe fn paint(&self, hwnd: HWND) {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let rc = ps.rcPaint;
        let (bw, bh) = (rc.right - rc.left, rc.bottom - rc.top);
        let b = self.back_dc;
        let _ = BitBlt(b, rc.left, rc.top, bw, bh, Some(self.dim_dc), rc.left, rc.top, SRCCOPY);
        let _ = SetBkMode(b, TRANSPARENT);
        let oldf = SelectObject(b, self.font.into());

        // hint pill
        let hint = "Drag for an area  ·  Click for a window  ·  Esc to cancel";
        let wide: Vec<u16> = hint.encode_utf16().collect();
        let mut sz = SIZE::default();
        let _ = GetTextExtentPoint32W(b, &wide, &mut sz);
        let hr = RECT { left: self.hint_at.x - sz.cx / 2 - 18, top: self.hint_at.y, right: self.hint_at.x + sz.cx / 2 + 18, bottom: self.hint_at.y + sz.cy + 14 };
        self.pill(b, hr);
        let _ = SetTextColor(b, COLORREF(0xFFFFFF));
        let mut t = hr;
        let mut wide2 = wide.clone();
        DrawTextW(b, &mut wide2, &mut t, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

        if let Some(s) = self.sel {
            let i = clip(s, rc);
            if i.right > i.left && i.bottom > i.top {
                let _ = BitBlt(b, i.left, i.top, i.right - i.left, i.bottom - i.top, Some(self.orig_dc), i.left, i.top, SRCCOPY);
            }
            let pen = CreatePen(PS_SOLID, 2, colorref(self.accent));
            let oldp = SelectObject(b, pen.into());
            let oldb = SelectObject(b, GetStockObject(NULL_BRUSH));
            let _ = Rectangle(b, s.left - 1, s.top - 1, s.right + 1, s.bottom + 1);
            SelectObject(b, oldb);
            SelectObject(b, oldp);
            let _ = DeleteObject(pen.into());
            let lr = self.label_rect(s);
            self.pill(b, lr);
            let mut txt: Vec<u16> = format!("{} × {}", s.right - s.left, s.bottom - s.top).encode_utf16().collect();
            let mut t = lr;
            DrawTextW(b, &mut txt, &mut t, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }
        SelectObject(b, oldf);
        let _ = BitBlt(hdc, rc.left, rc.top, bw, bh, Some(b), rc.left, rc.top, SRCCOPY);
        let _ = EndPaint(hwnd, &ps);
    }

    unsafe fn pill(&self, dc: HDC, r: RECT) {
        let br = CreateSolidBrush(COLORREF(0x1E1C1C));
        let pen = CreatePen(PS_SOLID, 1, COLORREF(0x3A3A3A));
        let ob = SelectObject(dc, br.into());
        let op = SelectObject(dc, pen.into());
        let rad = r.bottom - r.top;
        let _ = RoundRect(dc, r.left, r.top, r.right, r.bottom, rad, rad);
        SelectObject(dc, ob);
        SelectObject(dc, op);
        let _ = DeleteObject(br.into());
        let _ = DeleteObject(pen.into());
    }
}

fn lp_point(lp: LPARAM) -> POINT {
    POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 }
}

unsafe extern "system" fn over_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Over;
    if p.is_null() {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let st = &mut *p;
    match msg {
        WM_PAINT => {
            st.paint(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_LBUTTONDOWN => {
            st.down = Some(lp_point(lp));
            st.drag = false;
            SetCapture(hwnd);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let pt = lp_point(lp);
            match st.down {
                Some(d) => {
                    if st.drag || (pt.x - d.x).abs() > 4 || (pt.y - d.y).abs() > 4 {
                        st.drag = true;
                        st.set_sel(hwnd, Some(norm(d, pt)));
                    }
                }
                None => {
                    let s = st.window_at(pt);
                    st.set_sel(hwnd, s);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            if st.down.take().is_some() {
                let full = RECT { left: 0, top: 0, right: st.w, bottom: st.h };
                let r = if st.drag { st.sel } else { st.window_at(lp_point(lp)).or(Some(full)) };
                st.result = Some(r.filter(|r| r.right - r.left >= 3 && r.bottom - r.top >= 3));
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            st.cancel(hwnd);
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => {
            st.cancel(hwnd);
            LRESULT(0)
        }
        WM_CLOSE => {
            st.result = Some(None);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

impl Over {
    unsafe fn cancel(&mut self, hwnd: HWND) {
        if self.drag {
            self.drag = false;
            self.down = None;
            let _ = ReleaseCapture();
            self.set_sel(hwnd, None);
        } else {
            self.result = Some(None);
        }
    }
}

// ============================================================ image files and clipboard

fn wic() -> Option<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok() }
}

/// Decode any picture Windows can read, turned upright from its EXIF orientation.
unsafe fn load_image(p: &Path) -> Option<Img> {
    let f = wic()?;
    let dec = f.CreateDecoderFromFilename(&HSTRING::from(p.as_os_str()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).ok()?;
    let frame = dec.GetFrame(0).ok()?;
    let mut orient = 1u16;
    if let Ok(q) = frame.GetMetadataQueryReader() {
        for key in ["/app1/ifd/{ushort=274}", "/ifd/{ushort=274}"] {
            let mut pv = PROPVARIANT::default();
            if q.GetMetadataByName(&HSTRING::from(key), &mut pv).is_ok() {
                orient = pv.Anonymous.Anonymous.Anonymous.uiVal;
                let _ = PropVariantClear(&mut pv);
                break;
            }
        }
    }
    let rot = f.CreateBitmapFlipRotator().ok()?;
    let opt = match orient {
        2 => WICBitmapTransformFlipHorizontal,
        3 => WICBitmapTransformRotate180,
        4 => WICBitmapTransformFlipVertical,
        5 => WICBitmapTransformOptions(WICBitmapTransformRotate90.0 | WICBitmapTransformFlipHorizontal.0),
        6 => WICBitmapTransformRotate90,
        7 => WICBitmapTransformOptions(WICBitmapTransformRotate270.0 | WICBitmapTransformFlipHorizontal.0),
        8 => WICBitmapTransformRotate270,
        _ => WICBitmapTransformRotate0,
    };
    rot.Initialize(&frame, opt).ok()?;
    let conv = f.CreateFormatConverter().ok()?;
    conv.Initialize(&rot, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).ok()?;
    let (mut w, mut h) = (0u32, 0u32);
    conv.GetSize(&mut w, &mut h).ok()?;
    if w == 0 || h == 0 || (w as u64 * h as u64) > 120_000_000 {
        return None;
    }
    let mut px = vec![0u8; (w * h * 4) as usize];
    conv.CopyPixels(std::ptr::null(), w * 4, &mut px).ok()?;
    // flatten see-through pictures onto white so blur and paste behave
    for c in px.chunks_exact_mut(4) {
        let a = c[3] as u32;
        if a < 255 {
            for k in 0..3 {
                c[k] = (c[k] as u32 + (255 - a)) as u8;
            }
            c[3] = 255;
        }
    }
    Some(Img { w: w as i32, h: h as i32, px })
}

pub fn png_bytes(img: &Img) -> Option<Vec<u8>> {
    unsafe {
        let f = wic()?;
        let stream = SHCreateMemStream(None)?;
        let enc = f.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null()).ok()?;
        enc.Initialize(&stream, WICBitmapEncoderNoCache).ok()?;
        let mut fe: Option<IWICBitmapFrameEncode> = None;
        enc.CreateNewFrame(&mut fe, std::ptr::null_mut()).ok()?;
        let fe = fe?;
        fe.Initialize(None).ok()?;
        fe.SetSize(img.w as u32, img.h as u32).ok()?;
        let mut fmt = GUID_WICPixelFormat32bppBGRA;
        fe.SetPixelFormat(&mut fmt).ok()?;
        if fmt != GUID_WICPixelFormat32bppBGRA {
            return None;
        }
        fe.WritePixels(img.h as u32, img.w as u32 * 4, &img.px).ok()?;
        fe.Commit().ok()?;
        enc.Commit().ok()?;
        let mut stat = STATSTG::default();
        stream.Stat(&mut stat, STATFLAG_NONAME).ok()?;
        let n = stat.cbSize as usize;
        stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
        let mut out = vec![0u8; n];
        let mut read = 0u32;
        stream.Read(out.as_mut_ptr() as *mut _, n as u32, Some(&mut read)).ok().ok()?;
        out.truncate(read as usize);
        Some(out)
    }
}

/// Put the picture on the clipboard as a normal bitmap and as PNG.
pub fn copy_image(owner: HWND, img: &Img) -> bool {
    let png = png_bytes(img);
    unsafe {
        let mut opened = false;
        for _ in 0..10 {
            if OpenClipboard(if owner.0.is_null() { None } else { Some(owner) }).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        if !opened {
            return false;
        }
        let _ = EmptyClipboard();
        let stride = ((img.w * 3 + 3) & !3) as usize;
        let hdr = std::mem::size_of::<BITMAPINFOHEADER>();
        let size = hdr + stride * img.h as usize;
        let mut ok = false;
        if let Ok(hg) = GlobalAlloc(GMEM_MOVEABLE, size) {
            let p = GlobalLock(hg) as *mut u8;
            if !p.is_null() {
                let bih = BITMAPINFOHEADER {
                    biSize: hdr as u32,
                    biWidth: img.w,
                    biHeight: img.h,
                    biPlanes: 1,
                    biBitCount: 24,
                    biCompression: BI_RGB.0,
                    biSizeImage: (stride * img.h as usize) as u32,
                    ..Default::default()
                };
                std::ptr::copy_nonoverlapping(&bih as *const _ as *const u8, p, hdr);
                let dst = std::slice::from_raw_parts_mut(p.add(hdr), stride * img.h as usize);
                for y in 0..img.h as usize {
                    let srow = (img.h as usize - 1 - y) * img.w as usize * 4;
                    let drow = &mut dst[y * stride..y * stride + stride];
                    for x in 0..img.w as usize {
                        let s = srow + x * 4;
                        drow[x * 3] = img.px[s];
                        drow[x * 3 + 1] = img.px[s + 1];
                        drow[x * 3 + 2] = img.px[s + 2];
                    }
                }
                let _ = GlobalUnlock(hg);
                ok = SetClipboardData(CF_DIB.0 as u32, Some(HANDLE(hg.0))).is_ok();
            }
            if !ok {
                let _ = GlobalFree(Some(hg));
            }
        }
        if let Some(png) = png {
            let fmt = RegisterClipboardFormatW(w!("PNG"));
            if let Ok(hg) = GlobalAlloc(GMEM_MOVEABLE, png.len()) {
                let p = GlobalLock(hg) as *mut u8;
                let mut done = false;
                if !p.is_null() {
                    std::ptr::copy_nonoverlapping(png.as_ptr(), p, png.len());
                    let _ = GlobalUnlock(hg);
                    done = SetClipboardData(fmt, Some(HANDLE(hg.0))).is_ok();
                }
                if !done {
                    let _ = GlobalFree(Some(hg));
                }
            }
        }
        let _ = CloseClipboard();
        ok
    }
}

// ============================================================ blur / pixelate

fn box_pass(buf: &mut [u8], lines: usize, len: usize, line_step: usize, px_step: usize, r: usize, tmp: &mut Vec<[u32; 3]>) {
    if len < 2 {
        return;
    }
    let div = (2 * r + 1) as u32;
    for l in 0..lines {
        let base = l * line_step;
        tmp.clear();
        for i in 0..len {
            let o = base + i * px_step;
            tmp.push([buf[o] as u32, buf[o + 1] as u32, buf[o + 2] as u32]);
        }
        let mut sum = [0u32; 3];
        for k in 0..=2 * r {
            let i = (k as isize - r as isize).clamp(0, len as isize - 1) as usize;
            for c in 0..3 {
                sum[c] += tmp[i][c];
            }
        }
        for i in 0..len {
            let o = base + i * px_step;
            for c in 0..3 {
                buf[o + c] = (sum[c] / div) as u8;
            }
            let add = (i + r + 1).min(len - 1);
            let sub = (i as isize - r as isize).max(0) as usize;
            for c in 0..3 {
                sum[c] = sum[c] + tmp[add][c] - tmp[sub][c];
            }
        }
    }
}

fn region(img: &Img, a: (f32, f32), b: (f32, f32)) -> Option<(usize, usize, usize, usize)> {
    let x0 = a.0.min(b.0).floor().max(0.0) as i32;
    let y0 = a.1.min(b.1).floor().max(0.0) as i32;
    let x1 = (a.0.max(b.0).ceil() as i32).min(img.w);
    let y1 = (a.1.max(b.1).ceil() as i32).min(img.h);
    if x1 - x0 < 2 || y1 - y0 < 2 {
        return None;
    }
    Some((x0 as usize, y0 as usize, x1 as usize, y1 as usize))
}

fn blur(img: &mut Img, a: (f32, f32), b: (f32, f32), r: usize) {
    let Some((x0, y0, x1, y1)) = region(img, a, b) else { return };
    let (w, h) = (x1 - x0, y1 - y0);
    let mut buf = vec![0u8; w * h * 4];
    for y in 0..h {
        let s = ((y0 + y) * img.w as usize + x0) * 4;
        buf[y * w * 4..(y + 1) * w * 4].copy_from_slice(&img.px[s..s + w * 4]);
    }
    let mut tmp = Vec::with_capacity(w.max(h));
    for _ in 0..3 {
        box_pass(&mut buf, h, w, w * 4, 4, r, &mut tmp);
        box_pass(&mut buf, w, h, 4, w * 4, r, &mut tmp);
    }
    for y in 0..h {
        let s = ((y0 + y) * img.w as usize + x0) * 4;
        img.px[s..s + w * 4].copy_from_slice(&buf[y * w * 4..(y + 1) * w * 4]);
    }
}

fn pixelate(img: &mut Img, a: (f32, f32), b: (f32, f32), block: usize) {
    let Some((x0, y0, x1, y1)) = region(img, a, b) else { return };
    let iw = img.w as usize;
    let mut by = y0;
    while by < y1 {
        let ey = (by + block).min(y1);
        let mut bx = x0;
        while bx < x1 {
            let ex = (bx + block).min(x1);
            let mut s = [0u32; 3];
            let n = ((ey - by) * (ex - bx)) as u32;
            for y in by..ey {
                for x in bx..ex {
                    let o = (y * iw + x) * 4;
                    for c in 0..3 {
                        s[c] += img.px[o + c] as u32;
                    }
                }
            }
            for y in by..ey {
                for x in bx..ex {
                    let o = (y * iw + x) * 4;
                    for c in 0..3 {
                        img.px[o + c] = (s[c] / n) as u8;
                    }
                }
            }
            bx = ex;
        }
        by = ey;
    }
}

// ============================================================ editor

type P = (f32, f32);

#[derive(Clone, Copy, PartialEq)]
enum K {
    Pen,
    Highlight,
    Arrow,
    Line,
    Rect,
    Ellipse,
    Text,
    Step,
    Blur,
    Pixel,
    Crop,
}

const TOOLS: [(K, &str); 11] = [
    (K::Pen, "Paint brush: draw freehand"),
    (K::Highlight, "Highlighter: drag over something to mark it"),
    (K::Arrow, "Arrow"),
    (K::Line, "Line"),
    (K::Rect, "Box"),
    (K::Ellipse, "Circle"),
    (K::Text, "Text: click where it goes, then type"),
    (K::Step, "Numbered steps: click to drop 1, 2, 3…"),
    (K::Blur, "Blur: drag over the part to hide"),
    (K::Pixel, "Pixelate: drag over the part to hide"),
    (K::Crop, "Crop: drag the part to keep"),
];

const COLORS: [u32; 7] = [0xFF453A, 0xFFD60A, 0x30D158, 0x0A84FF, 0, 0xFFFFFF, 0x111111];

#[derive(Clone, Copy, PartialEq)]
enum Act {
    Undo,
    Pin,
    Ocr,
    Open,
    SaveAs,
    Copy,
}

const ACTS: [(Act, char, &str); 6] = [
    (Act::Undo, '\u{E7A7}', "Undo (Ctrl+Z)"),
    (Act::Pin, '\u{E718}', "Pin it on top of everything (drag to move, scroll to resize, double-click to close)"),
    (Act::Ocr, '\0', "Copy the text in this picture"),
    (Act::Open, '\u{E8E5}', "Open another picture to edit"),
    (Act::SaveAs, '\u{E792}', "Save a copy as… (Ctrl+S)"),
    (Act::Copy, '\u{E8C8}', "Copy (Ctrl+C). Every change is copied by itself too"),
];

#[derive(Clone, Copy, PartialEq)]
enum Btn {
    None,
    Tool(usize),
    Color(usize),
    Size(usize),
    Act(usize),
}

#[derive(Clone)]
struct Shape {
    k: K,
    a: P,
    b: P,
    pts: Vec<P>,
    text: String,
    n: u32,
    col: u32,
    size: usize,
}

enum Undo {
    Add,
    Crop(Img, Vec<Shape>),
}

const BAR: f32 = 56.0;
const STATUS: f32 = 30.0;
const MIN_W: f32 = 1060.0;
const WM_OCR_DONE: u32 = WM_APP + 40;

struct Editor {
    hwnd: HWND,
    accent: u32,
    base: Img,
    eff: Img,
    shapes: Vec<Shape>,
    undo: Vec<Undo>,
    cur: Option<Shape>,
    typing: bool,
    tool: usize,
    color: usize,
    size: usize,
    hover: Btn,
    save_to: Option<PathBuf>,
    source: Option<PathBuf>,
    toast: Option<(String, std::time::Instant)>,
    gen: Arc<AtomicU32>,
    ocr_text: Arc<std::sync::Mutex<Option<Result<String, String>>>>,
    // drawing
    f: ID2D1Factory,
    dw: IDWriteFactory,
    icon_font: HSTRING,
    rt: Option<ID2D1HwndRenderTarget>,
    bmp: Option<ID2D1Bitmap>,
    round: Option<ID2D1StrokeStyle>,
    dash: Option<ID2D1StrokeStyle>,
    dpi: f32,
    fit: f32,
    off: P,
}

fn col(rgb: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a,
    }
}

fn rf(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }
}

fn v2(p: P) -> Vector2 {
    Vector2 { x: p.0, y: p.1 }
}

fn stroke_w(size: usize) -> f32 {
    [3.0, 6.0, 11.0][size.min(2)]
}

fn text_px(size: usize) -> f32 {
    [22.0, 34.0, 52.0][size.min(2)]
}

fn step_r(size: usize) -> f32 {
    [14.0, 20.0, 28.0][size.min(2)]
}

unsafe fn run_editor(img: Img, save_to: Option<PathBuf>, source: Option<PathBuf>, accent: u32) {
    let Ok(f) = D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) else { return };
    let Ok(dw) = DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED) else { return };
    let icon_font = crate::pick_icon_font(&dw);
    let hinst = GetModuleHandleW(None).unwrap_or_default();
    let cls = w!("BioIslandEditor");
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(ed_proc),
        hInstance: hinst.into(),
        lpszClassName: cls,
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        hIcon: LoadIconW(Some(hinst.into()), PCWSTR(1 as _)).unwrap_or_default(),
        ..Default::default()
    };
    RegisterClassW(&wc);
    let title = match (&source, &save_to) {
        (Some(p), _) => format!("{} - BioIsland editor", p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()),
        _ => "Screenshot - BioIsland editor".to_string(),
    };
    let Ok(hwnd) = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        cls,
        &HSTRING::from(title),
        WS_OVERLAPPEDWINDOW,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        800,
        600,
        None,
        None,
        Some(hinst.into()),
        None,
    ) else {
        return;
    };
    let eff = img.clone();
    let mut ed = Box::new(Editor {
        hwnd,
        accent,
        base: img,
        eff,
        shapes: Vec::new(),
        undo: Vec::new(),
        cur: None,
        typing: false,
        tool: 0,
        color: 0,
        size: 1,
        hover: Btn::None,
        save_to,
        source,
        toast: None,
        gen: Arc::new(AtomicU32::new(0)),
        ocr_text: Arc::new(std::sync::Mutex::new(None)),
        f,
        dw,
        icon_font,
        rt: None,
        bmp: None,
        round: None,
        dash: None,
        dpi: 96.0,
        fit: 1.0,
        off: (0.0, 0.0),
    });
    ed.dpi = GetDpiForWindow(hwnd).max(96) as f32;
    if ed.save_to.is_some() {
        ed.say("Copied to your clipboard and saved in Screenshots");
    }

    // size the window around the picture, inside the monitor's work area
    let s = ed.dpi / 96.0;
    let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = GetMonitorInfoW(mon, &mut mi);
    let wa = mi.rcWork;
    let (aw, ah) = ((wa.right - wa.left) as f32, (wa.bottom - wa.top) as f32);
    let want_w = (ed.base.w as f32 + 64.0 * s).max(MIN_W * s).min(aw * 0.92);
    let want_h = (ed.base.h as f32 + (BAR + STATUS + 80.0) * s).max(520.0 * s).min(ah * 0.92);
    let x = wa.left + ((aw - want_w) / 2.0) as i32;
    let y = wa.top + ((ah - want_h) / 2.0) as i32;
    let _ = SetWindowPos(hwnd, None, x, y, want_w as i32, want_h as i32, SWP_NOZORDER);

    guard(hwnd);
    let ptr = Box::into_raw(ed);
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
    let _ = ShowWindow(hwnd, SW_SHOW);
    let _ = SetForegroundWindow(hwnd);
    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    drop(Box::from_raw(ptr));
}

impl Editor {
    fn say(&mut self, s: &str) {
        self.toast = Some((s.to_string(), std::time::Instant::now()));
    }

    fn s(&self) -> f32 {
        self.dpi / 96.0
    }

    fn client(&self) -> (f32, f32) {
        let mut r = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut r);
        }
        ((r.right - r.left) as f32 / self.s(), (r.bottom - r.top) as f32 / self.s())
    }

    fn layout(&mut self) {
        let (cw, ch) = self.client();
        let (aw, ah) = ((cw - 32.0).max(50.0), (ch - BAR - STATUS - 24.0).max(50.0));
        // 1 picture pixel = 1 screen pixel at most
        let max = 96.0 / self.dpi;
        let fit = (aw / self.base.w as f32).min(ah / self.base.h as f32).min(max);
        self.fit = fit;
        let (iw, ih) = (self.base.w as f32 * fit, self.base.h as f32 * fit);
        self.off = ((cw - iw) / 2.0, BAR + 12.0 + (ah - ih) / 2.0);
    }

    fn to_img(&self, lp: LPARAM) -> P {
        let p = lp_point(lp);
        let (x, y) = (p.x as f32 / self.s(), p.y as f32 / self.s());
        ((x - self.off.0) / self.fit, (y - self.off.1) / self.fit)
    }

    fn dip(&self, lp: LPARAM) -> P {
        let p = lp_point(lp);
        (p.x as f32 / self.s(), p.y as f32 / self.s())
    }

    fn color_rgb(&self, i: usize) -> u32 {
        if COLORS[i] == 0 {
            self.accent
        } else {
            COLORS[i]
        }
    }

    // ---- toolbar geometry (DIPs) ----
    fn btn_rect(&self, b: Btn) -> D2D_RECT_F {
        let (cw, _) = self.client();
        match b {
            Btn::Tool(i) => rf(12.0 + i as f32 * 40.0, 10.0, 36.0, 36.0),
            Btn::Color(i) => rf(12.0 + 11.0 * 40.0 + 14.0 + i as f32 * 30.0, 14.0, 28.0, 28.0),
            Btn::Size(i) => rf(12.0 + 11.0 * 40.0 + 14.0 + 7.0 * 30.0 + 12.0 + i as f32 * 34.0, 10.0, 32.0, 36.0),
            Btn::Act(i) => rf(cw - 12.0 - (ACTS.len() - i) as f32 * 40.0, 10.0, 36.0, 36.0),
            Btn::None => rf(0.0, 0.0, 0.0, 0.0),
        }
    }

    fn btn_at(&self, p: P) -> Btn {
        if p.1 > BAR {
            return Btn::None;
        }
        let all = (0..TOOLS.len())
            .map(Btn::Tool)
            .chain((0..COLORS.len()).map(Btn::Color))
            .chain((0..3).map(Btn::Size))
            .chain((0..ACTS.len()).map(Btn::Act));
        for b in all {
            let r = self.btn_rect(b);
            if p.0 >= r.left && p.0 < r.right && p.1 >= r.top && p.1 < r.bottom {
                return b;
            }
        }
        Btn::None
    }

    fn tip(&self, b: Btn) -> String {
        match b {
            Btn::Tool(i) => TOOLS[i].1.to_string(),
            Btn::Color(_) => "Color".into(),
            Btn::Size(i) => ["Thin", "Medium", "Thick"][i].to_string() + " (also sets text size and blur strength)",
            Btn::Act(i) => ACTS[i].2.to_string(),
            Btn::None => String::new(),
        }
    }

    // ---- state changes ----

    fn rebuild_eff(&mut self) {
        let mut e = self.base.clone();
        let scale = (self.base.w.max(self.base.h) as f32 / 1600.0).max(1.0);
        for s in &self.shapes {
            match s.k {
                K::Blur => blur(&mut e, s.a, s.b, ([6.0, 12.0, 22.0][s.size] * scale) as usize),
                K::Pixel => pixelate(&mut e, s.a, s.b, ([7.0, 13.0, 22.0][s.size] * scale) as usize),
                _ => {}
            }
        }
        self.eff = e;
        self.bmp = None;
    }

    fn changed(&mut self) {
        unsafe {
            SetTimer(Some(self.hwnd), 1, 350, None);
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn commit(&mut self, s: Shape) {
        let fx = matches!(s.k, K::Blur | K::Pixel);
        self.shapes.push(s);
        self.undo.push(Undo::Add);
        if fx {
            self.rebuild_eff();
        }
        self.changed();
    }

    fn finish_text(&mut self) {
        if !self.typing {
            return;
        }
        self.typing = false;
        if let Some(s) = self.cur.take() {
            if !s.text.trim().is_empty() {
                self.commit(s);
            }
        }
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn do_undo(&mut self) {
        if self.typing {
            self.typing = false;
            self.cur = None;
        } else {
            match self.undo.pop() {
                Some(Undo::Add) => {
                    if let Some(s) = self.shapes.pop() {
                        if matches!(s.k, K::Blur | K::Pixel) {
                            self.rebuild_eff();
                        }
                    }
                }
                Some(Undo::Crop(img, shapes)) => {
                    self.base = img;
                    self.shapes = shapes;
                    self.rebuild_eff();
                    self.layout();
                }
                None => {
                    self.say("Nothing to undo");
                }
            }
        }
        self.changed();
    }

    fn crop(&mut self, a: P, b: P) {
        let x0 = a.0.min(b.0).max(0.0).round() as i32;
        let y0 = a.1.min(b.1).max(0.0).round() as i32;
        let x1 = (a.0.max(b.0).round() as i32).min(self.base.w);
        let y1 = (a.1.max(b.1).round() as i32).min(self.base.h);
        if x1 - x0 < 4 || y1 - y0 < 4 {
            return;
        }
        let old = std::mem::replace(&mut self.base, Img { w: 1, h: 1, px: vec![0; 4] });
        self.base = old.crop(x0, y0, x1 - x0, y1 - y0);
        let shapes_before = self.shapes.clone();
        let (dx, dy) = (x0 as f32, y0 as f32);
        for s in &mut self.shapes {
            s.a = (s.a.0 - dx, s.a.1 - dy);
            s.b = (s.b.0 - dx, s.b.1 - dy);
            for p in &mut s.pts {
                *p = (p.0 - dx, p.1 - dy);
            }
        }
        self.undo.push(Undo::Crop(old, shapes_before));
        self.rebuild_eff();
        self.layout();
        self.changed();
    }

    /// Draw the final picture at full size (software, so it works anywhere).
    unsafe fn export(&self) -> Option<Img> {
        let wf = wic()?;
        let (w, h) = (self.base.w as u32, self.base.h as u32);
        let bmp = wf.CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad).ok()?;
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        let rt = self.f.CreateWicBitmapRenderTarget(&bmp, &props).ok()?;
        let b = self.make_bitmap(&rt)?;
        rt.BeginDraw();
        rt.DrawBitmap(&b, Some(&rf(0.0, 0.0, w as f32, h as f32)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None);
        let round = self.stroke(false);
        for s in &self.shapes {
            self.draw_shape(&rt, s, round.as_ref(), 1.0);
        }
        rt.EndDraw(None, None).ok()?;
        let mut px = vec![0u8; (w * h * 4) as usize];
        bmp.CopyPixels(std::ptr::null(), w * 4, &mut px).ok()?;
        Some(Img { w: w as i32, h: h as i32, px })
    }

    /// Copy the edited picture (and re-save screenshots) on a worker thread.
    fn publish(&mut self, announce: bool) {
        let Some(img) = (unsafe { self.export() }) else {
            self.say("Couldn't render the picture");
            return;
        };
        let g = self.gen.fetch_add(1, Ordering::AcqRel) + 1;
        let gen = self.gen.clone();
        let hwnd = self.hwnd.0 as isize;
        let save = self.save_to.clone();
        std::thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            if gen.load(Ordering::Acquire) == g {
                copy_image(HWND(hwnd as _), &img);
            }
            if let Some(p) = save {
                if gen.load(Ordering::Acquire) == g {
                    if let Some(bytes) = png_bytes(&img) {
                        let _ = std::fs::write(p, bytes);
                    }
                }
            }
            CoUninitialize();
        });
        if announce {
            self.say("Copied. Paste it anywhere with Ctrl+V");
        } else {
            self.say(if self.save_to.is_some() { "Copied and saved" } else { "Copied" });
        }
    }

    unsafe fn save_as(&mut self) {
        self.finish_text();
        let Some(img) = self.export() else { return };
        let Ok(dlg) = CoCreateInstance::<_, IFileSaveDialog>(&FileSaveDialog, None, CLSCTX_INPROC_SERVER) else { return };
        let n1 = HSTRING::from("PNG picture");
        let p1 = HSTRING::from("*.png");
        let specs = [COMDLG_FILTERSPEC { pszName: PCWSTR(n1.as_ptr()), pszSpec: PCWSTR(p1.as_ptr()) }];
        let _ = dlg.SetFileTypes(&specs);
        let _ = dlg.SetDefaultExtension(w!("png"));
        let name = match &self.source {
            Some(p) => format!("{} (edited).png", p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()),
            None => self
                .save_to
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "Screenshot.png".into()),
        };
        let _ = dlg.SetFileName(&HSTRING::from(name));
        let dir = self.source.as_ref().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(shots_dir);
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(dir.as_os_str()), None) {
            let _ = dlg.SetFolder(&item);
        }
        if dlg.Show(Some(self.hwnd)).is_err() {
            return;
        }
        let Ok(item) = dlg.GetResult() else { return };
        let Ok(s) = item.GetDisplayName(SIGDN_FILESYSPATH) else { return };
        let path = s.to_string().unwrap_or_default();
        CoTaskMemFree(Some(s.0 as *const _));
        match png_bytes(&img).map(|b| std::fs::write(&path, b)) {
            Some(Ok(())) => self.say("Saved"),
            _ => self.say("Couldn't save there"),
        }
    }

    unsafe fn pin(&mut self) {
        self.finish_text();
        if let Some(img) = self.export() {
            pin(img, self.accent);
        }
    }

    unsafe fn ocr(&mut self) {
        self.finish_text();
        let Some(img) = self.export() else { return };
        self.say("Reading the text…");
        let slot = self.ocr_text.clone();
        let hwnd = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let r = ocr(&img);
            if let Ok(mut g) = slot.lock() {
                *g = Some(r);
            }
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as _)), WM_OCR_DONE, WPARAM(0), LPARAM(0));
            }
        });
    }

    unsafe fn act(&mut self, a: Act) {
        match a {
            Act::Undo => self.do_undo(),
            Act::Pin => self.pin(),
            Act::Ocr => self.ocr(),
            Act::Open => {
                self.finish_text();
                open_picture(self.accent);
            }
            Act::SaveAs => self.save_as(),
            Act::Copy => {
                self.finish_text();
                self.publish(true);
            }
        }
        let _ = InvalidateRect(Some(self.hwnd), None, false);
    }

    // ---- drawing ----

    unsafe fn stroke(&self, dashed: bool) -> Option<ID2D1StrokeStyle> {
        let props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_FLAT,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 10.0,
            dashStyle: if dashed { D2D1_DASH_STYLE_DASH } else { D2D1_DASH_STYLE_SOLID },
            dashOffset: 0.0,
        };
        self.f.CreateStrokeStyle(&props, None).ok()
    }

    unsafe fn make_bitmap(&self, rt: &ID2D1RenderTarget) -> Option<ID2D1Bitmap> {
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        rt.CreateBitmap(
            D2D_SIZE_U { width: self.eff.w as u32, height: self.eff.h as u32 },
            Some(self.eff.px.as_ptr() as *const _),
            self.eff.w as u32 * 4,
            &props,
        )
        .ok()
    }

    unsafe fn brush(rt: &ID2D1RenderTarget, rgb: u32, a: f32) -> Option<ID2D1SolidColorBrush> {
        rt.CreateSolidColorBrush(&col(rgb, a), None).ok()
    }

    unsafe fn text_layout(&self, text: &str, px: f32, bold: bool) -> Option<IDWriteTextLayout> {
        let fmt = self
            .dw
            .CreateTextFormat(
                w!("Segoe UI"),
                None,
                if bold { DWRITE_FONT_WEIGHT_BOLD } else { DWRITE_FONT_WEIGHT_SEMI_BOLD },
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                px,
                w!("en-us"),
            )
            .ok()?;
        let wide: Vec<u16> = text.encode_utf16().collect();
        self.dw.CreateTextLayout(&wide, &fmt, 8000.0, 8000.0).ok()
    }

    unsafe fn arrow_geo(&self, a: P, b: P, w: f32) -> Option<(ID2D1PathGeometry, P)> {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1.0 {
            return None;
        }
        let (ux, uy) = (dx / len, dy / len);
        let hl = (w * 4.0).max(14.0).min(len);
        let hw = hl * 0.6;
        let base = (b.0 - ux * hl, b.1 - uy * hl);
        let l = (base.0 - uy * hw, base.1 + ux * hw);
        let r = (base.0 + uy * hw, base.1 - ux * hw);
        let g = self.f.CreatePathGeometry().ok()?;
        let sink = g.Open().ok()?;
        sink.BeginFigure(v2(b), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLine(v2(l));
        sink.AddLine(v2(r));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close().ok()?;
        Some((g, (base.0 + ux * hl * 0.2, base.1 + uy * hl * 0.2)))
    }

    /// Draw one annotation in picture coordinates.
    unsafe fn draw_shape(&self, rt: &ID2D1RenderTarget, s: &Shape, round: Option<&ID2D1StrokeStyle>, zoom: f32) {
        let w = stroke_w(s.size);
        let Some(br) = Self::brush(rt, s.col, 1.0) else { return };
        let norm_r = || D2D_RECT_F { left: s.a.0.min(s.b.0), top: s.a.1.min(s.b.1), right: s.a.0.max(s.b.0), bottom: s.a.1.max(s.b.1) };
        match s.k {
            K::Pen => {
                if s.pts.len() == 1 {
                    let e = D2D1_ELLIPSE { point: v2(s.pts[0]), radiusX: w / 2.0, radiusY: w / 2.0 };
                    rt.FillEllipse(&e, &br);
                } else if let Ok(g) = self.f.CreatePathGeometry() {
                    if let Ok(sink) = g.Open() {
                        sink.BeginFigure(v2(s.pts[0]), D2D1_FIGURE_BEGIN_HOLLOW);
                        for p in &s.pts[1..] {
                            sink.AddLine(v2(*p));
                        }
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                        let _ = sink.Close();
                        rt.DrawGeometry(&g, &br, w, round);
                    }
                }
            }
            K::Highlight => {
                if let Some(hb) = Self::brush(rt, s.col, 0.38) {
                    rt.FillRectangle(&norm_r(), &hb);
                }
            }
            K::Line => rt.DrawLine(v2(s.a), v2(s.b), &br, w, round),
            K::Arrow => {
                if let Some((g, end)) = self.arrow_geo(s.a, s.b, w) {
                    rt.DrawLine(v2(s.a), v2(end), &br, w, round);
                    rt.FillGeometry(&g, &br, None);
                }
            }
            K::Rect => rt.DrawRectangle(&norm_r(), &br, w, None),
            K::Ellipse => {
                let r = norm_r();
                let e = D2D1_ELLIPSE {
                    point: Vector2 { x: (r.left + r.right) / 2.0, y: (r.top + r.bottom) / 2.0 },
                    radiusX: (r.right - r.left) / 2.0,
                    radiusY: (r.bottom - r.top) / 2.0,
                };
                rt.DrawEllipse(&e, &br, w, None);
            }
            K::Text => {
                if let Some(l) = self.text_layout(&s.text, text_px(s.size), false) {
                    if s.col != 0x111111 {
                        if let Some(sh) = Self::brush(rt, 0, 0.55) {
                            rt.DrawTextLayout(Vector2 { x: s.a.0 + 1.5, y: s.a.1 + 1.5 }, &l, &sh, D2D1_DRAW_TEXT_OPTIONS_NONE);
                        }
                    }
                    rt.DrawTextLayout(v2(s.a), &l, &br, D2D1_DRAW_TEXT_OPTIONS_NONE);
                }
            }
            K::Step => {
                let r = step_r(s.size);
                let e = D2D1_ELLIPSE { point: v2(s.a), radiusX: r, radiusY: r };
                rt.FillEllipse(&e, &br);
                let light = matches!(s.col, 0xFFFFFF | 0xFFD60A | 0x30D158);
                if let (Some(tb), Some(l)) = (Self::brush(rt, if light { 0x111111 } else { 0xFFFFFF }, 1.0), self.text_layout(&s.n.to_string(), r * 1.1, true)) {
                    let mut m = DWRITE_TEXT_METRICS::default();
                    let _ = l.GetMetrics(&mut m);
                    rt.DrawTextLayout(Vector2 { x: s.a.0 - m.width / 2.0, y: s.a.1 - m.height / 2.0 }, &l, &tb, D2D1_DRAW_TEXT_OPTIONS_NONE);
                }
            }
            K::Blur | K::Pixel | K::Crop => {
                // only drawn while dragging; the effect itself is baked into the picture
                if let (Some(dark), Some(light), Some(dash)) = (Self::brush(rt, 0, 0.7), Self::brush(rt, 0xFFFFFF, 1.0), self.dash.as_ref()) {
                    let r = norm_r();
                    rt.DrawRectangle(&r, &dark, 3.0 / zoom, None);
                    rt.DrawRectangle(&r, &light, 1.5 / zoom, Some(dash));
                }
            }
        }
    }

    unsafe fn ensure_rt(&mut self) -> bool {
        if self.rt.is_some() {
            return true;
        }
        let mut r = RECT::default();
        let _ = GetClientRect(self.hwnd, &mut r);
        let hp = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd: self.hwnd,
            pixelSize: D2D_SIZE_U { width: (r.right - r.left).max(1) as u32, height: (r.bottom - r.top).max(1) as u32 },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: self.dpi,
            dpiY: self.dpi,
            ..Default::default()
        };
        match self.f.CreateHwndRenderTarget(&props, &hp) {
            Ok(rt) => {
                self.rt = Some(rt);
                self.bmp = None;
                if self.round.is_none() {
                    self.round = self.stroke(false);
                    self.dash = self.stroke(true);
                }
                true
            }
            Err(_) => false,
        }
    }

    unsafe fn paint(&mut self) {
        let mut ps = PAINTSTRUCT::default();
        BeginPaint(self.hwnd, &mut ps);
        let _ = EndPaint(self.hwnd, &ps);
        if !self.ensure_rt() {
            return;
        }
        self.layout();
        let hrt = self.rt.clone().unwrap();
        let rt: &ID2D1RenderTarget = &hrt;
        if self.bmp.is_none() {
            self.bmp = self.make_bitmap(rt);
        }
        let (cw, ch) = self.client();
        rt.BeginDraw();
        rt.SetTransform(&Matrix3x2::identity());
        rt.Clear(Some(&col(0x161618, 1.0)));

        // picture + annotations
        let (iw, ih) = (self.base.w as f32 * self.fit, self.base.h as f32 * self.fit);
        if let Some(b) = Self::brush(rt, 0, 0.5) {
            rt.FillRectangle(&rf(self.off.0 + 3.0, self.off.1 + 4.0, iw, ih), &b);
        }
        if let Some(bmp) = &self.bmp {
            let mode = if self.fit < 1.0 { D2D1_BITMAP_INTERPOLATION_MODE_LINEAR } else { D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR };
            rt.DrawBitmap(bmp, Some(&rf(self.off.0, self.off.1, iw, ih)), 1.0, mode, None);
        }
        rt.PushAxisAlignedClip(&rf(self.off.0, self.off.1, iw, ih), D2D1_ANTIALIAS_MODE_ALIASED);
        rt.SetTransform(&Matrix3x2 { m11: self.fit, m12: 0.0, m21: 0.0, m22: self.fit, m31: self.off.0, m32: self.off.1 });
        let round = self.round.clone();
        for s in &self.shapes {
            self.draw_shape(rt, s, round.as_ref(), self.fit);
        }
        if let Some(s) = &self.cur {
            if s.k == K::Crop {
                // darken what will be cut away
                if let Some(d) = Self::brush(rt, 0, 0.55) {
                    let (bw, bh) = (self.base.w as f32, self.base.h as f32);
                    let r = D2D_RECT_F { left: s.a.0.min(s.b.0), top: s.a.1.min(s.b.1), right: s.a.0.max(s.b.0), bottom: s.a.1.max(s.b.1) };
                    rt.FillRectangle(&rf(0.0, 0.0, bw, r.top), &d);
                    rt.FillRectangle(&D2D_RECT_F { left: 0.0, top: r.bottom, right: bw, bottom: bh }, &d);
                    rt.FillRectangle(&D2D_RECT_F { left: 0.0, top: r.top, right: r.left, bottom: r.bottom }, &d);
                    rt.FillRectangle(&D2D_RECT_F { left: r.right, top: r.top, right: bw, bottom: r.bottom }, &d);
                }
            }
            self.draw_shape(rt, s, round.as_ref(), self.fit);
            if s.k == K::Text && self.typing {
                // caret at the end of the text
                let px = text_px(s.size);
                let (mut cx, mut cy) = (s.a.0, s.a.1);
                if let Some(l) = self.text_layout(&format!("{}\u{200B}", s.text), px, false) {
                    let (mut x, mut y) = (0.0f32, 0.0f32);
                    let mut hm = DWRITE_HIT_TEST_METRICS::default();
                    let n = s.text.encode_utf16().count() as u32;
                    if l.HitTestTextPosition(n, false, &mut x, &mut y, &mut hm).is_ok() {
                        cx += x;
                        cy += y;
                    }
                }
                if let Some(c) = Self::brush(rt, s.col, 1.0) {
                    rt.DrawLine(Vector2 { x: cx + 1.0, y: cy + px * 0.12 }, Vector2 { x: cx + 1.0, y: cy + px * 1.25 }, &c, 2.0 / self.fit, None);
                }
            }
        }
        rt.SetTransform(&Matrix3x2::identity());
        rt.PopAxisAlignedClip();

        self.draw_bar(rt, cw);

        // status line
        if let Some(b) = Self::brush(rt, 0x1F1F22, 1.0) {
            rt.FillRectangle(&rf(0.0, ch - STATUS, cw, STATUS), &b);
        }
        let msg = match &self.toast {
            Some((t, at)) if at.elapsed().as_secs_f32() < 4.0 => t.clone(),
            _ if self.hover != Btn::None => self.tip(self.hover),
            _ => format!(
                "{} × {}   ·   Changes are copied by themselves, paste with Ctrl+V{}",
                self.base.w,
                self.base.h,
                if self.save_to.is_some() { "   ·   Saved in your Screenshots folder" } else { "" }
            ),
        };
        self.label(rt, &msg, rf(14.0, ch - STATUS, cw - 28.0, STATUS), 12.0, 0xFFFFFF, 0.7, false);

        if rt.EndDraw(None, None).is_err() {
            self.rt = None;
            self.bmp = None;
        }
        if let Some((_, at)) = &self.toast {
            if at.elapsed().as_secs_f32() < 4.0 {
                SetTimer(Some(self.hwnd), 2, 4100 - (at.elapsed().as_millis() as u32).min(4000), None);
            }
        }
    }

    unsafe fn label(&self, rt: &ID2D1RenderTarget, s: &str, r: D2D_RECT_F, size: f32, rgb: u32, a: f32, center: bool) {
        let Ok(fmt) = self.dw.CreateTextFormat(
            w!("Segoe UI Variable Text"),
            None,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("en-us"),
        ) else {
            return;
        };
        let _ = fmt.SetTextAlignment(if center { DWRITE_TEXT_ALIGNMENT_CENTER } else { DWRITE_TEXT_ALIGNMENT_LEADING });
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let wide: Vec<u16> = s.encode_utf16().collect();
        if let Some(b) = Self::brush(rt, rgb, a) {
            rt.DrawText(&wide, &fmt, &r, &b, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    unsafe fn glyph(&self, rt: &ID2D1RenderTarget, ch: char, r: D2D_RECT_F, size: f32) {
        let Ok(fmt) =
            self.dw.CreateTextFormat(&self.icon_font, None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us"))
        else {
            return;
        };
        let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let mut buf = [0u16; 2];
        let wide = ch.encode_utf16(&mut buf);
        if let Some(b) = Self::brush(rt, 0xFFFFFF, 0.92) {
            rt.DrawText(wide, &fmt, &r, &b, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    unsafe fn draw_bar(&self, rt: &ID2D1RenderTarget, cw: f32) {
        if let Some(b) = Self::brush(rt, 0x1F1F22, 1.0) {
            rt.FillRectangle(&rf(0.0, 0.0, cw, BAR), &b);
        }
        let btn_bg = |b: Btn, on: bool| {
            let r = self.btn_rect(b);
            let (c, a) = if on {
                (self.accent, 0.45)
            } else if self.hover == b {
                (0xFFFFFF, 0.12)
            } else {
                (0xFFFFFF, 0.0)
            };
            if a > 0.0 {
                if let Some(br) = Self::brush(rt, c, a) {
                    rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: 10.0, radiusY: 10.0 }, &br);
                }
            }
            r
        };
        let white = Self::brush(rt, 0xFFFFFF, 0.92);
        let Some(white) = white else { return };
        let round = self.round.clone();
        for (i, (k, _)) in TOOLS.iter().enumerate() {
            let r = btn_bg(Btn::Tool(i), self.tool == i);
            let (cx, cy) = ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
            let c = |dx: f32, dy: f32| Vector2 { x: cx + dx, y: cy + dy };
            match k {
                K::Pen => {
                    if let Ok(g) = self.f.CreatePathGeometry() {
                        if let Ok(sink) = g.Open() {
                            sink.BeginFigure(c(-9.0, 4.0), D2D1_FIGURE_BEGIN_HOLLOW);
                            for (x, y) in [(-6.0, -4.0), (-2.0, 5.0), (2.0, -5.0), (6.0, 4.0), (9.0, -3.0)] {
                                sink.AddLine(c(x, y));
                            }
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);
                            let _ = sink.Close();
                            rt.DrawGeometry(&g, &white, 2.0, round.as_ref());
                        }
                    }
                }
                K::Highlight => {
                    if let Some(hb) = Self::brush(rt, 0xFFD60A, 0.6) {
                        rt.FillRectangle(&rf(cx - 9.0, cy - 5.0, 18.0, 10.0), &hb);
                    }
                    rt.DrawLine(c(-9.0, 7.0), c(9.0, 7.0), &white, 1.5, None);
                }
                K::Arrow => {
                    rt.DrawLine(c(-8.0, 8.0), c(5.0, -5.0), &white, 2.0, round.as_ref());
                    if let Some((g, _)) = self.arrow_geo((cx - 8.0, cy + 8.0), (cx + 8.0, cy - 8.0), 2.0) {
                        rt.FillGeometry(&g, &white, None);
                    }
                }
                K::Line => rt.DrawLine(c(-8.0, 8.0), c(8.0, -8.0), &white, 2.0, round.as_ref()),
                K::Rect => rt.DrawRectangle(&rf(cx - 9.0, cy - 7.0, 18.0, 14.0), &white, 2.0, None),
                K::Ellipse => rt.DrawEllipse(&D2D1_ELLIPSE { point: c(0.0, 0.0), radiusX: 9.0, radiusY: 7.0 }, &white, 2.0, None),
                K::Text => self.label(rt, "T", r, 19.0, 0xFFFFFF, 0.92, true),
                K::Step => {
                    rt.DrawEllipse(&D2D1_ELLIPSE { point: c(0.0, 0.0), radiusX: 9.0, radiusY: 9.0 }, &white, 2.0, None);
                    self.label(rt, "1", r, 11.0, 0xFFFFFF, 0.92, true);
                }
                K::Blur => {
                    for (j, (x, y)) in [(-5.0, -5.0), (5.0, -5.0), (-5.0, 5.0), (5.0, 5.0), (0.0, 0.0)].iter().enumerate() {
                        if let Some(b) = Self::brush(rt, 0xFFFFFF, [0.3, 0.5, 0.5, 0.3, 0.9][j]) {
                            rt.FillEllipse(&D2D1_ELLIPSE { point: c(*x, *y), radiusX: 4.5, radiusY: 4.5 }, &b);
                        }
                    }
                }
                K::Pixel => {
                    for yy in 0..3 {
                        for xx in 0..3 {
                            let a = [0.9, 0.35, 0.65, 0.5, 0.9, 0.3, 0.7, 0.4, 0.85][yy * 3 + xx];
                            if let Some(b) = Self::brush(rt, 0xFFFFFF, a) {
                                rt.FillRectangle(&rf(cx - 9.0 + xx as f32 * 6.0, cy - 9.0 + yy as f32 * 6.0, 6.0, 6.0), &b);
                            }
                        }
                    }
                }
                K::Crop => self.glyph(rt, '\u{E7A8}', r, 16.0),
            }
        }
        // separator, colors, sizes
        if let Some(sep) = Self::brush(rt, 0xFFFFFF, 0.12) {
            let x = self.btn_rect(Btn::Color(0)).left - 8.0;
            rt.FillRectangle(&rf(x, 14.0, 1.0, 28.0), &sep);
            let x = self.btn_rect(Btn::Size(0)).left - 7.0;
            rt.FillRectangle(&rf(x, 14.0, 1.0, 28.0), &sep);
            let x = self.btn_rect(Btn::Act(0)).left - 8.0;
            rt.FillRectangle(&rf(x, 14.0, 1.0, 28.0), &sep);
        }
        for i in 0..COLORS.len() {
            let r = self.btn_rect(Btn::Color(i));
            let (cx, cy) = ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
            let rad = if self.hover == Btn::Color(i) { 10.0 } else { 9.0 };
            if let Some(b) = Self::brush(rt, self.color_rgb(i), 1.0) {
                rt.FillEllipse(&D2D1_ELLIPSE { point: Vector2 { x: cx, y: cy }, radiusX: rad, radiusY: rad }, &b);
            }
            if let Some(o) = Self::brush(rt, 0xFFFFFF, if self.color == i { 0.95 } else { 0.18 }) {
                let rr = rad + 3.0;
                rt.DrawEllipse(&D2D1_ELLIPSE { point: Vector2 { x: cx, y: cy }, radiusX: rr, radiusY: rr }, &o, if self.color == i { 2.0 } else { 1.0 }, None);
            }
        }
        for i in 0..3 {
            let r = btn_bg(Btn::Size(i), self.size == i);
            let (cx, cy) = ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
            let d = [2.5, 4.0, 6.0][i];
            if let Some(b) = Self::brush(rt, self.color_rgb(self.color), 1.0) {
                rt.FillEllipse(&D2D1_ELLIPSE { point: Vector2 { x: cx, y: cy }, radiusX: d, radiusY: d }, &b);
            }
        }
        for (i, (a, g, _)) in ACTS.iter().enumerate() {
            let r = btn_bg(Btn::Act(i), false);
            if *a == Act::Ocr {
                self.label(rt, "Aa", r, 13.0, 0xFFFFFF, 0.92, true);
            } else {
                self.glyph(rt, *g, r, 16.0);
            }
        }
    }

    // ---- input ----

    unsafe fn mouse_down(&mut self, lp: LPARAM) {
        let d = self.dip(lp);
        let b = self.btn_at(d);
        if b != Btn::None {
            self.finish_text();
            match b {
                Btn::Tool(i) => self.tool = i,
                Btn::Color(i) => {
                    self.color = i;
                    let rgb = self.color_rgb(i);
                    if let Some(c) = &mut self.cur {
                        c.col = rgb;
                    }
                }
                Btn::Size(i) => self.size = i,
                Btn::Act(i) => self.act(ACTS[i].0),
                Btn::None => {}
            }
            let _ = InvalidateRect(Some(self.hwnd), None, false);
            return;
        }
        if d.1 < BAR {
            return;
        }
        let was_typing = self.typing;
        self.finish_text();
        let p = self.to_img(lp);
        let k = TOOLS[self.tool].0;
        let mut s = Shape { k, a: p, b: p, pts: vec![p], text: String::new(), n: 0, col: self.color_rgb(self.color), size: self.size };
        match k {
            K::Text => {
                if was_typing {
                    return; // the click just finished the old text
                }
                self.cur = Some(s);
                self.typing = true;
            }
            K::Step => {
                s.n = self.shapes.iter().filter(|x| x.k == K::Step).count() as u32 + 1;
                self.commit(s);
            }
            _ => {
                self.cur = Some(s);
                SetCapture(self.hwnd);
            }
        }
        let _ = InvalidateRect(Some(self.hwnd), None, false);
    }

    unsafe fn mouse_move(&mut self, lp: LPARAM) {
        let d = self.dip(lp);
        let h = self.btn_at(d);
        if h != self.hover {
            self.hover = h;
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        if self.typing {
            return;
        }
        let p = self.to_img(lp);
        if let Some(s) = &mut self.cur {
            if s.k == K::Pen {
                let last = *s.pts.last().unwrap();
                if (p.0 - last.0).abs() + (p.1 - last.1).abs() >= 1.0 {
                    s.pts.push(p);
                }
            }
            s.b = p;
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    unsafe fn mouse_up(&mut self) {
        if self.typing {
            return;
        }
        let _ = ReleaseCapture();
        let Some(s) = self.cur.take() else { return };
        let big = (s.a.0 - s.b.0).abs().max((s.a.1 - s.b.1).abs()) >= 3.0;
        match s.k {
            K::Pen => self.commit(s),
            K::Crop => {
                if big {
                    self.crop(s.a, s.b);
                }
            }
            _ if big => self.commit(s),
            _ => {}
        }
        let _ = InvalidateRect(Some(self.hwnd), None, false);
    }

    unsafe fn key(&mut self, vk: u16) -> bool {
        let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
        if ctrl {
            match vk {
                0x5A => self.do_undo(),
                0x43 if !self.typing => {
                    self.publish(true);
                }
                0x53 => self.save_as(),
                _ => return false,
            }
            let _ = InvalidateRect(Some(self.hwnd), None, false);
            return true;
        }
        if vk == VK_ESCAPE.0 {
            if self.typing {
                self.finish_text();
            } else if self.cur.is_some() {
                self.cur = None;
                let _ = ReleaseCapture();
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            } else {
                let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            return true;
        }
        false
    }

    fn char_in(&mut self, c: u32) {
        if !self.typing {
            return;
        }
        let Some(s) = &mut self.cur else { return };
        match c {
            8 => {
                s.text.pop();
            }
            13 => {
                if unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0 {
                    s.text.push('\n');
                } else {
                    self.finish_text();
                    return;
                }
            }
            22 => {
                if let Some(t) = crate::sys::clipboard_text(self.hwnd) {
                    s.text.push_str(&t.replace("\r\n", "\n"));
                }
            }
            c if c >= 32 => {
                if let Some(ch) = char::from_u32(c) {
                    s.text.push(ch);
                }
            }
            _ => {}
        }
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }
}

unsafe extern "system" fn ed_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Editor;
    if p.is_null() {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let ed = &mut *p;
    match msg {
        WM_PAINT => {
            ed.paint();
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            if let Some(rt) = &ed.rt {
                let _ = rt.Resize(&D2D_SIZE_U { width: (lp.0 & 0xFFFF) as u32, height: ((lp.0 >> 16) & 0xFFFF) as u32 });
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let mm = &mut *(lp.0 as *mut MINMAXINFO);
            let s = ed.s();
            mm.ptMinTrackSize = POINT { x: (MIN_W * s) as i32, y: (360.0 * s) as i32 };
            LRESULT(0)
        }
        WM_DPICHANGED => {
            ed.dpi = (wp.0 & 0xFFFF) as f32;
            if let Some(rt) = &ed.rt {
                rt.SetDpi(ed.dpi, ed.dpi);
            }
            let r = &*(lp.0 as *const RECT);
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            LRESULT(0)
        }
        WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = ScreenToClient(hwnd, &mut pt);
            let over_bar = (pt.y as f32) < BAR * ed.s();
            let id = if over_bar {
                IDC_ARROW
            } else if TOOLS[ed.tool].0 == K::Text {
                IDC_IBEAM
            } else {
                IDC_CROSS
            };
            SetCursor(LoadCursorW(None, id).ok());
            LRESULT(1)
        }
        WM_LBUTTONDOWN => {
            ed.mouse_down(lp);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            ed.mouse_move(lp);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            ed.mouse_up();
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if ed.key(wp.0 as u16) {
                LRESULT(0)
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_CHAR => {
            ed.char_in(wp.0 as u32);
            LRESULT(0)
        }
        WM_TIMER => {
            let _ = KillTimer(Some(hwnd), wp.0);
            if wp.0 == 1 {
                ed.publish(false);
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_OCR_DONE => {
            let r = ed.ocr_text.lock().ok().and_then(|mut g| g.take());
            match r {
                Some(Ok(t)) if !t.trim().is_empty() => {
                    if crate::sys::set_clipboard_text(hwnd, &t) {
                        let words = t.split_whitespace().count();
                        ed.say(&format!("Copied the text ({} words)", words));
                    }
                }
                Some(Ok(_)) => ed.say("No text found in this picture"),
                Some(Err(e)) => ed.say(&e),
                None => {}
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_CLOSE => {
            if ed.typing {
                ed.finish_text();
            }
            // make sure the last change is on the clipboard and saved before closing
            if KillTimer(Some(hwnd), 1).is_ok() {
                ed.publish(false);
            }
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

// ============================================================ text recognition

fn ocr(img: &Img) -> Result<String, String> {
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Security::Cryptography::CryptographicBuffer;
    let engine = OcrEngine::TryCreateFromUserProfileLanguages()
        .map_err(|_| "Text reading isn't available. Add a language with text recognition in Windows Settings".to_string())?;
    // Windows reads text best when the picture isn't tiny
    let max = OcrEngine::MaxImageDimension().unwrap_or(10000) as i32;
    let img = if img.w > max || img.h > max { img.crop(0, 0, img.w.min(max), img.h.min(max)) } else { img.clone() };
    let buf = CryptographicBuffer::CreateFromByteArray(&img.px).map_err(|e| e.message())?;
    let sb = SoftwareBitmap::CreateCopyFromBuffer(&buf, BitmapPixelFormat::Bgra8, img.w, img.h).map_err(|e| e.message())?;
    let res = engine.RecognizeAsync(&sb).and_then(|op| op.join()).map_err(|e| e.message())?;
    let mut out = Vec::new();
    for line in res.Lines().map_err(|e| e.message())? {
        if let Ok(t) = line.Text() {
            out.push(t.to_string_lossy());
        }
    }
    Ok(out.join("\r\n"))
}

// ============================================================ pin to screen

struct Pin {
    img: Img,
    zoom: f32,
    accent: u32,
}

/// Float a picture above every window. Drag to move, scroll to resize,
/// double-click, right-click or Esc to close.
pub fn pin(img: Img, accent: u32) {
    std::thread::spawn(move || unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let cls = w!("BioIslandPin");
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(pin_proc),
            hInstance: hinst.into(),
            lpszClassName: cls,
            hCursor: LoadCursorW(None, IDC_SIZEALL).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let wa = mi.rcWork;
        let zoom = (((wa.right - wa.left) as f32 * 0.5) / img.w as f32).min(((wa.bottom - wa.top) as f32 * 0.5) / img.h as f32).min(1.0);
        let st = Box::into_raw(Box::new(Pin { img, zoom, accent }));
        let (w, h) = (((*st).img.w as f32 * zoom) as i32 + 2, ((*st).img.h as f32 * zoom) as i32 + 2);
        let x = (pt.x - w / 2).clamp(wa.left, (wa.right - w).max(wa.left));
        let y = (pt.y - h / 2).clamp(wa.top, (wa.bottom - h).max(wa.top));
        let Ok(hwnd) = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW, cls, w!("Pinned picture"), WS_POPUP, x, y, w, h, None, None, Some(hinst.into()), None)
        else {
            drop(Box::from_raw(st));
            return;
        };
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, st as isize);
        guard(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        drop(Box::from_raw(st));
    });
}

unsafe extern "system" fn pin_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Pin;
    if p.is_null() {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let st = &mut *p;
    match msg {
        WM_NCHITTEST => LRESULT(HTCAPTION as isize),
        WM_NCLBUTTONDBLCLK | WM_NCRBUTTONUP => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let d = ((wp.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
            st.zoom = (st.zoom * 1.1f32.powf(d)).clamp(0.1, 4.0);
            let mut r = RECT::default();
            let _ = GetWindowRect(hwnd, &mut r);
            let (w, h) = ((st.img.w as f32 * st.zoom) as i32 + 2, (st.img.h as f32 * st.zoom) as i32 + 2);
            let (cx, cy) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
            let _ = SetWindowPos(hwnd, None, cx - w / 2, cy - h / 2, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut r = RECT::default();
            let _ = GetClientRect(hwnd, &mut r);
            let info = bmi(st.img.w, st.img.h);
            SetStretchBltMode(hdc, HALFTONE);
            StretchDIBits(
                hdc,
                1,
                1,
                r.right - 2,
                r.bottom - 2,
                0,
                0,
                st.img.w,
                st.img.h,
                Some(st.img.px.as_ptr() as *const _),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
            let br = CreateSolidBrush(colorref(st.accent));
            let _ = FrameRect(hdc, &r, br);
            let _ = DeleteObject(br.into());
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
