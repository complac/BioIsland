//! The work behind the Tools page: screen color picker, file picker,
//! MP4 to MP3 conversion (Media Foundation), image shrinking (WIC) and a tiny
//! PNG writer for QR codes. All of it ships with Windows, nothing is bundled.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};

use windows::core::{Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::System::Variant::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

// ---------------- screen color picker ----------------

static PICK_HWND: AtomicIsize = AtomicIsize::new(0);
static PICK_MSG: AtomicIsize = AtomicIsize::new(0);
static HOOK: AtomicIsize = AtomicIsize::new(0);
static SWALLOW_UP: AtomicBool = AtomicBool::new(false);

/// Start picking: the next left click anywhere is swallowed and reported to
/// `hwnd` as `msg` with wParam 1; a right click cancels (wParam 0).
pub fn start_pick(hwnd: HWND, msg: u32) -> bool {
    if HOOK.load(Ordering::Acquire) != 0 {
        return true;
    }
    PICK_HWND.store(hwnd.0 as isize, Ordering::Release);
    PICK_MSG.store(msg as isize, Ordering::Release);
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        match SetWindowsHookExW(WH_MOUSE_LL, Some(ll_mouse), Some(hinst.into()), 0) {
            Ok(h) => {
                HOOK.store(h.0 as isize, Ordering::Release);
                true
            }
            Err(_) => false,
        }
    }
}

pub fn stop_pick() {
    let h = HOOK.swap(0, Ordering::AcqRel);
    if h != 0 {
        unsafe {
            let _ = UnhookWindowsHookEx(HHOOK(h as _));
        }
    }
}

pub fn picking() -> bool {
    HOOK.load(Ordering::Acquire) != 0
}

unsafe extern "system" fn ll_mouse(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 {
        let hwnd = HWND(PICK_HWND.load(Ordering::Acquire) as _);
        let msg = PICK_MSG.load(Ordering::Acquire) as u32;
        match wp.0 as u32 {
            WM_LBUTTONDOWN | WM_RBUTTONDOWN if HOOK.load(Ordering::Acquire) != 0 => {
                let ok = wp.0 as u32 == WM_LBUTTONDOWN;
                SWALLOW_UP.store(true, Ordering::Release);
                let _ = PostMessageW(Some(hwnd), msg, WPARAM(ok as usize), LPARAM(0));
                return LRESULT(1);
            }
            WM_LBUTTONUP | WM_RBUTTONUP if SWALLOW_UP.swap(false, Ordering::AcqRel) => {
                return LRESULT(1);
            }
            _ => {}
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

thread_local! {
    /// 1x1 bitmap we copy the screen pixel into. BitBlt of one pixel is much
    /// faster than GetPixel on the screen, which is what lets the picker run at 120 fps.
    static SAMPLER: (HDC, *mut u32) = unsafe {
        let dc = CreateCompatibleDC(None);
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: 1,
                biHeight: -1,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        match CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(bmp) => {
                SelectObject(dc, bmp.into());
                (dc, bits as *mut u32)
            }
            Err(_) => (dc, std::ptr::null_mut()),
        }
    };
}

/// Color of the screen pixel under the cursor, as 0xRRGGBB.
pub fn pixel_under_cursor() -> u32 {
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        SAMPLER.with(|&(mem, bits)| {
            let screen = GetDC(None);
            let mut out = 0;
            if !bits.is_null() && BitBlt(mem, 0, 0, 1, 1, Some(screen), pt.x, pt.y, SRCCOPY).is_ok() {
                out = *bits & 0x00FF_FFFF;
            } else {
                let c = GetPixel(screen, pt.x, pt.y).0;
                if c != CLR_INVALID {
                    out = ((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF);
                }
            }
            ReleaseDC(None, screen);
            out
        })
    }
}

/// Sleeps until the next 120 fps frame boundary with a high-resolution timer.
pub struct FramePacer {
    timer: HANDLE,
    next: std::time::Instant,
}

impl FramePacer {
    pub fn new() -> Self {
        let timer = unsafe {
            CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0)
                .or_else(|_| CreateWaitableTimerExW(None, None, 0, TIMER_ALL_ACCESS.0))
                .unwrap_or_default()
        };
        FramePacer { timer, next: std::time::Instant::now() }
    }

    pub fn wait_120(&mut self) {
        let frame = std::time::Duration::from_micros(8_333);
        let now = std::time::Instant::now();
        self.next = if self.next + frame < now { now + frame } else { self.next + frame };
        let left = self.next.saturating_duration_since(now);
        if left.is_zero() {
            return;
        }
        unsafe {
            let due = -((left.as_nanos() / 100) as i64);
            if !self.timer.is_invalid() && SetWaitableTimer(self.timer, &due, 0, None, None, false).is_ok() {
                WaitForSingleObject(self.timer, 50);
            } else {
                std::thread::sleep(left);
            }
        }
    }
}

// ---------------- background file jobs ----------------

#[derive(Clone, PartialEq)]
pub enum JobState {
    Idle,
    Choosing,
    Working(f32),
    Done(PathBuf, String),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq)]
pub enum JobKind {
    Mp3,
    Shrink,
    Gif,
}

const VIDEO_EXT: &str = "*.mp4;*.m4v;*.mov;*.wmv;*.avi;*.mkv;*.3gp";
const IMAGE_EXT: &str = "*.jpg;*.jpeg;*.png;*.bmp;*.tif;*.tiff;*.heic;*.webp;*.gif";

/// Ask for a file, then convert it, all on a worker thread so the island stays smooth.
pub fn spawn_job(kind: JobKind, hwnd: isize, msg: u32, state: Arc<Mutex<JobState>>) {
    let set = {
        let state = state.clone();
        move |s: JobState| {
            if let Ok(mut g) = state.lock() {
                *g = s;
            }
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as _)), msg, WPARAM(0), LPARAM(0));
            }
        }
    };
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        set(JobState::Choosing);
        let picked = match kind {
            JobKind::Mp3 => pick_file("Video or audio", "*.mp4;*.m4v;*.mov;*.m4a;*.wmv;*.wma;*.wav;*.mkv;*.aac;*.3gp"),
            JobKind::Shrink => pick_file("Images", IMAGE_EXT),
            JobKind::Gif => pick_file("Videos and pictures", &format!("{};{}", VIDEO_EXT, IMAGE_EXT)),
        };
        let Some(input) = picked else {
            set(JobState::Idle);
            return;
        };
        set(JobState::Working(0.0));
        let res = match kind {
            JobKind::Mp3 => {
                let out = unique_path(&input, "", "mp3");
                let mut last = -1.0f32;
                to_mp3(&input, &out, &mut |p| {
                    if p - last >= 0.02 {
                        last = p;
                        set(JobState::Working(p));
                    }
                })
                .map(|_| {
                    let size = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
                    (out, format!("Saved as MP3 ({})", human(size)))
                })
            }
            JobKind::Gif => {
                let out = unique_path(&input, "", "gif");
                let ext = input.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                let is_video = VIDEO_EXT.split(';').any(|p| p.trim_start_matches("*.") == ext);
                let mut last = -1.0f32;
                let r = if is_video {
                    video_to_gif(&input, &out, &mut |p| {
                        if p - last >= 0.02 {
                            last = p;
                            set(JobState::Working(p));
                        }
                    })
                } else {
                    image_to_gif(&input, &out)
                };
                r.map(|note| {
                    let size = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
                    (out, format!("Saved as GIF ({}){}", human(size), note))
                })
            }
            JobKind::Shrink => {
                let out = unique_path(&input, " (smaller)", "jpg");
                shrink_image(&input, &out).map(|(a, b)| {
                    let msg = if b < a {
                        format!("{} → {} ({}% smaller)", human(a), human(b), 100 - (b * 100 / a.max(1)))
                    } else {
                        format!("{} → {} (already small)", human(a), human(b))
                    };
                    (out, msg)
                })
            }
        };
        match res {
            Ok((p, m)) => set(JobState::Done(p, m)),
            Err(e) => set(JobState::Failed(e)),
        }
        CoUninitialize();
    });
}

pub fn human(b: u64) -> String {
    let b = b as f64;
    if b >= 1024.0 * 1024.0 {
        format!("{:.1} MB", b / 1024.0 / 1024.0)
    } else {
        format!("{:.0} KB", (b / 1024.0).max(1.0))
    }
}

fn unique_path(input: &Path, suffix: &str, ext: &str) -> PathBuf {
    let dir = input.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = input.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "output".into());
    let mut p = dir.join(format!("{}{}.{}", stem, suffix, ext));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{}{} ({}).{}", stem, suffix, n, ext));
        n += 1;
    }
    p
}

pub(crate) unsafe fn pick_file(name: &str, pattern: &str) -> Option<PathBuf> {
    let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
    let n = HSTRING::from(name);
    let p = HSTRING::from(pattern);
    let all = HSTRING::from("All files");
    let star = HSTRING::from("*.*");
    let specs = [
        COMDLG_FILTERSPEC { pszName: PCWSTR(n.as_ptr()), pszSpec: PCWSTR(p.as_ptr()) },
        COMDLG_FILTERSPEC { pszName: PCWSTR(all.as_ptr()), pszSpec: PCWSTR(star.as_ptr()) },
    ];
    let _ = dlg.SetFileTypes(&specs);
    let _ = dlg.SetTitle(&HSTRING::from("BioIsland: choose a file"));
    dlg.Show(None).ok()?;
    let item = dlg.GetResult().ok()?;
    let s = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
    let path = s.to_string().ok();
    CoTaskMemFree(Some(s.0 as *const _));
    path.map(PathBuf::from)
}

fn err(ctx: &str, e: windows::core::Error) -> String {
    format!("{} ({})", ctx, e.message())
}

/// Decode the first audio track of any file Windows can play and encode it to MP3.
unsafe fn to_mp3(input: &Path, output: &Path, progress: &mut dyn FnMut(f32)) -> Result<(), String> {
    MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(|e| err("Media Foundation is unavailable", e))?;
    let r = (|| -> Result<(), String> {
        const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(input.as_os_str()), None)
            .map_err(|e| err("Windows can't open that file", e))?;
        let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
        reader.SetStreamSelection(AUDIO, true).map_err(|e| err("That file has no audio track", e))?;

        let pcm = |channels: Option<u32>| -> windows::core::Result<IMFMediaType> {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
            t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            if let Some(c) = channels {
                t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, c)?;
            }
            Ok(t)
        };
        reader
            .SetCurrentMediaType(AUDIO, None, &pcm(None).map_err(|e| err("Audio setup failed", e))?)
            .map_err(|e| err("Couldn't decode the audio", e))?;
        let mut actual = reader.GetCurrentMediaType(AUDIO).map_err(|e| err("Couldn't decode the audio", e))?;
        if actual.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(2) > 2 {
            // surround sound: ask the decoder for a stereo downmix
            reader
                .SetCurrentMediaType(AUDIO, None, &pcm(Some(2)).map_err(|e| err("Audio setup failed", e))?)
                .map_err(|e| err("Couldn't mix the audio down to stereo", e))?;
            actual = reader.GetCurrentMediaType(AUDIO).map_err(|e| err("Couldn't decode the audio", e))?;
        }
        let ch = actual.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(2);
        let rate = actual.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND).unwrap_or(44100);
        if ![32000, 44100, 48000].contains(&rate) {
            return Err(format!("The MP3 encoder can't take {} Hz audio", rate));
        }

        let dur = reader
            .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
            .map(|pv| pv.Anonymous.Anonymous.Anonymous.uhVal)
            .unwrap_or(0);

        let out_t = MFCreateMediaType().map_err(|e| err("Audio setup failed", e))?;
        (|| -> windows::core::Result<()> {
            out_t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            out_t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_MP3)?;
            out_t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, ch)?;
            out_t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
            out_t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 256_000 / 8)?;
            out_t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 1)?;
            Ok(())
        })()
        .map_err(|e| err("Audio setup failed", e))?;

        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 1).map_err(|e| err("Audio setup failed", e))?;
        let attrs = attrs.ok_or("Audio setup failed")?;
        let _ = attrs.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MP3);
        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(output.as_os_str()), None, &attrs)
            .map_err(|e| err("Couldn't create the MP3 file", e))?;
        let si = writer.AddStream(&out_t).map_err(|e| err("This PC has no MP3 encoder", e))?;
        writer.SetInputMediaType(si, &actual, None).map_err(|e| err("The MP3 encoder refused this audio", e))?;
        writer.BeginWriting().map_err(|e| err("Couldn't start writing", e))?;
        loop {
            let mut flags = 0u32;
            let mut ts = 0i64;
            let mut sample: Option<IMFSample> = None;
            reader
                .ReadSample(AUDIO, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample))
                .map_err(|e| err("Reading the audio failed", e))?;
            if let Some(s) = &sample {
                writer.WriteSample(si, s).map_err(|e| err("Writing the MP3 failed", e))?;
            }
            if dur > 0 {
                progress((ts as f64 / dur as f64).clamp(0.0, 1.0) as f32);
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
        }
        writer.Finalize().map_err(|e| err("Finishing the MP3 failed", e))?;
        Ok(())
    })();
    let _ = MFShutdown();
    if r.is_err() {
        let _ = std::fs::remove_file(output);
    }
    r
}

/// Re-encode an image as a JPEG, at most 1920 px on its long side. Returns (old size, new size).
unsafe fn shrink_image(input: &Path, output: &Path) -> Result<(u64, u64), String> {
    let before = std::fs::metadata(input).map(|m| m.len()).unwrap_or(0);
    let wic: IWICImagingFactory =
        CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).map_err(|e| err("Imaging is unavailable", e))?;
    let dec = wic
        .CreateDecoderFromFilename(&HSTRING::from(input.as_os_str()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)
        .map_err(|e| err("Windows can't open that image", e))?;
    let frame = dec.GetFrame(0).map_err(|e| err("Windows can't read that image", e))?;
    let (mut w, mut h) = (0u32, 0u32);
    frame.GetSize(&mut w, &mut h).map_err(|e| err("Bad image", e))?;

    // phone photos store their rotation in EXIF; apply it so the result isn't sideways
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

    let max = 1920u32;
    let (nw, nh) = if w.max(h) > max {
        let s = max as f64 / w.max(h) as f64;
        (((w as f64 * s).round() as u32).max(1), ((h as f64 * s).round() as u32).max(1))
    } else {
        (w, h)
    };
    let scaler = wic.CreateBitmapScaler().map_err(|e| err("Resize failed", e))?;
    scaler.Initialize(&frame, nw, nh, WICBitmapInterpolationModeHighQualityCubic).map_err(|e| err("Resize failed", e))?;
    let rot = wic.CreateBitmapFlipRotator().map_err(|e| err("Rotate failed", e))?;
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
    rot.Initialize(&scaler, opt).map_err(|e| err("Rotate failed", e))?;
    let conv = wic.CreateFormatConverter().map_err(|e| err("Convert failed", e))?;
    conv.Initialize(&rot, &GUID_WICPixelFormat24bppBGR, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)
        .map_err(|e| err("Convert failed", e))?;
    let (mut ow, mut oh) = (0u32, 0u32);
    conv.GetSize(&mut ow, &mut oh).map_err(|e| err("Convert failed", e))?;

    let stream = wic.CreateStream().map_err(|e| err("Couldn't create the file", e))?;
    stream
        .InitializeFromFilename(&HSTRING::from(output.as_os_str()), GENERIC_WRITE.0)
        .map_err(|e| err("Couldn't create the file", e))?;
    let res = (|| -> windows::core::Result<()> {
        let enc = wic.CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null())?;
        enc.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut fe: Option<IWICBitmapFrameEncode> = None;
        let mut bag: Option<IPropertyBag2> = None;
        enc.CreateNewFrame(&mut fe, &mut bag)?;
        let fe = fe.ok_or(windows::core::Error::from(E_FAIL))?;
        if let Some(bag) = &bag {
            let name = HSTRING::from("ImageQuality");
            let opt = PROPBAG2 { pstrName: windows::core::PWSTR(name.as_ptr() as *mut _), ..Default::default() };
            let mut v = VARIANT::default();
            (*v.Anonymous.Anonymous).vt = VT_R4;
            (*v.Anonymous.Anonymous).Anonymous.fltVal = 0.78;
            let _ = bag.Write(1, &opt, &v);
        }
        fe.Initialize(bag.as_ref())?;
        fe.SetSize(ow, oh)?;
        let mut fmt = GUID_WICPixelFormat24bppBGR;
        fe.SetPixelFormat(&mut fmt)?;
        fe.WriteSource(&conv, std::ptr::null())?;
        fe.Commit()?;
        enc.Commit()?;
        Ok(())
    })();
    drop(stream);
    if let Err(e) = res {
        let _ = std::fs::remove_file(output);
        return Err(err("Saving the JPEG failed", e));
    }
    let after = std::fs::metadata(output).map(|m| m.len()).unwrap_or(0);
    Ok((before, after))
}

// ---------------- GIFs ----------------

const GIF_MAX_W: u32 = 480;
const GIF_FPS: i64 = 10;
const GIF_MAX_SECONDS: i64 = 15;

fn scaled(w: u32, h: u32, max: u32) -> (u32, u32) {
    if w <= max {
        (w, h)
    } else {
        (max, ((h as f64 * max as f64 / w as f64).round() as u32).max(1))
    }
}

/// Animated GIF writer on top of WIC's GIF encoder.
struct GifWriter {
    wic: IWICImagingFactory,
    enc: IWICBitmapEncoder,
    _stream: IWICStream,
}

impl GifWriter {
    unsafe fn new(wic: &IWICImagingFactory, out: &Path, looping: bool) -> windows::core::Result<Self> {
        let stream = wic.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(out.as_os_str()), GENERIC_WRITE.0)?;
        let enc = wic.CreateEncoder(&GUID_ContainerFormatGif, std::ptr::null())?;
        enc.Initialize(&stream, WICBitmapEncoderNoCache)?;
        if looping {
            if let Ok(m) = enc.GetMetadataQueryWriter() {
                let mut app = b"NETSCAPE2.0".to_vec();
                let _ = m.SetMetadataByName(&HSTRING::from("/appext/application"), &bytes_pv(&mut app));
                // sub-block: size 3, id 1, loop count 0 (forever)
                let mut data = vec![3u8, 1, 0, 0, 0];
                let _ = m.SetMetadataByName(&HSTRING::from("/appext/data"), &bytes_pv(&mut data));
            }
        }
        Ok(GifWriter { wic: wic.clone(), enc, _stream: stream })
    }

    unsafe fn frame(&self, src: &IWICBitmapSource, delay_cs: u16) -> windows::core::Result<()> {
        let (mut w, mut h) = (0u32, 0u32);
        src.GetSize(&mut w, &mut h)?;
        let pal = self.wic.CreatePalette()?;
        pal.InitializeFromBitmap(src, 256, false)?;
        let conv = self.wic.CreateFormatConverter()?;
        conv.Initialize(src, &GUID_WICPixelFormat8bppIndexed, WICBitmapDitherTypeErrorDiffusion, &pal, 0.0, WICBitmapPaletteTypeCustom)?;
        let mut fe: Option<IWICBitmapFrameEncode> = None;
        let mut bag: Option<IPropertyBag2> = None;
        self.enc.CreateNewFrame(&mut fe, &mut bag)?;
        let fe = fe.ok_or(windows::core::Error::from(E_FAIL))?;
        fe.Initialize(bag.as_ref())?;
        fe.SetSize(w, h)?;
        let mut fmt = GUID_WICPixelFormat8bppIndexed;
        fe.SetPixelFormat(&mut fmt)?;
        fe.SetPalette(&pal)?;
        if delay_cs > 0 {
            if let Ok(m) = fe.GetMetadataQueryWriter() {
                let mut pv = PROPVARIANT::default();
                (*pv.Anonymous.Anonymous).vt = VT_UI2;
                (*pv.Anonymous.Anonymous).Anonymous.uiVal = delay_cs;
                let _ = m.SetMetadataByName(&HSTRING::from("/grctlext/Delay"), &pv);
            }
        }
        fe.WriteSource(&conv, std::ptr::null())?;
        fe.Commit()
    }

    unsafe fn finish(self) -> windows::core::Result<()> {
        self.enc.Commit()
    }
}

/// PROPVARIANT pointing at a byte vector (VT_UI1 | VT_VECTOR). `bytes` must outlive its use.
unsafe fn bytes_pv(bytes: &mut [u8]) -> PROPVARIANT {
    let mut pv = PROPVARIANT::default();
    (*pv.Anonymous.Anonymous).vt = VARENUM(VT_UI1.0 | VT_VECTOR.0);
    (*pv.Anonymous.Anonymous).Anonymous.caub = CAUB { cElems: bytes.len() as u32, pElems: bytes.as_mut_ptr() };
    pv
}

unsafe fn image_to_gif(input: &Path, out: &Path) -> Result<String, String> {
    let wic: IWICImagingFactory =
        CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).map_err(|e| err("Imaging is unavailable", e))?;
    let dec = wic
        .CreateDecoderFromFilename(&HSTRING::from(input.as_os_str()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)
        .map_err(|e| err("Windows can't open that picture", e))?;
    let frame = dec.GetFrame(0).map_err(|e| err("Windows can't read that picture", e))?;
    let (mut w, mut h) = (0u32, 0u32);
    let _ = frame.GetSize(&mut w, &mut h);
    let (nw, nh) = scaled(w, h, 1280);
    let r = (|| -> windows::core::Result<()> {
        let sc = wic.CreateBitmapScaler()?;
        sc.Initialize(&frame, nw, nh, WICBitmapInterpolationModeHighQualityCubic)?;
        let conv = wic.CreateFormatConverter()?;
        conv.Initialize(&sc, &GUID_WICPixelFormat32bppBGR, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let g = GifWriter::new(&wic, out, false)?;
        g.frame(&conv.cast()?, 0)?;
        g.finish()
    })();
    if let Err(e) = r {
        let _ = std::fs::remove_file(out);
        return Err(err("Making the GIF failed", e));
    }
    Ok(String::new())
}

unsafe fn video_to_gif(input: &Path, out: &Path, progress: &mut dyn FnMut(f32)) -> Result<String, String> {
    MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(|e| err("Media Foundation is unavailable", e))?;
    let r = (|| -> Result<String, String> {
        const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).map_err(|e| err("Imaging is unavailable", e))?;
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 1).map_err(|e| err("Video setup failed", e))?;
        let attrs = attrs.ok_or("Video setup failed")?;
        let _ = attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1);
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(input.as_os_str()), &attrs)
            .map_err(|e| err("Windows can't open that video", e))?;
        let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
        reader.SetStreamSelection(VIDEO, true).map_err(|e| err("That file has no video", e))?;
        let t = MFCreateMediaType().map_err(|e| err("Video setup failed", e))?;
        let _ = t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video);
        let _ = t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32);
        reader.SetCurrentMediaType(VIDEO, None, &t).map_err(|e| err("Couldn't decode that video", e))?;
        let cur = reader.GetCurrentMediaType(VIDEO).map_err(|e| err("Couldn't decode that video", e))?;
        let fs = cur.GetUINT64(&MF_MT_FRAME_SIZE).map_err(|e| err("Unknown video size", e))?;
        let (w, h) = ((fs >> 32) as u32, (fs & 0xFFFF_FFFF) as u32);
        let stride = cur.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as i32).unwrap_or((w * 4) as i32);
        let dur = reader
            .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
            .map(|pv| pv.Anonymous.Anonymous.Anonymous.uhVal as i64)
            .unwrap_or(0);
        let limit = GIF_MAX_SECONDS * 10_000_000;
        let span = if dur > 0 { dur.min(limit) } else { limit };
        let (nw, nh) = scaled(w, h, GIF_MAX_W);
        let gif = GifWriter::new(&wic, out, true).map_err(|e| err("Couldn't create the GIF file", e))?;
        let step = 10_000_000 / GIF_FPS;
        let mut next = 0i64;
        let mut frames = 0;
        let row = (w * 4) as usize;
        let mut px = vec![0u8; row * h as usize];
        loop {
            let mut flags = 0u32;
            let mut ts = 0i64;
            let mut sample: Option<IMFSample> = None;
            reader
                .ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample))
                .map_err(|e| err("Reading the video failed", e))?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 || ts > limit {
                break;
            }
            let Some(s) = sample else { continue };
            if ts < next {
                continue;
            }
            next = ts - ts % step + step;
            let buf = s.ConvertToContiguousBuffer().map_err(|e| err("Reading the video failed", e))?;
            let mut p = std::ptr::null_mut();
            let mut len = 0u32;
            buf.Lock(&mut p, None, Some(&mut len)).map_err(|e| err("Reading the video failed", e))?;
            let src = std::slice::from_raw_parts(p, len as usize);
            let abs = stride.unsigned_abs() as usize;
            for y in 0..h as usize {
                // a negative stride means the frame is stored bottom-up
                let sy = if stride < 0 { h as usize - 1 - y } else { y };
                let o = sy * abs;
                if o + row <= src.len() {
                    px[y * row..(y + 1) * row].copy_from_slice(&src[o..o + row]);
                }
            }
            let _ = buf.Unlock();
            let r = (|| -> windows::core::Result<()> {
                let bmp = wic.CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppBGR, row as u32, &px)?;
                let sc = wic.CreateBitmapScaler()?;
                sc.Initialize(&bmp, nw, nh, WICBitmapInterpolationModeFant)?;
                gif.frame(&sc.cast()?, (100 / GIF_FPS) as u16)
            })();
            r.map_err(|e| err("Making the GIF failed", e))?;
            frames += 1;
            progress((ts as f64 / span as f64).clamp(0.0, 1.0) as f32);
        }
        if frames == 0 {
            return Err("No video frames could be read".into());
        }
        gif.finish().map_err(|e| err("Finishing the GIF failed", e))?;
        Ok(if dur > limit { format!(", first {} seconds", GIF_MAX_SECONDS) } else { String::new() })
    })();
    let _ = MFShutdown();
    if r.is_err() {
        let _ = std::fs::remove_file(out);
    }
    r
}

// ---------------- QR codes ----------------

/// Square module grid for `text` (true = dark), plus its width.
pub fn qr(text: &str) -> Option<(Vec<bool>, usize)> {
    let code = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::M).ok()?;
    let w = code.width();
    let cells = code.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect();
    Some((cells, w))
}

/// Save a QR grid as a crisp black-on-white PNG in Pictures and return its path.
pub fn save_qr_png(cells: &[bool], w: usize) -> std::io::Result<PathBuf> {
    let scale = 12usize;
    let quiet = 4usize;
    let side = (w + quiet * 2) * scale;
    let mut px = vec![255u8; side * side];
    for y in 0..w {
        for x in 0..w {
            if cells[y * w + x] {
                for dy in 0..scale {
                    let row = (y + quiet) * scale + dy;
                    let start = row * side + (x + quiet) * scale;
                    px[start..start + scale].fill(0);
                }
            }
        }
    }
    let dir = std::env::var_os("USERPROFILE")
        .map(|p| PathBuf::from(p).join("Pictures"))
        .filter(|p| p.exists())
        .unwrap_or_else(std::env::temp_dir);
    let mut path = dir.join("BioIsland QR.png");
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("BioIsland QR ({}).png", n));
        n += 1;
    }
    std::fs::write(&path, png_gray(side, side, &px))?;
    Ok(path)
}

/// Minimal PNG encoder: 8-bit grayscale, zlib "stored" blocks (no compression needed).
fn png_gray(w: usize, h: usize, px: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity((w + 1) * h);
    for y in 0..h {
        raw.push(0);
        raw.extend_from_slice(&px[y * w..(y + 1) * w]);
    }
    let mut z = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65535).peekable();
    while let Some(c) = chunks.next() {
        z.push(if chunks.peek().is_none() { 1 } else { 0 });
        let len = c.len() as u16;
        z.extend_from_slice(&len.to_le_bytes());
        z.extend_from_slice(&(!len).to_le_bytes());
        z.extend_from_slice(c);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());

    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 0, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in kind.iter().chain(data) {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { 0xEDB8_8320 ^ (crc >> 1) } else { crc >> 1 };
        }
    }
    out.extend_from_slice(&(!crc).to_be_bytes());
}

/// Open Explorer with the file selected.
pub fn show_in_folder(p: &Path) {
    unsafe {
        let args = HSTRING::from(format!("/select,\"{}\"", p.display()));
        ShellExecuteW(None, &HSTRING::from("open"), &HSTRING::from("explorer.exe"), &args, None, SW_SHOWNORMAL);
    }
}
