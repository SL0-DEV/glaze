//! Independent, audio-disabled source reader. One outstanding wake and one latest request.
use crate::app::{Media, Message, format_time};
use anyhow::{Context, Result, ensure};
use glaze_app::{
    Handle, files,
    glaze_ui::{Image, icons::Icon},
    picture,
};
use std::{
    collections::VecDeque,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
};
use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::Com::{
            COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize, StructuredStorage::PROPVARIANT,
        },
        UI::Shell::{FOLDERID_Pictures, FOLDERID_Screenshots},
    },
    core::{GUID, HSTRING},
};

#[derive(Default, Clone, Copy)]
pub struct Framing {
    pub turns: u8,
    pub fill: bool,
    pub aspect: usize,
}
impl Framing {
    /// The width over the height of the picture as it is seen; none while it fills any shape.
    pub fn shape(self, native: (u32, u32)) -> Option<f32> {
        if self.fill || native.0 == 0 || native.1 == 0 {
            return None;
        }
        let (w, h) = self.size((1000.0, 1000.0), (native.0 as f32, native.1 as f32));
        Some(if self.turns % 2 == 1 { h / w } else { w / h })
    }
    pub fn size(self, (w, h): (f32, f32), (fw, fh): (f32, f32)) -> (f32, f32) {
        let (w, h) = if self.turns % 2 == 1 { (h, w) } else { (w, h) };
        let ratio = match self.aspect {
            1 => 16. / 9.,
            2 => 4. / 3.,
            3 => 2.39,
            _ => fw / fh.max(1.),
        };
        let height = if self.fill {
            h.max(w / ratio)
        } else {
            h.min(w / ratio)
        };
        (height * ratio, height)
    }
}
/// How large a video of `native` size is decoded to be shown `shown` large: whole, or halved for as
/// long as that is enough. The graphics card scales the rest.
pub fn rendered(native: (u32, u32), shown: (f32, f32)) -> (u32, u32) {
    let mut size = native;
    while size.0 % 4 == 0 && size.1 % 4 == 0 && (size.0 / 2) as f32 >= shown.0 && (size.1 / 2) as f32 >= shown.1 {
        size = (size.0 / 2, size.1 / 2);
    }
    size
}

#[derive(Default)]
pub struct Video {
    pub framing: Framing,
    pub chapters: Vec<(f64, String)>,
    pub a: Option<f64>,
    pub b: Option<f64>,
    pub held: Option<(u16, u64, bool)>,
    worker: Option<Previews>,
    cache: VecDeque<(u64, Arc<Image>)>,
}
struct Previews {
    wake: mpsc::SyncSender<()>,
    wanted: Arc<AtomicU64>,
}
const IDLE: u64 = u64::MAX;
impl Drop for Previews {
    fn drop(&mut self) {
        self.wanted.store(IDLE, Ordering::Release);
    }
}
impl Video {
    pub fn discard_previews(&mut self) {
        self.worker = None;
        self.cache.clear();
    }
    pub fn cancel(&self) {
        if let Some(p) = &self.worker {
            p.wanted.store(IDLE, Ordering::Release);
        }
    }
    pub fn remember(&mut self, key: u64, image: Arc<Image>) {
        if self.cache.len() >= 24 {
            self.cache.pop_front();
        }
        self.cache.push_back((key, image));
    }
    pub fn preview(&self, t: f64) -> Option<Arc<Image>> {
        self.cache
            .iter()
            .find(|(k, _)| *k == t as u64)
            .map(|(_, im)| im.clone())
    }
    pub fn request(&mut self, path: PathBuf, epoch: u64, t: f64, handle: Handle<Message>) {
        if self.preview(t).is_some() {
            self.cancel();
            return;
        }
        let p = self.worker.get_or_insert_with(|| {
            let (wake, rx) = mpsc::sync_channel(1);
            let wanted = Arc::new(AtomicU64::new(IDLE));
            let current = wanted.clone();
            std::thread::spawn(move || {
                let _ = with_reader(&path, |reader| {
                    while rx.recv().is_ok() {
                        let k = current.load(Ordering::Acquire);
                        if k == IDLE {
                            continue;
                        }
                        let stale = || current.load(Ordering::Acquire) != k;
                        if let Ok(img) = frame(reader, k as f64, true, stale)
                            && !stale()
                        {
                            handle.send(Message::Preview(epoch, k, Arc::new(img)));
                        }
                    }
                    Ok(())
                });
            });
            Previews { wake, wanted }
        });
        if p.wanted.swap(t as u64, Ordering::AcqRel) != t as u64 {
            let _ = p.wake.try_send(());
        }
    }
}
const STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
pub fn with_reader(path: &Path, run: impl FnOnce(&IMFSourceReader) -> Result<()>) -> Result<()> {
    // SAFETY: the reader stays on this MTA thread and drops before shutdown.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let result = MFStartup(MF_VERSION, MFSTARTUP_FULL)
            .map_err(anyhow::Error::from)
            .and_then(|_| {
                let result = (|| {
                    let mut attrs = None;
                    MFCreateAttributes(&mut attrs, 1)?;
                    let attrs = attrs.context("Video attributes")?;
                    attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
                    let reader =
                        MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), &attrs)?;
                    reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
                    reader.SetStreamSelection(STREAM, true)?;
                    let ty = MFCreateMediaType()?;
                    ty.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                    ty.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
                    reader.SetCurrentMediaType(STREAM, None, &ty)?;
                    run(&reader)
                })();
                let _ = MFShutdown();
                result
            });
        CoUninitialize();
        result
    }
}
pub fn frame(
    reader: &IMFSourceReader,
    t: f64,
    small: bool,
    stale: impl Fn() -> bool,
) -> Result<Image> {
    // SAFETY: the synchronous reader returns a locked contiguous RGB32 sample.
    // Validate dimensions, signed stride and buffer length before indexing it.
    unsafe {
        let target = (t * 1e7) as i64;
        reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(target))?;
        for _ in 0..600 {
            ensure!(!stale(), "Canceled");
            let (mut sample, mut flags, mut pts) = (None, 0, 0);
            reader.ReadSample(
                STREAM,
                0,
                None,
                Some(&mut flags),
                Some(&mut pts),
                Some(&mut sample),
            )?;
            ensure!(
                flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 == 0,
                "End of video"
            );
            let Some(sample) = sample else { continue };
            if !small && pts.saturating_add(sample.GetSampleDuration().unwrap_or(1)) <= target {
                continue;
            }
            let ty = reader.GetCurrentMediaType(STREAM)?;
            let wh = ty.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let (w, h) = ((wh >> 32) as usize, wh as u32 as usize);
            ensure!(
                w > 0 && h > 0 && w * h <= picture::MAX_PIXELS as usize,
                "Unsupported frame size"
            );
            let stride = ty
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .map(|v| v as i32)
                .unwrap_or(-((w * 4) as i32));
            let pitch = stride.unsigned_abs() as usize;
            let rows = h;
            let mut area = MFVideoArea::default();
            let blob = std::slice::from_raw_parts_mut(
                (&raw mut area).cast::<u8>(),
                size_of::<MFVideoArea>(),
            );
            let native = reader
                .GetNativeMediaType(STREAM, 0)?
                .GetUINT64(&MF_MT_FRAME_SIZE)?;
            let (x0, y0, w, h) = if ty
                .GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, blob, None)
                .is_ok()
            {
                (
                    area.OffsetX.value.max(0) as usize,
                    area.OffsetY.value.max(0) as usize,
                    area.Area.cx as usize,
                    area.Area.cy as usize,
                )
            } else {
                (
                    0,
                    0,
                    w.min((native >> 32) as usize),
                    h.min(native as u32 as usize),
                )
            };
            ensure!(
                w > 0 && h > 0 && x0 + w <= (wh >> 32) as usize && y0 + h <= rows,
                "Invalid video aperture"
            );
            let step = if small { w.max(h).div_ceil(240) } else { 1 };
            let (width, height) = (w.div_ceil(step), h.div_ceil(step));
            let mut pixels = Vec::with_capacity(width * height * 4);
            let buf = sample.ConvertToContiguousBuffer()?;
            let (mut ptr, mut len) = (std::ptr::null_mut(), 0);
            buf.Lock(&mut ptr, None, Some(&mut len))?;
            if ptr.is_null() || pitch < (x0 + w) * 4 || pitch * rows > len as usize {
                buf.Unlock()?;
                anyhow::bail!("Invalid video buffer");
            }
            let src = std::slice::from_raw_parts(ptr, len as usize);
            for y in (y0..y0 + h).step_by(step) {
                let off = if stride < 0 { rows - y - 1 } else { y } * pitch;
                for x in (x0..x0 + w).step_by(step) {
                    let i = off + x * 4;
                    pixels.extend_from_slice(&[src[i], src[i + 1], src[i + 2], 255]);
                }
            }
            buf.Unlock()?;
            return Ok(Image {
                width: width as u32,
                height: height as u32,
                pixels,
            });
        }
    }
    anyhow::bail!("No frame here")
}

impl Media {
    pub fn mark(&mut self) {
        let pos = self
            .engine
            .as_ref()
            .map_or(self.position, |e| e.current_time());
        let msg = match (self.video.a, self.video.b) {
            (Some(a), None) if pos > a + 0.25 => {
                self.video.b = Some(pos);
                format!("Repeat {} – {}", format_time(a), format_time(pos))
            }
            (Some(_), _) => {
                self.video.a = None;
                self.video.b = None;
                "Repeat off".into()
            }
            _ => {
                self.video.a = Some(pos);
                format!("Start at {} · Press L to set the end", format_time(pos))
            }
        };
        self.sync_time_gate();
        self.toast(Icon::Clock, msg);
    }
    pub fn capture(&mut self) {
        if self.fixture_mode || !self.has_video {
            return;
        }
        let Some(track) = self.queue.current_track() else {
            return;
        };
        let path = track.path.clone();
        let t = self
            .engine
            .as_ref()
            .map_or(self.position, |e| e.current_time());
        self.handle.spawn("media-frame", move |handle| {
            let result = with_reader(&path, |r| {
                let img = frame(r, t, false, || false)?;
                let folder = files::known(&FOLDERID_Screenshots)
                    .or_else(|| files::known(&FOLDERID_Pictures).map(|p| p.join("Screenshots")))
                    .context("Pictures folder unavailable")?;
                std::fs::create_dir_all(&folder)?;
                let name = files::free_name(
                    &folder,
                    &format!("Frame {}", format_time(t).replace(':', "-")),
                    "png",
                )?;
                let bytes = picture::encode(&img, picture::Format::Png)?;
                std::fs::File::create_new(name)?.write_all(&bytes)?;
                Ok(())
            });
            handle.send(match result {
                Ok(()) => Message::Toast(Icon::Check, "Frame saved to Screenshots".into()),
                Err(e) => Message::Toast(Icon::Warning, format!("Couldn't save frame · {e}")),
            });
        });
    }
    /// The width over the height of the video that is shown, as it is seen.
    pub fn video_shape(&self) -> Option<f32> {
        let native = self.queue.current_track().filter(|_| self.is_video_view())?.dimensions?;
        self.video.framing.shape(native)
    }
    /// Gives the window the shape of its video: as wide as it was, where the display has the height.
    pub fn fit_window(&mut self) {
        let whole = self.window.is_maximized() || self.window.is_fullscreen();
        let (Some(shape), Some((x, y, w, h))) = (glaze_app::Model::shape(self), self.window.placed()) else {
            return;
        };
        let (size, scale) = (self.window.size(), self.window.scale());
        let (width, height) = (size.0 * scale, size.1 * scale);
        if whole || (width / height / shape - 1.).abs() < 0.01 {
            return;
        }
        let frame = (w - width.round() as i32, h - height.round() as i32);
        let work = glaze_app::glaze_ui::screen_at(x + w / 2, y + h / 2).work;
        let tallest = (work.3 - work.1) as f32 * 0.9 - frame.1 as f32;
        let width = width.min(tallest * shape);
        let old = (w, h);
        let (w, h) = (width.round() as i32 + frame.0, (width / shape).round() as i32 + frame.1);
        // About its middle, inside the display.
        let place = |start: i32, before: i32, now: i32, low: i32, high: i32| {
            (start + (before - now) / 2).min(high - now).max(low)
        };
        self.window.place((place(x, old.0, w, work.0, work.2), place(y, old.1, h, work.1, work.3), w, h));
    }
    pub fn reframe(&mut self, change: impl FnOnce(&mut Framing)) {
        change(&mut self.video.framing);
        if let Some(engine) = &mut self.engine {
            engine.reframe(self.video.framing);
        }
        self.fit_window();
        self.wake_hud();
    }
}

#[test]
fn fit_fill_and_rotation_preserve_centered_geometry() {
    let mut f = Framing::default();
    assert_eq!(f.size((400., 300.), (800., 400.)), (400., 200.));
    f.fill = true;
    assert_eq!(f.size((400., 300.), (800., 400.)), (600., 300.));
    f.turns = 1;
    assert_eq!(f.size((400., 300.), (800., 400.)), (800., 400.));
    assert_eq!(f.shape((800, 400)), None);
    f.fill = false;
    assert_eq!(f.shape((800, 400)), Some(0.5));
    f.turns = 0;
    assert_eq!(f.shape((800, 400)), Some(2.));
}

#[test]
fn a_large_video_is_halved_only_while_that_is_enough() {
    assert_eq!(rendered((3840, 2160), (1100., 619.)), (1920, 1080));
    assert_eq!(rendered((3840, 2160), (900., 506.)), (960, 540));
    assert_eq!(rendered((3840, 2160), (2560., 1440.)), (3840, 2160));
    assert_eq!(rendered((1920, 1080), (1920., 1080.)), (1920, 1080));
}
