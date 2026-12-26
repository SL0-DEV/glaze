//! Media Foundation playback engine (`IMFMediaEngineEx`) with zero-copy hardware video decode
//! and DirectComposition windowless swapchain presentation under stillkit's layered surface.
//!
//! While playing video with the HUD hidden and no visible timeline or subtitle change, Media Foundation
//! presents frames directly from GPU DXVA -> D3D11 Video Processor -> DXGI swapchain -> DWM
//! without waking the UI thread or copying pixels to CPU memory. While paused, nothing is drawn.
use anyhow::{Context, Result};
use glaze_app::Underlay;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering},
    },
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HMODULE, HWND, POINT, RECT},
        Graphics::{
            Direct3D::{
                D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP,
                D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
                D3D_FEATURE_LEVEL_11_1,
            },
            Direct3D11::{
                D3D11_BOX, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
                ID3D11Multithread, ID3D11Texture2D,
            },
            DirectComposition::{
                DCOMPOSITION_BITMAP_INTERPOLATION_MODE_LINEAR,
                DCompositionCreateDevice, IDCompositionDevice, IDCompositionRectangleClip,
                IDCompositionSurface, IDCompositionTarget, IDCompositionVisual,
            },
            Dxgi::{
                Common::{DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM},
                CreateDXGIFactory2, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_CREATE_FACTORY_FLAGS,
                DXGI_GPU_PREFERENCE_MINIMUM_POWER, IDXGIAdapter1, IDXGIDevice, IDXGIFactory6,
            },
        },
        Media::MediaFoundation::{
            CLSID_MFMediaEngineClassFactory, IMFMediaEngine, IMFMediaEngineClassFactory,
            IMFMediaEngineEx, IMFMediaEngineNotify, IMFMediaEngineNotify_Impl,
            MF_MEDIA_ENGINE_CALLBACK, MF_MEDIA_ENGINE_DXGI_MANAGER, MF_MEDIA_ENGINE_EVENT,
            MF_MEDIA_ENGINE_EVENT_CANPLAY, MF_MEDIA_ENGINE_EVENT_DURATIONCHANGE,
            MF_MEDIA_ENGINE_EVENT_ENDED, MF_MEDIA_ENGINE_EVENT_ERROR,
            MF_MEDIA_ENGINE_EVENT_FIRSTFRAMEREADY, MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA,
            MF_MEDIA_ENGINE_EVENT_PAUSE, MF_MEDIA_ENGINE_EVENT_PLAYING,
            MF_MEDIA_ENGINE_EVENT_RATECHANGE, MF_MEDIA_ENGINE_EVENT_SEEKED,
            MF_MEDIA_ENGINE_EVENT_TIMEUPDATE, MF_MEDIA_ENGINE_EVENT_VOLUMECHANGE,
            MF_MEDIA_ENGINE_SEEK_MODE_NORMAL, MF_MT_MAJOR_TYPE, MF_SD_LANGUAGE, MF_SD_STREAM_NAME,
            MF_VERSION, MFARGB, MFCreateAttributes, MFCreateDXGIDeviceManager, MFMediaType_Audio,
            MFSTARTUP_FULL, MFShutdown, MFStartup,
        },
        System::Com::{
            CLSCTX_INPROC_SERVER, CoCreateInstance,
            StructuredStorage::{PROPVARIANT, PropVariantToStringAlloc},
        },
    },
    core::{BSTR, GUID, IUnknown, Interface, implement},
};

/// One selectable audio stream inside the loaded media file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioTrack {
    pub stream_index: u32,
    pub label: String,
    pub selected: bool,
}

/// Asynchronous events emitted by Media Foundation to the UI model.
#[derive(Debug, Clone)]
pub enum EngineEvent {
    LoadedMetadata {
        duration: f64,
        has_video: bool,
        video_size: Option<(u32, u32)>,
        audio_tracks: Vec<AudioTrack>,
    },
    Embedded(Vec<crate::subtitles::SubtitleTrack>),
    FirstFrameReady,
    Playing,
    Paused,
    Ended,
    TimeUpdate(f64),
    DurationChanged(f64),
    Seeked(f64),
    Error {
        code: u16,
        hresult: i32,
    },
}

/// Shared wake filter checked on Media Foundation's callback thread so hidden-HUD video playback
/// never wakes the UI thread unnecessarily on `TIMEUPDATE`.
pub struct TimeGate {
    /// True when the UI visibly displays playback position (music screen or visible video HUD).
    pub ui_visible: AtomicBool,
    /// Next visible change or loop boundary in milliseconds (`i64::MAX` when subtitles are off or none remain).
    pub next_subtitle_ms: AtomicI64,
    /// Last position delivered to the UI in milliseconds.
    pub last_position_ms: AtomicI64,
    /// Generation counter incremented on each track open so stale callbacks are ignored.
    pub generation: AtomicU64,
}

impl Default for TimeGate {
    fn default() -> Self {
        Self {
            ui_visible: AtomicBool::new(true),
            next_subtitle_ms: AtomicI64::new(i64::MAX),
            last_position_ms: AtomicI64::new(0),
            generation: AtomicU64::new(0),
        }
    }
}

type Sink = Arc<dyn Fn(u64, EngineEvent) + Send + Sync>;

#[implement(IMFMediaEngineNotify)]
struct Notify {
    sink: Sink,
    gate: Arc<TimeGate>,
    engine: std::sync::Mutex<Option<SendEngine>>,
}

/// Wrapper for reading lightweight position/duration queries inside MF's callback thread.
/// `IMFMediaEngine` is free-threaded (agile) per Microsoft Media Foundation documentation.
struct SendEngine(IMFMediaEngine);
// SAFETY: `IMFMediaEngine` is explicitly documented by Microsoft as thread-safe/MTA-callable.
unsafe impl Send for SendEngine {}
// SAFETY: methods called on `SendEngine` are serialized by its enclosing `Mutex`.
unsafe impl Sync for SendEngine {}

impl IMFMediaEngineNotify_Impl for Notify_Impl {
    fn EventNotify(&self, event: u32, param1: usize, param2: u32) -> windows::core::Result<()> {
        let epoch = self.gate.generation.load(Ordering::Acquire);
        let ev = MF_MEDIA_ENGINE_EVENT(event as i32);
        match ev {
            MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA => {
                let (duration, has_video, video_size, audio_tracks) = self.read_metadata();
                (self.sink)(
                    epoch,
                    EngineEvent::LoadedMetadata {
                        duration,
                        has_video,
                        video_size,
                        audio_tracks,
                    },
                );
            }
            MF_MEDIA_ENGINE_EVENT_FIRSTFRAMEREADY => {
                (self.sink)(epoch, EngineEvent::FirstFrameReady);
            }
            MF_MEDIA_ENGINE_EVENT_CANPLAY => {
                let tracks = self.embedded();
                if !tracks.is_empty() {
                    (self.sink)(epoch, EngineEvent::Embedded(tracks));
                }
            }
            MF_MEDIA_ENGINE_EVENT_PLAYING => {
                (self.sink)(epoch, EngineEvent::Playing);
            }
            MF_MEDIA_ENGINE_EVENT_PAUSE => {
                (self.sink)(epoch, EngineEvent::Paused);
            }
            MF_MEDIA_ENGINE_EVENT_ENDED => {
                (self.sink)(epoch, EngineEvent::Ended);
            }
            MF_MEDIA_ENGINE_EVENT_DURATIONCHANGE => {
                let d = self.current_duration();
                (self.sink)(epoch, EngineEvent::DurationChanged(d));
            }
            MF_MEDIA_ENGINE_EVENT_SEEKED => {
                let pos = self.current_time();
                self.gate
                    .last_position_ms
                    .store((pos * 1000.0) as i64, Ordering::Relaxed);
                (self.sink)(epoch, EngineEvent::Seeked(pos));
            }
            MF_MEDIA_ENGINE_EVENT_TIMEUPDATE => {
                let pos = self.current_time();
                let pos_ms = (pos * 1000.0) as i64;
                self.gate.last_position_ms.store(pos_ms, Ordering::Relaxed);
                let visible = self.gate.ui_visible.load(Ordering::Relaxed);
                let next_sub = self.gate.next_subtitle_ms.load(Ordering::Relaxed);
                if visible || pos_ms >= next_sub {
                    (self.sink)(epoch, EngineEvent::TimeUpdate(pos));
                }
            }
            MF_MEDIA_ENGINE_EVENT_ERROR => {
                (self.sink)(
                    epoch,
                    EngineEvent::Error {
                        code: param1 as u16,
                        hresult: param2 as i32,
                    },
                );
            }
            MF_MEDIA_ENGINE_EVENT_RATECHANGE | MF_MEDIA_ENGINE_EVENT_VOLUMECHANGE => {}
            _ => {}
        }
        Ok(())
    }
}

impl Notify {
    fn current_time(&self) -> f64 {
        let guard = self.engine.lock().unwrap();
        let Some(eng) = guard.as_ref() else {
            return 0.0;
        };
        // SAFETY: `IMFMediaEngine::GetCurrentTime` is a read-only query.
        let t = unsafe { eng.0.GetCurrentTime() };
        if t.is_finite() && t >= 0.0 { t } else { 0.0 }
    }

    fn embedded(&self) -> Vec<crate::subtitles::SubtitleTrack> {
        let Ok(guard) = self.engine.lock() else {
            return vec![];
        };
        let Some(engine) = guard.as_ref().map(|e| e.0.clone()) else {
            return vec![];
        };
        drop(guard);
        // SAFETY: query the optional timed text service on the MF callback thread.
        unsafe {
            use windows::Win32::Media::MediaFoundation::{
                IMFGetService, IMFTimedText, MF_MEDIA_ENGINE_TIMEDTEXT,
            };
            let Ok(list) = engine
                .cast::<IMFGetService>()
                .and_then(|s| s.GetService::<IMFTimedText>(&MF_MEDIA_ENGINE_TIMEDTEXT))
                .and_then(|s| s.GetTextTracks())
            else {
                return vec![];
            };
            let string = |p: windows::core::PWSTR| {
                let s = p.to_string().unwrap_or_default();
                windows::Win32::System::Com::CoTaskMemFree(Some(p.0.cast()));
                s
            };
            (0..list.GetLength().min(32))
                .filter_map(|i| {
                    let track = list.GetTrack(i).ok()?;
                    let label = track
                        .GetLanguage()
                        .map(string)
                        .ok()
                        .filter(|s| !s.is_empty())
                        .map(|s| format_language(&s))
                        .unwrap_or_else(|| format!("Embedded {}", i + 1));
                    let list = track.GetCueList().ok()?;
                    let cues: Vec<_> = (0..list.GetLength().min(50000))
                        .filter_map(|j| {
                            let cue = list.GetCueByIndex(j).ok()?;
                            let start = cue.GetStartTime();
                            let text = (0..cue.GetLineCount().min(16))
                                .filter_map(|k| cue.GetLine(k).ok()?.GetText().ok().map(string))
                                .collect::<Vec<_>>()
                                .join("\n");
                            (!text.is_empty()).then(|| crate::subtitles::Cue {
                                start,
                                end: start + cue.GetDuration(),
                                text,
                            })
                        })
                        .collect();
                    (!cues.is_empty()).then_some(crate::subtitles::SubtitleTrack {
                        label,
                        cues,
                        path: None,
                    })
                })
                .collect()
        }
    }

    fn current_duration(&self) -> f64 {
        let guard = self.engine.lock().unwrap();
        let Some(eng) = guard.as_ref() else {
            return 0.0;
        };
        // SAFETY: `IMFMediaEngine::GetDuration` is a read-only query.
        let d = unsafe { eng.0.GetDuration() };
        if d.is_finite() && d > 0.0 { d } else { 0.0 }
    }

    fn read_metadata(&self) -> (f64, bool, Option<(u32, u32)>, Vec<AudioTrack>) {
        let guard = self.engine.lock().unwrap();
        let Some(eng) = guard.as_ref() else {
            return (0.0, false, None, Vec::new());
        };
        // SAFETY: all queries target our live `IMFMediaEngine` / `IMFMediaEngineEx`.
        unsafe {
            let raw_dur = eng.0.GetDuration();
            let duration = if raw_dur.is_finite() && raw_dur > 0.0 {
                raw_dur
            } else {
                0.0
            };
            let has_video = eng.0.HasVideo().as_bool();
            let video_size = if has_video {
                let (mut cx, mut cy) = (0u32, 0u32);
                if eng
                    .0
                    .GetNativeVideoSize(Some(&mut cx), Some(&mut cy))
                    .is_ok()
                    && cx > 0
                    && cy > 0
                {
                    Some((cx, cy))
                } else {
                    None
                }
            } else {
                None
            };
            let audio_tracks = eng
                .0
                .cast::<IMFMediaEngineEx>()
                .ok()
                .map(|ex| read_audio_tracks(&ex))
                .unwrap_or_default();
            (duration, has_video, video_size, audio_tracks)
        }
    }
}

/// Enumerates audio tracks from `IMFMediaEngineEx`.
unsafe fn read_audio_tracks(ex: &IMFMediaEngineEx) -> Vec<AudioTrack> {
    let mut tracks = Vec::new();
    // SAFETY: queries stream attributes and selection flags on our live engine.
    unsafe {
        let Ok(count) = ex.GetNumberOfStreams() else {
            return tracks;
        };
        let mut audio_ordinal = 0usize;
        for i in 0..count {
            let Ok(major) = ex.GetStreamAttribute(i, &MF_MT_MAJOR_TYPE) else {
                continue;
            };
            if prop_guid(&major) != Some(MFMediaType_Audio) {
                continue;
            }
            audio_ordinal += 1;
            let selected = ex
                .GetStreamSelection(i)
                .map(|b| b.as_bool())
                .unwrap_or(false);
            let name = ex
                .GetStreamAttribute(i, &MF_SD_STREAM_NAME)
                .ok()
                .and_then(|v| prop_string(&v));
            let lang = ex
                .GetStreamAttribute(i, &MF_SD_LANGUAGE)
                .ok()
                .and_then(|v| prop_string(&v))
                .map(|code| format_language(&code));
            let label = match (name, lang) {
                (Some(n), Some(l)) if !n.to_lowercase().contains(&l.to_lowercase()) => {
                    format!("{n} ({l})")
                }
                (Some(n), _) => n,
                (None, Some(l)) => l,
                (None, None) => format!("Track {audio_ordinal}"),
            };
            tracks.push(AudioTrack {
                stream_index: i,
                label,
                selected,
            });
        }
    }
    tracks
}

fn prop_guid(v: &PROPVARIANT) -> Option<GUID> {
    // SAFETY: reads VT_CLSID (72) union member only after checking `vt`.
    unsafe {
        if v.Anonymous.Anonymous.vt.0 == 72 {
            let ptr = v.Anonymous.Anonymous.Anonymous.puuid;
            if !ptr.is_null() {
                return Some(*ptr);
            }
        }
    }
    None
}

fn prop_string(v: &PROPVARIANT) -> Option<String> {
    // SAFETY: copies and frees the CoTaskMem string returned by PropVariantToStringAlloc.
    unsafe {
        let pwstr = PropVariantToStringAlloc(v).ok()?;
        let text = pwstr.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(pwstr.0.cast()));
        text.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
    }
}

fn format_language(code: &str) -> String {
    let base = code
        .split(['-', '_'])
        .next()
        .unwrap_or(code)
        .to_ascii_lowercase();
    match base.as_str() {
        "en" | "eng" => "English".into(),
        "ar" | "ara" => "Arabic".into(),
        "es" | "spa" => "Spanish".into(),
        "fr" | "fra" | "fre" => "French".into(),
        "de" | "deu" | "ger" => "German".into(),
        "ja" | "jpn" => "Japanese".into(),
        "ko" | "kor" => "Korean".into(),
        "zh" | "zho" | "chi" => "Chinese".into(),
        "pt" | "por" => "Portuguese".into(),
        "it" | "ita" => "Italian".into(),
        "ru" | "rus" => "Russian".into(),
        "tr" | "tur" => "Turkish".into(),
        "hi" | "hin" => "Hindi".into(),
        "und" => "Default".into(),
        _ => code.to_owned(),
    }
}

/// DirectComposition video surface host attached to the app's underlay HWND.
struct DCompHost {
    dcomp: IDCompositionDevice,
    _d3d: ID3D11Device,
    context: ID3D11DeviceContext,
    target_hwnd: Option<HWND>,
    target: Option<IDCompositionTarget>,
    root: Option<IDCompositionVisual>,
    clip: Option<IDCompositionRectangleClip>,
    backdrop: Option<IDCompositionVisual>,
    black_surface: Option<IDCompositionSurface>,
    video: Option<IDCompositionVisual>,
    swapchain_bound: bool,
    /// The size the picture was last shown in, and the one the engine draws it in: the graphics
    /// card scales between them, so that both change in one step with the window.
    last_size: (u32, u32),
    rendered: (u32, u32),
    framing: crate::video::Framing,
}

impl DCompHost {
    fn new(d3d: ID3D11Device, context: ID3D11DeviceContext) -> Result<Self> {
        // SAFETY: creates a DirectComposition device over the shared D3D11 DXGI device.
        let dcomp: IDCompositionDevice = unsafe {
            let dxgi: IDXGIDevice = d3d.cast()?;
            windows::Win32::Graphics::DirectComposition::DCompositionCreateDevice3(&dxgi)
                .or_else(|_| DCompositionCreateDevice(&dxgi))
                .context("DirectComposition device")?
        };
        Ok(Self {
            dcomp,
            _d3d: d3d,
            context,
            target_hwnd: None,
            target: None,
            root: None,
            clip: None,
            backdrop: None,
            black_surface: None,
            video: None,
            swapchain_bound: false,
            last_size: (0, 0),
            rendered: (0, 0),
            framing: Default::default(),
        })
    }

    /// Attaches or updates the composition tree for `underlay` and updates MF's video stream.
    fn sync(&mut self, underlay: Underlay, ex: &IMFMediaEngineEx) -> Result<()> {
        let w = underlay.rect.width().round().max(1.0) as u32;
        let h = underlay.rect.height().round().max(1.0) as u32;

        if self.target_hwnd != Some(underlay.hwnd) {
            self.attach(underlay.hwnd)?;
        }

        // Update the solid black backdrop scale so letterbox bars stay crisp pure black.
        if let Some(backdrop) = &self.backdrop {
            // SAFETY: visual transform on our live composition visual.
            unsafe {
                backdrop.SetTransform2(&windows_numerics::Matrix3x2 {
                    M11: w as f32,
                    M12: 0.0,
                    M21: 0.0,
                    M22: h as f32,
                    M31: 0.0,
                    M32: 0.0,
                })?;
            }
        }

        // Match the app window's rounded corners on any edge touching the outer window contour.
        if let Some(clip) = &self.clip {
            let r = underlay.radius.max(0.0);
            let touches_left = underlay.rect.left <= 1.0;
            let touches_top = underlay.rect.top <= 1.0;
            let touches_right = (underlay.window.0 as f32 - underlay.rect.right) <= 1.0;
            let touches_bottom = (underlay.window.1 as f32 - underlay.rect.bottom) <= 1.0;
            let corner = |a: bool, b: bool| if a && b { r } else { 0.0 };
            let (tl, tr, bl, br) = (
                corner(touches_left, touches_top),
                corner(touches_right, touches_top),
                corner(touches_left, touches_bottom),
                corner(touches_right, touches_bottom),
            );
            // SAFETY: updates our live DirectComposition clip rectangle.
            unsafe {
                clip.SetLeft2(0.0)?;
                clip.SetTop2(0.0)?;
                clip.SetRight2(w as f32)?;
                clip.SetBottom2(h as f32)?;
                clip.SetTopLeftRadiusX2(tl)?;
                clip.SetTopLeftRadiusY2(tl)?;
                clip.SetTopRightRadiusX2(tr)?;
                clip.SetTopRightRadiusY2(tr)?;
                clip.SetBottomLeftRadiusX2(bl)?;
                clip.SetBottomLeftRadiusY2(bl)?;
                clip.SetBottomRightRadiusX2(br)?;
                clip.SetBottomRightRadiusY2(br)?;
            }
        }

        if self.last_size != (w, h) || !self.swapchain_bound {
            let (mut fw, mut fh) = (0, 0);
            // SAFETY: optional out pointers refer to local dimensions.
            let _ = unsafe { ex.GetNativeVideoSize(Some(&mut fw), Some(&mut fh)) };
            let (dw, dh) = if fw > 0 && fh > 0 {
                self.framing
                    .size((w as f32, h as f32), (fw as f32, fh as f32))
            } else {
                (w as f32, h as f32)
            };
            let (dw, dh) = (dw.round().max(1.), dh.round().max(1.));
            // A new size for the engine shows a moment late, so it isn't asked for one with every
            // step of a window that is dragged larger.
            let (now, last, native) = (w as f32, self.last_size.0 as f32, (fw, fh));
            let jumped = last == 0. || now > last * 1.5 || now < last / 1.5;
            let coarse = self.rendered.0 < fw && dw > self.rendered.0 as f32;
            if fw > 0 && (jumped || coarse || !self.swapchain_bound) {
                self.rendered = crate::video::rendered(native, (dw, dh));
                let dst = RECT { left: 0, top: 0, right: self.rendered.0 as i32, bottom: self.rendered.1 as i32 };
                let black = MFARGB { rgbBlue: 0, rgbGreen: 0, rgbRed: 0, rgbAlpha: 255 };
                // SAFETY: updates the Media Foundation windowless swapchain destination rect.
                let _ = unsafe { ex.UpdateVideoStream(None, Some(&dst), Some(&black)) };
            }
            let (rw, rh) = (self.rendered.0.max(1) as f32, self.rendered.1.max(1) as f32);
            let (sx, sy) = (dw / rw, dh / rh);
            let (s, c) = match self.framing.turns % 4 {
                1 => (1., 0.),
                2 => (0., -1.),
                3 => (-1., 0.),
                _ => (0., 1.),
            };
            if let Some(video) = &self.video {
                // SAFETY: scales the picture and turns it about its centre inside the stage clip.
                unsafe {
                    video.SetTransform2(&windows_numerics::Matrix3x2 {
                        M11: c * sx,
                        M12: s * sx,
                        M21: -s * sy,
                        M22: c * sy,
                        // On whole pixels, or a picture in its own size would blur.
                        M31: ((w as f32 - dw * c + dh * s) / 2.).round(),
                        M32: ((h as f32 - dw * s - dh * c) / 2.).round(),
                    })?;
                }
            }
            if fw > 0 {
                self.last_size = (w, h);
            }
        }

        if !self.swapchain_bound {
            self.bind_swapchain(ex);
        }

        // SAFETY: commits visual tree updates atomically to DWM.
        unsafe { self.dcomp.Commit()? };
        Ok(())
    }

    fn bind_swapchain(&mut self, ex: &IMFMediaEngineEx) {
        let Some(video) = &self.video else {
            return;
        };
        // SAFETY: obtains MF's shared swapchain handle, wraps it into a DirectComposition
        // surface, binds it to the video visual, and closes the kernel handle once done.
        unsafe {
            let Ok(handle) = ex.GetVideoSwapchainHandle() else {
                return;
            };
            if handle.is_invalid() || handle.0.is_null() {
                return;
            }
            let bound = self
                .dcomp
                .CreateSurfaceFromHandle(handle)
                .and_then(|surf: IUnknown| video.SetContent(&surf));
            let _ = CloseHandle(handle);
            if bound.is_ok() {
                self.swapchain_bound = true;
                let _ = self.dcomp.Commit();
            }
        }
    }

    fn clear_video(&mut self) {
        self.swapchain_bound = false;
        self.last_size = (0, 0);
        if let Some(video) = &self.video {
            // SAFETY: clears the video visual content between tracks.
            unsafe {
                let _ = video.SetContent(None::<&IUnknown>);
                let _ = self.dcomp.Commit();
            }
        }
    }

    fn attach(&mut self, hwnd: HWND) -> Result<()> {
        // SAFETY: builds the DirectComposition target and visuals for our own underlay HWND.
        unsafe {
            let target = self
                .dcomp
                .CreateTargetForHwnd(hwnd, true)
                .context("DirectComposition target for underlay")?;
            let root = self.dcomp.CreateVisual()?;
            let clip = self.dcomp.CreateRectangleClip()?;
            root.SetClip(&clip)?;
            let backdrop = self.dcomp.CreateVisual()?;
            let black = self.make_black_surface()?;
            backdrop.SetContent(&black)?;
            let video = self.dcomp.CreateVisual()?;
            video.SetBitmapInterpolationMode(DCOMPOSITION_BITMAP_INTERPOLATION_MODE_LINEAR)?;
            root.AddVisual(&backdrop, false, None)?;
            root.AddVisual(&video, true, Some(&backdrop))?;
            target.SetRoot(&root)?;
            self.dcomp.Commit()?;
            self.target_hwnd = Some(hwnd);
            self.target = Some(target);
            self.root = Some(root);
            self.clip = Some(clip);
            self.backdrop = Some(backdrop);
            self.black_surface = Some(black);
            self.video = Some(video);
            self.swapchain_bound = false;
        }
        Ok(())
    }

    /// Creates a 1×1 opaque black DirectComposition surface for zero-cost letterbox fill.
    unsafe fn make_black_surface(&self) -> Result<IDCompositionSurface> {
        // SAFETY: 1x1 BGRA pixel uploaded once between BeginDraw and EndDraw.
        unsafe {
            let surface = self.dcomp.CreateSurface(
                1,
                1,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_ALPHA_MODE_IGNORE,
            )?;
            let mut offset = POINT::default();
            let texture: ID3D11Texture2D = surface.BeginDraw(None, &mut offset)?;
            let pixel: [u8; 4] = [0, 0, 0, 255];
            let area = D3D11_BOX {
                left: offset.x as u32,
                top: offset.y as u32,
                front: 0,
                right: offset.x as u32 + 1,
                bottom: offset.y as u32 + 1,
                back: 1,
            };
            self.context
                .UpdateSubresource(&texture, 0, Some(&area), pixel.as_ptr().cast(), 4, 0);
            surface.EndDraw()?;
            Ok(surface)
        }
    }
}

/// Live Media Foundation playback engine.
pub struct Engine {
    mf_started: bool,
    engine: IMFMediaEngine,
    ex: IMFMediaEngineEx,
    dcomp: Option<DCompHost>,
    underlay: Option<Underlay>,
    pub gate: Arc<TimeGate>,
    pub audio: Arc<std::sync::Mutex<crate::audio::Control>>,
    fps: f64,
}

impl Engine {
    /// Creates the engine with hardware DXVA decode and DirectComposition presentation.
    /// Pass `windowless = false` for headless tests that have no underlay window.
    pub fn new(
        windowless: bool,
        sink: impl Fn(u64, EngineEvent) + Send + Sync + 'static,
    ) -> Result<Self> {
        // SAFETY: MFStartup is balanced in Drop; COM/D3D/MF objects follow documented contracts.
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_FULL).context("MFStartup")?;
            let result = Self::init_inner(windowless, Arc::new(sink));
            if result.is_err() {
                let _ = MFShutdown();
            }
            result
        }
    }

    unsafe fn init_inner(windowless: bool, sink: Sink) -> Result<Self> {
        let gate = Arc::new(TimeGate::default());
        let (d3d, context) = create_d3d11_device().context("D3D11 device for hardware decode")?;
        // SAFETY: enables D3D11 multithread safety required by Media Foundation DXGI manager.
        unsafe {
            if let Ok(mt) = d3d.cast::<ID3D11Multithread>() {
                let _ = mt.SetMultithreadProtected(true);
            }
            let mut reset_token = 0u32;
            let mut dxgi_manager = None;
            MFCreateDXGIDeviceManager(&mut reset_token, &mut dxgi_manager)
                .context("MFCreateDXGIDeviceManager")?;
            let dxgi_manager = dxgi_manager.context("no DXGI device manager")?;
            dxgi_manager.ResetDevice(&d3d, reset_token)?;

            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 3)?;
            let attrs = attrs.context("MFCreateAttributes")?;
            attrs.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &dxgi_manager)?;

            let notify_impl = Notify {
                sink,
                gate: gate.clone(),
                engine: std::sync::Mutex::new(None),
            };
            let notify: IMFMediaEngineNotify = notify_impl.into();
            // Keep a pointer to fill in `engine` right after CreateInstance.
            let notify_unk: IUnknown = notify.cast()?;
            attrs.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify_unk)?;

            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)
                    .context("CLSID_MFMediaEngineClassFactory")?;
            let engine = factory
                .CreateInstance(0, &attrs)
                .context("IMFMediaEngineClassFactory::CreateInstance")?;
            let ex: IMFMediaEngineEx = engine.cast().context("IMFMediaEngineEx")?;

            let audio = Arc::new(std::sync::Mutex::new(crate::audio::Control::default()));
            let effect = crate::audio::effect(audio.clone());
            if let Err(e) = ex.InsertAudioEffect(&effect, true) {
                log::warn!("Audio effect unavailable: {e}");
            }
            // Attach the engine handle into the callback struct.
            let raw_notify: &Notify = windows_core::AsImpl::as_impl(&notify);
            *raw_notify.engine.lock().unwrap() = Some(SendEngine(engine.clone()));

            let dcomp = if windowless {
                ex.EnableWindowlessSwapchainMode(true)
                    .context("EnableWindowlessSwapchainMode")?;
                Some(DCompHost::new(d3d, context)?)
            } else {
                // Headless playback still uses windowless swapchain mode (with no HWND attached)
                // so Media Foundation's own presentation clock drives video frames and Ended events.
                let _ = ex.EnableWindowlessSwapchainMode(true);
                None
            };

            Ok(Self {
                mf_started: true,
                engine,
                ex,
                dcomp,
                underlay: None,
                gate,
                audio,
                fps: 30.0,
            })
        }
    }

    /// Loads `path` for playback, optionally paused. Returns the generation
    /// number for matching asynchronous `EngineEvent`s.
    pub fn open(&mut self, path: &Path, autoplay: bool) -> Result<u64> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let epoch = NEXT.fetch_add(1, Ordering::Relaxed);
        self.gate.generation.store(epoch, Ordering::Release);
        self.gate.last_position_ms.store(0, Ordering::Relaxed);
        if let Some(dcomp) = &mut self.dcomp {
            dcomp.clear_video();
            dcomp.framing = Default::default();
        }
        let url = BSTR::from(path.to_string_lossy().as_ref());
        // SAFETY: calls MF on our live engine with an owned BSTR.
        unsafe {
            let _ = self.engine.SetAutoPlay(autoplay);
            self.engine.SetSource(&url).context("SetSource")?;
            self.engine.Load().context("Load")?;
        }
        Ok(epoch)
    }

    pub fn play(&self) -> Result<()> {
        // SAFETY: live Media Foundation engine.
        unsafe { self.engine.Play().context("Play") }
    }

    pub fn pause(&self) -> Result<()> {
        // SAFETY: live Media Foundation engine.
        unsafe { self.engine.Pause().context("Pause") }
    }

    pub fn stop(&mut self) {
        self.gate.generation.fetch_add(1, Ordering::AcqRel);
        if let Some(dcomp) = &mut self.dcomp {
            dcomp.clear_video();
            dcomp.framing = Default::default();
        }
        // SAFETY: pauses and clears source on our live engine.
        unsafe {
            let _ = self.engine.Pause();
            let _ = self.engine.SetSource(&BSTR::new());
        }
    }

    pub fn reframe(&mut self, framing: crate::video::Framing) {
        if let Some(d) = &mut self.dcomp {
            d.framing = framing;
            d.last_size = (0, 0);
        }
        self.sync_video();
    }

    pub fn scrub(&self, t: f64) {
        use windows::Win32::Media::MediaFoundation::MF_MEDIA_ENGINE_SEEK_MODE_APPROXIMATE;
        // SAFETY: the exact seek on release works even if fast seeks are unavailable.
        let _ = unsafe {
            self.ex
                .SetCurrentTimeEx(t, MF_MEDIA_ENGINE_SEEK_MODE_APPROXIMATE)
        };
    }

    pub fn seek(&self, seconds: f64) -> Result<()> {
        let t = seconds.max(0.0);
        // SAFETY: live Media Foundation engine.
        unsafe {
            self.ex
                .SetCurrentTimeEx(t, MF_MEDIA_ENGINE_SEEK_MODE_NORMAL)
                .or_else(|_| self.engine.SetCurrentTime(t))
                .context("Seek")
        }
    }

    pub fn current_time(&self) -> f64 {
        // SAFETY: read-only query.
        let t = unsafe { self.engine.GetCurrentTime() };
        if t.is_finite() && t >= 0.0 { t } else { 0.0 }
    }

    pub fn endpoint(&self, id: &str) -> Result<()> {
        use windows::Win32::Media::MediaFoundation::IMFMediaEngineAudioEndpointId;
        // SAFETY: endpoint IDs come from active render devices.
        unsafe {
            let sink = self.engine.cast::<IMFMediaEngineAudioEndpointId>()?;
            if id.is_empty() {
                sink.SetAudioEndpointId(windows::core::PCWSTR::null())?;
            } else {
                sink.SetAudioEndpointId(&windows::core::HSTRING::from(id))?;
            }
        }
        Ok(())
    }
    pub fn picture(&self, values: [i8; 4]) -> Result<()> {
        use windows::Win32::Graphics::DirectComposition::IDCompositionDevice3;
        let Some(d) = &self.dcomp else { return Ok(()) };
        let Some(video) = &d.video else { return Ok(()) };
        // SAFETY: the effect and visual share a composition device.
        unsafe {
            if values == [0; 4] {
                video.SetEffect(
                    None::<&windows::Win32::Graphics::DirectComposition::IDCompositionEffect>,
                )?;
            } else {
                let effect = d
                    .dcomp
                    .cast::<IDCompositionDevice3>()?
                    .CreateColorMatrixEffect()?;
                let [brightness, contrast, saturation, warmth] = values.map(|x| x as f32 / 100.);
                for (i, luma) in [0.2126, 0.7152, 0.0722].into_iter().enumerate() {
                    for j in 0..3 {
                        let base = if i == j { 1. + saturation } else { 0. };
                        effect.SetMatrixElement2(
                            i as i32,
                            j as i32,
                            (base - luma * saturation) * (1. + contrast),
                        )?;
                    }
                    effect.SetMatrixElement2(
                        4,
                        i as i32,
                        (brightness - contrast) * 0.5 + warmth * [0.18, 0., -0.18][i],
                    )?;
                }
                video.SetEffect(&effect)?;
            }
            d.dcomp.Commit()?;
        }
        Ok(())
    }

    pub fn set_volume(&self, volume: f64) {
        // SAFETY: live engine.
        let _ = unsafe { self.engine.SetVolume(volume.clamp(0.0, 1.0)) };
    }

    pub fn set_muted(&self, muted: bool) {
        // SAFETY: live engine.
        let _ = unsafe { self.engine.SetMuted(muted) };
    }

    pub fn set_rate(&self, rate: f64) {
        let rate = rate.clamp(0.25, 4.0);
        // SAFETY: live engine; set both current and default rate so track switches keep it.
        unsafe {
            let _ = self.engine.SetDefaultPlaybackRate(rate);
            let _ = self.engine.SetPlaybackRate(rate);
        }
    }

    /// Steps one video frame forward or backward (pauses first). Falls back to seeking by one
    /// frame duration if Media Foundation declines backward stepping on the current GOP.
    pub fn frame_step(&self, forward: bool) {
        let _ = self.pause();
        // SAFETY: live Media Foundation extended engine.
        let ok = unsafe { self.ex.FrameStep(forward) }.is_ok();
        if !ok {
            let delta = (1.0 / self.fps.max(1.0)) * if forward { 1.0 } else { -1.0 };
            let _ = self.seek((self.current_time() + delta).max(0.0));
        }
    }

    /// Switches to `stream_index` among `tracks` and applies the change to MF.
    pub fn select_audio_track(&self, tracks: &[AudioTrack], stream_index: u32) -> Result<()> {
        // SAFETY: updates stream selection flags and commits them atomically.
        unsafe {
            for t in tracks {
                let _ = self
                    .ex
                    .SetStreamSelection(t.stream_index, t.stream_index == stream_index);
            }
            self.ex
                .ApplyStreamSelections()
                .context("ApplyStreamSelections")?;
        }
        Ok(())
    }

    /// Updates the underlay window placement and binds MF's windowless swapchain visual.
    pub fn set_underlay(&mut self, underlay: Option<Underlay>) {
        self.underlay = underlay;
        self.sync_video();
    }

    /// Called after `LoadedMetadata` / `FirstFrameReady` to bind the swapchain if ready.
    pub fn sync_video(&mut self) {
        if let (Some(dcomp), Some(underlay)) = (&mut self.dcomp, self.underlay)
            && let Err(err) = dcomp.sync(underlay, &self.ex)
        {
            log::warn!("video composition sync: {err:#}");
        }
    }

    /// Forces MF to repaint the current frame into its swapchain (e.g. shown again while paused).
    pub fn repaint_video(&mut self) {
        if let Some(dcomp) = &mut self.dcomp {
            dcomp.last_size = (0, 0);
        }
        self.sync_video();
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Shutting down waits for whatever a decoder or a drive is still busy with, and the
        // window mustn't.
        let engine = SendEngine(self.engine.clone());
        let started = std::mem::take(&mut self.mf_started);
        std::thread::spawn(move || {
            let engine = engine;
            // SAFETY: Media Foundation's engine takes calls from any thread. Its shutdown comes
            // before the one that balances MFStartup in `new`.
            unsafe {
                let _ = engine.0.Shutdown();
                drop(engine);
                if started {
                    let _ = MFShutdown();
                }
            }
        });
    }
}

fn create_d3d11_device() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let levels = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
    let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
    // SAFETY: prefers the low-power hardware GPU (DXVA hardware decode), falls back to default
    // hardware, then WARP software adapter if no hardware GPU is present.
    unsafe {
        if let Ok(factory) = CreateDXGIFactory2::<IDXGIFactory6>(DXGI_CREATE_FACTORY_FLAGS(0)) {
            let mut idx = 0;
            while let Ok(adapter) = factory
                .EnumAdapterByGpuPreference::<IDXGIAdapter1>(idx, DXGI_GPU_PREFERENCE_MINIMUM_POWER)
            {
                idx += 1;
                if let Ok(desc) = adapter.GetDesc1()
                    && (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0
                {
                    continue;
                }
                let (mut dev, mut ctx) = (None, None);
                if D3D11CreateDevice(
                    &adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    flags,
                    Some(&levels),
                    D3D11_SDK_VERSION,
                    Some(&mut dev),
                    None,
                    Some(&mut ctx),
                )
                .is_ok()
                    && let (Some(dev), Some(ctx)) = (dev, ctx)
                {
                    return Ok((dev, ctx));
                }
            }
        }
        for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
            let (mut dev, mut ctx) = (None, None);
            if D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                flags,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                Some(&mut ctx),
            )
            .is_ok()
                && let (Some(dev), Some(ctx)) = (dev, ctx)
            {
                return Ok((dev, ctx));
            }
        }
    }
    anyhow::bail!("no Direct3D 11 device available")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        sync::mpsc,
        time::{Duration, Instant},
    };
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

    /// Generates a tiny uncompressed PCM WAV file (44.1 kHz mono, silent/quiet tone).
    fn write_test_wav(path: &Path, duration_secs: f64) -> Result<()> {
        let rate: u32 = 44_100;
        let samples = (rate as f64 * duration_secs) as u32;
        let data_bytes = samples * 2;
        let mut buf = Vec::with_capacity(44 + data_bytes as usize);
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        buf.extend_from_slice(b"WAVE");
        buf.extend_from_slice(b"fmt ");
        buf.extend_from_slice(&16u32.to_le_bytes()); // PCM
        buf.extend_from_slice(&1u16.to_le_bytes()); // PCM format
        buf.extend_from_slice(&1u16.to_le_bytes()); // mono
        buf.extend_from_slice(&rate.to_le_bytes());
        buf.extend_from_slice(&(rate * 2).to_le_bytes()); // byte rate
        buf.extend_from_slice(&2u16.to_le_bytes()); // block align
        buf.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_bytes.to_le_bytes());
        for i in 0..samples {
            let t = i as f64 / rate as f64;
            let sample = ((t * 440.0 * std::f64::consts::TAU).sin() * 4000.0) as i16;
            buf.extend_from_slice(&sample.to_le_bytes());
        }
        fs::write(path, buf)?;
        Ok(())
    }

    /// Generates a short H.264 MP4 using Media Foundation's Sink Writer (NV12 -> H.264).
    fn write_test_mp4(path: &Path, width: u32, height: u32, fps: u32, frames: i64) -> Result<()> {
        use windows::Win32::Media::MediaFoundation::{
            IMFAttributes, MF_MT_AVG_BITRATE, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE,
            MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_PIXEL_ASPECT_RATIO,
            MF_MT_SUBTYPE, MF_SINK_WRITER_DISABLE_THROTTLING, MFCreateAttributes,
            MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFCreateSinkWriterFromURL,
            MFMediaType_Video, MFVideoFormat_H264, MFVideoFormat_NV12,
            MFVideoInterlace_Progressive,
        };
        use windows::core::HSTRING;

        let pack = |hi: u32, lo: u32| (u64::from(hi) << 32) | u64::from(lo);
        // SAFETY: Media Foundation sink writer calls with matched NV12 frame buffers.
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
            let res = (|| -> Result<()> {
                let describe = |subtype: &GUID| -> Result<_> {
                    let ty = MFCreateMediaType()?;
                    ty.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                    ty.SetGUID(&MF_MT_SUBTYPE, subtype)?;
                    ty.SetUINT64(&MF_MT_FRAME_SIZE, pack(width, height))?;
                    ty.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
                    ty.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
                    ty.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                    Ok(ty)
                };
                let out_ty = describe(&MFVideoFormat_H264)?;
                out_ty.SetUINT32(
                    &MF_MT_AVG_BITRATE,
                    if width >= 1920 { 4_000_000 } else { 800_000 },
                )?;
                let in_ty = describe(&MFVideoFormat_NV12)?;
                in_ty.SetUINT32(&MF_MT_DEFAULT_STRIDE, width)?;

                let mut attrs: Option<IMFAttributes> = None;
                MFCreateAttributes(&mut attrs, 1)?;
                let attrs = attrs.context("sink writer attributes")?;
                attrs.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;

                let writer = MFCreateSinkWriterFromURL(
                    &HSTRING::from(path.to_string_lossy().as_ref()),
                    None,
                    &attrs,
                )?;
                let stream = writer.AddStream(&out_ty)?;
                writer.SetInputMediaType(stream, &in_ty, None)?;
                writer.BeginWriting()?;

                let y_size = (width * height) as usize;
                let uv_size = y_size / 2;
                let mut nv12 = vec![128u8; y_size + uv_size];
                let frame_dur = 10_000_000i64 / i64::from(fps);
                for f in 0..frames {
                    let luma = (32 + ((f * 5) % 180)) as u8;
                    nv12[..y_size].fill(luma);
                    let buffer = MFCreateMemoryBuffer(nv12.len() as u32)?;
                    let (mut dst, mut max) = (std::ptr::null_mut(), 0);
                    buffer.Lock(&mut dst, Some(&mut max), None)?;
                    std::ptr::copy_nonoverlapping(nv12.as_ptr(), dst, nv12.len().min(max as usize));
                    buffer.Unlock()?;
                    buffer.SetCurrentLength(nv12.len() as u32)?;
                    let sample = MFCreateSample()?;
                    sample.AddBuffer(&buffer)?;
                    sample.SetSampleTime(f * frame_dur)?;
                    sample.SetSampleDuration(frame_dur)?;
                    writer.WriteSample(stream, &sample)?;
                }
                writer.Finalize()?;
                Ok(())
            })();
            let _ = MFShutdown();
            res
        }
    }

    fn wait_for(
        rx: &mpsc::Receiver<(u64, EngineEvent)>,
        epoch: u64,
        timeout: Duration,
        mut pred: impl FnMut(&EngineEvent) -> bool,
    ) -> Option<EngineEvent> {
        let deadline = Instant::now() + timeout;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok((g, ev)) if g == epoch && pred(&ev) => return Some(ev),
                Ok(_) => {}
                Err(_) => return None,
            }
        }
        None
    }

    /// Opens a generated WAV and a generated MP4 with sound muted and no window shown, checking
    /// metadata, playback position advancing, seeking, end-of-stream, and switching to the next
    /// file in the queue.
    #[test]
    fn plays_generated_wav_and_mp4_muted_with_seek_end_and_next() -> Result<()> {
        // SAFETY: joins COM MTA for the test thread.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let dir = std::env::temp_dir();
        fs::create_dir_all(&dir)?;
        let wav = dir.join(format!("tone-{}.wav", std::process::id()));
        let mp4 = dir.join(format!("clip-{}.mp4", std::process::id()));
        write_test_wav(&wav, 0.9)?;
        let mp4_ready = write_test_mp4(&mp4, 320, 180, 30, 36);

        let (tx, rx) = mpsc::channel();
        let mut engine = Engine::new(false, move |g, ev| {
            let _ = tx.send((g, ev));
        })?;
        engine.set_muted(true);
        engine.set_volume(0.0);

        // 1. Open WAV: verify metadata, advancing position, seek, and end.
        let g1 = engine.open(&wav, true)?;
        // A second engine can prepare a song without taking over playback.
        let (prepared_tx, prepared_rx) = mpsc::channel();
        let mut prepared = Engine::new(false, move |g, ev| {
            let _ = prepared_tx.send((g, ev));
        })?;
        prepared.set_muted(true);
        prepared.set_volume(0.);
        let queued = prepared.open(&wav, false)?;
        assert_ne!(g1, queued);
        let meta1 = wait_for(&rx, g1, Duration::from_secs(5), |e| {
            matches!(e, EngineEvent::LoadedMetadata { .. })
        })
        .expect("WAV LoadedMetadata");
        if let EngineEvent::LoadedMetadata {
            duration,
            has_video,
            ..
        } = meta1
        {
            assert!(
                duration > 0.7 && duration < 1.2,
                "unexpected wav duration: {duration}"
            );
            assert!(!has_video);
        }
        let _ = wait_for(
            &rx,
            g1,
            Duration::from_secs(5),
            |e| matches!(e,EngineEvent::TimeUpdate(t) if *t>0.05),
        );
        let pos1 = engine.current_time();
        assert!(pos1 > 0.05, "expected WAV position to advance, got {pos1}");

        // Seek near end and confirm Ended fires.
        engine.seek(0.65)?;
        let _ = wait_for(&rx, g1, Duration::from_secs(3), |e| {
            matches!(e, EngineEvent::Seeked(_))
        });
        let ended1 = wait_for(&rx, g1, Duration::from_secs(5), |e| {
            matches!(e, EngineEvent::Ended)
        });
        assert!(ended1.is_some(), "WAV should reach Ended");

        wait_for(&prepared_rx, queued, Duration::from_secs(5), |ev| {
            matches!(ev, EngineEvent::LoadedMetadata { .. })
        })
        .expect("Prepared audio metadata");
        assert_eq!(prepared.current_time(), 0.);
        prepared.play()?;
        wait_for(&prepared_rx, queued, Duration::from_secs(5), |ev| {
            matches!(ev, EngineEvent::Playing)
        })
        .expect("Prepared audio playing");
        drop(prepared);
        let processed = engine.audio.lock().unwrap().samples;
        eprintln!("Audio buffers processed: {processed}");
        // 2. Next track: generated MP4 (if H.264 encoder succeeded on this PC).
        match mp4_ready {
            Ok(()) => {
                let input = mp4.clone();
                std::thread::spawn(move || {
                    crate::video::with_reader(&input, |r| {
                        let small = crate::video::frame(r, 0.25, true, || false)?;
                        assert_eq!((small.width, small.height), (160, 90));
                        let full = crate::video::frame(r, 0.6, false, || false)?;
                        assert_eq!((full.width, full.height), (320, 180));
                        eprintln!("Preview and full frame decoded");
                        Ok(())
                    })
                })
                .join()
                .unwrap()?;
                let g2 = engine.open(&mp4, true)?;
                let meta2 = wait_for(&rx, g2, Duration::from_secs(6), |e| {
                    matches!(e, EngineEvent::LoadedMetadata { .. })
                })
                .expect("MP4 LoadedMetadata");
                if let EngineEvent::LoadedMetadata {
                    duration,
                    has_video,
                    video_size,
                    ..
                } = meta2
                {
                    assert!(
                        duration > 0.9 && duration < 1.6,
                        "unexpected mp4 duration: {duration}"
                    );
                    assert!(has_video, "MP4 should report has_video");
                    assert_eq!(video_size, Some((320, 180)));
                }
                let dst = RECT {
                    left: 0,
                    top: 0,
                    right: 320,
                    bottom: 180,
                };
                // SAFETY: configures the windowless swapchain size (no HWND attached).
                let _ = unsafe { engine.ex.UpdateVideoStream(None, Some(&dst), None) };
                let _ = wait_for(
                    &rx,
                    g2,
                    Duration::from_secs(5),
                    |e| matches!(e,EngineEvent::TimeUpdate(t) if *t>0.05),
                );
                let pos2 = engine.current_time();
                assert!(pos2 > 0.05, "expected MP4 position to advance, got {pos2}");

                engine.pause()?;
                let _ = wait_for(&rx, g2, Duration::from_secs(2), |e| {
                    matches!(e, EngineEvent::Paused)
                });
                engine.seek(0.95)?;
                let _ = wait_for(&rx, g2, Duration::from_secs(3), |e| {
                    matches!(e, EngineEvent::Seeked(_))
                });
                assert!(
                    (engine.current_time() - 0.95).abs() < 0.25,
                    "seeked position: {}",
                    engine.current_time()
                );
                engine.play()?;
                let ended2 = wait_for(&rx, g2, Duration::from_secs(5), |e| {
                    matches!(e, EngineEvent::Ended)
                });
                assert!(
                    ended2.is_some(),
                    "MP4 should reach Ended (t={})",
                    engine.current_time()
                );
            }
            Err(err) => {
                eprintln!("SKIPPED MP4 generation on this machine: {err:#}");
            }
        }

        drop(engine);
        let _ = fs::remove_file(&wav);
        let _ = fs::remove_file(&mp4);
        Ok(())
    }

    /// Measures idle, paused, and 1080p playing CPU% and private memory without showing a window.
    #[test]
    #[ignore = "performance measurement run explicitly"]
    fn measure_idle_paused_and_1080p_playback() -> Result<()> {
        use windows::Win32::Foundation::FILETIME;
        use windows::Win32::System::{
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
            Threading::{GetCurrentProcess, GetProcessTimes},
        };

        let sample_stats = || -> (u64, u64) {
            // SAFETY: queries current process CPU time and private working set.
            unsafe {
                let proc = GetCurrentProcess();
                let (mut c, mut e, mut k, mut u) = (
                    FILETIME::default(),
                    FILETIME::default(),
                    FILETIME::default(),
                    FILETIME::default(),
                );
                let _ = GetProcessTimes(proc, &mut c, &mut e, &mut k, &mut u);
                let ft = |t: FILETIME| {
                    ((u64::from(t.dwHighDateTime)) << 32) | u64::from(t.dwLowDateTime)
                };
                let cpu_100ns = ft(k) + ft(u);
                let mut mem = PROCESS_MEMORY_COUNTERS_EX {
                    cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
                    ..Default::default()
                };
                let _ = GetProcessMemoryInfo(
                    proc,
                    (&raw mut mem).cast(),
                    size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
                );
                (cpu_100ns, mem.PrivateUsage as u64)
            }
        };

        let measure_window = |secs: f64| -> (f64, f64) {
            let (cpu0, _) = sample_stats();
            let t0 = Instant::now();
            std::thread::sleep(Duration::from_secs_f64(secs));
            let dt = t0.elapsed().as_secs_f64();
            let (cpu1, priv_bytes) = sample_stats();
            let cpu_secs = (cpu1.saturating_sub(cpu0)) as f64 / 10_000_000.0;
            (
                (cpu_secs / dt) * 100.0,
                priv_bytes as f64 / (1024.0 * 1024.0),
            )
        };

        // SAFETY: joins COM MTA for the benchmark thread.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let dir = std::env::temp_dir();
        fs::create_dir_all(&dir)?;
        let mp4 = dir.join(format!("bench-1080p-{}.mp4", std::process::id()));
        write_test_mp4(&mp4, 1920, 1080, 30, 120)?;

        // Idle (before opening media).
        let (tx, rx) = mpsc::channel();
        let mut engine = Engine::new(false, move |g, ev| {
            let _ = tx.send((g, ev));
        })?;
        engine.set_muted(true);
        std::thread::sleep(Duration::from_millis(300));
        let (idle_cpu, idle_mb) = measure_window(1.5);

        // Playing 1080p (HUD hidden -> time gate off).
        engine.gate.ui_visible.store(false, Ordering::Relaxed);
        let epoch = engine.open(&mp4, true)?;
        let _ = wait_for(&rx, epoch, Duration::from_secs(6), |e| {
            matches!(e, EngineEvent::LoadedMetadata { .. })
        });
        let dst = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        // SAFETY: drives full 1920x1080 hardware decode + video processor swapchain without a window.
        let _ = unsafe { engine.ex.UpdateVideoStream(None, Some(&dst), None) };
        let _ = wait_for(&rx, epoch, Duration::from_secs(4), |e| {
            matches!(e, EngineEvent::Playing)
        });
        std::thread::sleep(Duration::from_millis(300));
        let (play_cpu, play_mb) = measure_window(2.0);

        // Paused 1080p.
        engine.pause()?;
        let _ = wait_for(&rx, epoch, Duration::from_secs(2), |e| {
            matches!(e, EngineEvent::Paused)
        });
        std::thread::sleep(Duration::from_millis(400));
        let (pause_cpu, pause_mb) = measure_window(1.5);

        println!(
            "MEDIA_PERF idle={idle_cpu:.2}%/{idle_mb:.1}MB paused={pause_cpu:.2}%/{pause_mb:.1}MB play1080p={play_cpu:.2}%/{play_mb:.1}MB"
        );

        drop(engine);
        let _ = fs::remove_file(&mp4);
        Ok(())
    }
}

pub fn devices() -> Vec<(String, String)> {
    use windows::Win32::{
        Foundation::PROPERTYKEY,
        Media::Audio::{DEVICE_STATE_ACTIVE, IMMDeviceEnumerator, MMDeviceEnumerator, eRender},
        System::Com::{
            COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize, STGM_READ,
        },
    };
    // SAFETY: query render endpoints on a dedicated COM thread and copy their identifiers.
    unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            return vec![];
        }
        let result = (|| -> Result<Vec<_>> {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER)?;
            let list = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            let key = PROPERTYKEY {
                fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
                pid: 14,
            };
            Ok((0..list.GetCount()?)
                .filter_map(|i| {
                    let dev = list.Item(i).ok()?;
                    let ptr = dev.GetId().ok()?;
                    let id = ptr.to_string().ok();
                    CoTaskMemFree(Some(ptr.0.cast()));
                    let name =
                        prop_string(&dev.OpenPropertyStore(STGM_READ).ok()?.GetValue(&key).ok()?)?;
                    Some((id?, name))
                })
                .collect())
        })();
        CoUninitialize();
        result.unwrap_or_default()
    }
}
