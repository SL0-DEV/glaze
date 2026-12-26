//! Windows Graphics Capture lives exclusively on the recording thread, and so does its sound.
use crate::{
    encode::{FPS, Gif, Media, Movie},
    sound::{Ears, Heard},
};
use anyhow::{Context, Result, ensure};
use glaze_app::{
    Model, Window, files,
    glaze_ui::{
        Op, Point, Rect, Role, ShadowLevel, TextRole,
        el::{self, Align, El, col, row, text, token},
        icons::Icon,
    },
    parts,
};
use glaze_config::RecordingConfig;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use windows::{
    Graphics::{
        Capture::*,
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
    },
    Win32::{
        Foundation::{HWND, POINT},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::*,
            Dxgi::{
                Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
                IDXGIDevice,
            },
            Gdi::{MONITOR_DEFAULTTONULL, MonitorFromPoint},
        },
        System::WinRT::{Direct3D11::*, Graphics::Capture::IGraphicsCaptureItemInterop},
    },
    core::{Interface, factory},
};

#[derive(Clone, Copy)]
pub struct Target {
    pub at: (i32, i32),
    pub area: Rect,
    pub window: Option<isize>,
    pub pointer: bool,
    pub gif: bool,
}

/// What the stop control and the recording share while it runs.
#[derive(Default)]
pub struct Live {
    pub stop: AtomicBool,
    /// What is seen and heard meanwhile isn't kept.
    pub paused: AtomicBool,
    pub sound: Heard,
    pub mic: Heard,
}

pub struct Pill {
    window: Window,
    pub label: String,
    /// Counted down, and not saving yet.
    pub running: bool,
    /// Since when it is paused, and for how long it was before.
    held: Option<Instant>,
    away: Duration,
    pub live: Arc<Live>,
    /// The loudness and trouble it shows of the PC's sound and the microphone.
    pub heard: [(u8, Option<&'static str>); 2],
    pub result: Option<PathBuf>,
    pub done: bool,
    pub close: bool,
    pub reveal: bool,
}
impl Pill {
    pub const SIZE: (f32, f32) = (354., 88.);
    pub fn new(options: RecordingConfig) -> Self {
        Self {
            window: Window::default(),
            label: "Starting in 3".into(),
            running: false,
            held: None,
            away: Duration::ZERO,
            live: Arc::new(Live {
                stop: false.into(),
                paused: false.into(),
                sound: Heard::new(options.sound),
                mic: Heard::new(options.mic),
            }),
            heard: Default::default(),
            result: None,
            done: false,
            close: false,
            reveal: false,
        }
    }
    /// Pauses the recording, or goes on with it.
    pub fn pause(&mut self) {
        match self.held.take() {
            Some(since) => self.away += since.elapsed(),
            None => self.held = Some(Instant::now()),
        }
        self.live.paused.store(self.held.is_some(), Ordering::Relaxed);
    }
    pub fn paused(&self) -> bool {
        self.held.is_some()
    }
    /// How long the video is by now, of a recording that began at `start`.
    pub fn length(&self, start: Instant) -> Duration {
        self.held.unwrap_or_else(Instant::now).saturating_duration_since(start).saturating_sub(self.away)
    }
    /// Catches up with what the recording hears. Says whether that changes the picture.
    pub fn hear(&mut self) -> bool {
        // As many steps as the meter has pixels.
        let now = [&self.live.sound, &self.live.mic].map(|h| (h.level() / 6 * 6, h.trouble()));
        std::mem::replace(&mut self.heard, now) != now
    }
    /// A source's button: struck out while it is off, with a meter under it while it is on.
    fn source(&self, i: usize) -> El<Self> {
        let (name, glyph, heard) = [
            ("PC sound", Icon::Volume(2), &self.live.sound),
            ("Microphone", Icon::Mic, &self.live.mic),
        ][i];
        let (on, (level, trouble)) = (heard.on(), self.heard[i]);
        let hint = match (on, trouble) {
            (true, Some(trouble)) => trouble.into(),
            (true, None) => format!("{name} is on"),
            (false, _) => format!("{name} is off"),
        };
        let button = parts::tool(glyph, name, move |m: &mut Self| [&m.live.sound, &m.live.mic][i].flip())
            .role(Role::Switch)
            .checked(on)
            .tooltip(hint);
        if on {
            let meter = el::el().absolute(9., 28.).w(16.).h(2.).radius(1.).fill(token::FILL);
            return button.child(meter.child(el::el().w(16. * f32::from(level) / 100.).h(2.).radius(1.).fill(token::ACCENT)));
        }
        button.color(token::SECONDARY).child(
            el::paint(|f, rect, _| {
                let color = f.theme.color.secondary;
                let width = rect.width() / 11.;
                let (from, to) = (Point::new(rect.left, rect.top), Point::new(rect.right, rect.bottom));
                f.push(Op::Line { from, to, width, color });
            })
            .absolute(8.5, 8.5)
            .size(17.),
        )
    }
}
impl Model for Pill {
    type Message = ();
    fn window(&mut self) -> &mut Window {
        &mut self.window
    }
    fn message(&mut self, _: ()) {}
    fn view(&self) -> El<Self> {
        let failed = self.done && self.result.is_none();
        let sign = match (self.done, failed) {
            (false, _) if self.paused() => el::el().size(10.).radius(5.).fill(token::TERTIARY),
            // The light of a camera that is on.
            (false, _) => el::el().size(10.).radius(5.).fill(parts::DANGER),
            (true, true) => el::icon(Icon::Warning).size(17.).color(parts::DANGER),
            (true, false) => el::icon(Icon::Check).size(17.).color(token::ACCENT),
        };
        let trouble = match (self.done, self.paused()) {
            (true, _) => None,
            (false, true) => Some("Paused"),
            (false, false) => self.heard.iter().find_map(|h| h.1),
        };
        let mut pill = row()
            .key("pill")
            .h(48.)
            .max_w(Self::SIZE.0 - 32.)
            .pad_x(10.)
            .gap(4.)
            .radius(24.)
            .align(Align::Center)
            .fill(el::Paint::Theme(|t| t.color.elevated.with_alpha(1.)))
            .shadow_level(ShadowLevel::Popover)
            .child(row().pad_x(6.).child(sign))
            .child(
                col()
                    // As wide as "Paused", so the buttons stay under the pointer.
                    .min_w(if self.running { 46. } else { 0. })
                    .pad_x(4.)
                    .child(text(self.label.clone()).wrap(2).tooltip(self.label.clone()))
                    .children(trouble.map(|trouble| {
                        text(trouble).font(TextRole::Caption).color(token::SECONDARY).tooltip(trouble)
                    })),
            );
        if self.done {
            if self.result.is_some() {
                pill = pill.child(parts::tool(Icon::Folder, "Show in folder", |m: &mut Self| {
                    m.reveal = true
                }));
            }
            pill = pill
                .child(parts::tool(Icon::Close, "Close", |m: &mut Self| m.close = true))
                .child(
                    el::el()
                        .absolute(0., 0.)
                        .key("done")
                        .on_timeout(Duration::from_secs(10), |m: &mut Self| m.close = true),
                );
        } else if !self.live.stop.load(Ordering::Relaxed) {
            pill = pill.child(self.source(0)).child(self.source(1));
            if self.running {
                let (glyph, name) = if self.paused() { (Icon::Play, "Go on recording") } else { (Icon::Pause, "Pause") };
                pill = pill.child(parts::tool(glyph, name, Self::pause).key("pause"));
            }
            pill = pill.child(
                row()
                    .key("stop")
                    .size(30.)
                    .radius(15.)
                    .align(Align::Center)
                    .justify(el::Justify::Center)
                    .role(Role::Button)
                    .label("Stop")
                    .tooltip("Stop, and keep the video")
                    .fill(token::FILL)
                    .on_press(|m: &mut Self| m.live.stop.store(true, Ordering::Relaxed))
                    .child(el::el().size(11.).radius(3.).fill(token::LABEL)),
            );
        }
        el::el().w_full().h_full().pad_y(16.).align(Align::Center).child(pill)
    }
}

pub struct Source {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    context: ID3D11DeviceContext,
    staging: ID3D11Texture2D,
    region: D3D11_BOX,
    size: (u32, u32),
    pixels: Vec<u8>,
}
impl Source {
    pub fn open(target: Target, video: bool) -> Result<Self> {
        ensure!(
            GraphicsCaptureSession::IsSupported()?,
            "Recording is unavailable on this version of Windows."
        );
        let interop: IGraphicsCaptureItemInterop = factory::<GraphicsCaptureItem, _>()?;
        // SAFETY: the selected HWND or monitor came from the frozen picker. If it has
        // disappeared, fail instead of silently recording a different source.
        unsafe {
            let item: GraphicsCaptureItem = if let Some(window) = target.window {
                interop.CreateForWindow(HWND(window as _))?
            } else {
                let monitor = MonitorFromPoint(
                    POINT {
                        x: target.at.0,
                        y: target.at.1,
                    },
                    MONITOR_DEFAULTTONULL,
                );
                interop.CreateForMonitor(monitor)?
            };
            let size = item.Size()?;
            let (x, y, w, h) = if target.window.is_some() {
                (0, 0, size.Width as u32, size.Height as u32)
            } else {
                let r = target.area;
                (r.left as u32, r.top as u32, r.width() as u32, r.height() as u32)
            };
            // Only NV12 encoding requires even dimensions.
            let (w, h) = if video { (w & !1, h & !1) } else { (w, h) };
            ensure!(
                w >= 16 && h >= 16 && x + w <= size.Width as u32 && y + h <= size.Height as u32,
                "Choose a larger area inside one display."
            );
            let (mut device, mut context) = (None, None);
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device = device.context("Direct3D device")?;
            let context = context.context("Direct3D context")?;
            let winrt: IDirect3DDevice =
                CreateDirect3D11DeviceFromDXGIDevice(&device.cast::<IDXGIDevice>()?)?.cast()?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                &winrt,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                2,
                size,
            )?;
            let session = pool.CreateCaptureSession(&item)?;
            session.SetIsCursorCaptureEnabled(target.pointer)?;
            // Windows would outline the whole screen, whatever part of it is wanted.
            if target.window.is_none() {
                let _ = GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless)
                    .and_then(|asked| asked.join());
                if let Err(error) = session.SetIsBorderRequired(false) {
                    log::info!("Windows keeps its outline: {error}");
                }
            }
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_STAGING,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..Default::default()
            };
            let mut staging = None;
            device.CreateTexture2D(&desc, None, Some(&mut staging))?;
            let region = D3D11_BOX {
                left: x,
                top: y,
                front: 0,
                right: x + w,
                bottom: y + h,
                back: 1,
            };
            session.StartCapture()?;
            Ok(Self {
                pool,
                session,
                context,
                staging: staging.context("Frame buffer")?,
                region,
                size: (w, h),
                pixels: vec![0; (w * h * 4) as usize],
            })
        }
    }
    pub fn sample(&self) -> Vec<u8> {
        self.pixels.as_chunks::<4>().0.iter().step_by(251).flat_map(|p| p[..3].iter().copied()).collect()
    }

    pub fn picture(&self) -> glaze_app::glaze_ui::Image {
        glaze_app::glaze_ui::Image {
            width: self.size.0,
            height: self.size.1,
            pixels: self.pixels.clone(),
        }
    }

    pub fn read(&mut self) -> Result<bool> {
        let frame = match self.pool.TryGetNextFrame() {
            Ok(frame) => frame,
            Err(e) if e.code().0 == 0 => return Ok(false),
            Err(e) => return Err(e.into()),
        };
        let content = frame.ContentSize()?;
        if content.Width < self.region.right as i32 || content.Height < self.region.bottom as i32 {
            frame.Close()?;
            return Ok(false);
        }
        let surface: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
        // SAFETY: region was checked against content size and the initial pool size.
        // Each row is copied before unmapping the read-only staging texture.
        unsafe {
            let texture: ID3D11Texture2D = surface.GetInterface()?;
            self.context
                .CopySubresourceRegion(&self.staging, 0, 0, 0, 0, &texture, 0, Some(&self.region));
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            for (i, row) in self.pixels.chunks_exact_mut(self.size.0 as usize * 4).enumerate() {
                std::ptr::copy_nonoverlapping(
                    mapped.pData.cast::<u8>().add(i * mapped.RowPitch as usize),
                    row.as_mut_ptr(),
                    row.len(),
                );
            }
            self.context.Unmap(&self.staging, 0);
        }
        frame.Close()?;
        Ok(true)
    }
}
impl Drop for Source {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

pub fn run(target: Target, folder: &Path, name: &str, live: &Live) -> Result<PathBuf> {
    let _media = Media::start()?;
    let mut source = Source::open(target, true)?;
    let timeout = Instant::now() + Duration::from_secs(5);
    while !source.read()? {
        ensure!(
            Instant::now() < timeout && !live.stop.load(Ordering::Relaxed),
            "No frames arrived. Check the window is visible."
        );
        std::thread::sleep(Duration::from_millis(8));
    }
    let mut ears = Ears::open(&live.sound, &live.mic);
    std::fs::create_dir_all(folder)?;
    let path = files::free_name(folder, name, "mp4")?;
    let mut movie = Movie::create(&path, source.size)?;
    let mut animation = target.gif.then(Gif::new).transpose()?;
    let (mut at, mut next_gif) = (0, 0);
    ears.begin();
    let mut start = Instant::now();
    let frame = 10_000_000 / i64::from(FPS);
    let result = (|| -> Result<()> {
        loop {
            if let Some(gif) = &animation
                && at >= next_gif
                && next_gif < 150_000_000
            {
                gif.frame(&source.pixels, source.size)?;
                next_gif += 1_000_000;
            }
            movie.video(&source.pixels, at, frame)?;
            let next = (at + frame).max((start.elapsed().as_nanos() / 100) as i64);
            let until = start + Duration::from_nanos(next as u64 * 100);
            std::thread::sleep(until.saturating_duration_since(Instant::now()));
            at = next;
            ears.listen();
            let last = live.stop.load(Ordering::Relaxed);
            ears.write(&movie, at, last)?;
            if last {
                break;
            }
            if live.paused.load(Ordering::Relaxed) {
                let since = Instant::now();
                ears.pause(&movie, at)?;
                while live.paused.load(Ordering::Relaxed) && !live.stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(50));
                    ears.ignore();
                    // The newest picture is the one it goes on with, also when nothing moves then.
                    source.read()?;
                }
                let away = since.elapsed();
                start += away;
                ears.resume(away);
            }
            source.read()?;
        }
        Ok(())
    })();
    drop(ears);
    drop(source);
    movie.finish()?;
    result?;
    if let Some(gif) = animation.take() {
        gif.finish(&files::free_name(folder, name, "gif")?)
            .context("MP4 saved. GIF export failed.")?;
    }
    Ok(path)
}

#[test]
fn a_pause_is_not_part_of_the_length() {
    let mut pill = Pill::new(RecordingConfig::default());
    let now = Instant::now();
    let start = now - Duration::from_secs(10);
    pill.pause();
    assert!(pill.live.paused.load(Ordering::Relaxed));
    pill.held = Some(now - Duration::from_secs(4));
    assert_eq!(pill.length(start).as_secs(), 6);
    pill.pause();
    assert!(!pill.live.paused.load(Ordering::Relaxed));
    assert_eq!(pill.length(start).as_secs(), 6);
}

/// Shows a window of its own without taking the focus, and records that and nothing else. The
/// window turns black as a very quiet tone starts, and one of its four seconds is paused: `GLAZE_KEEP_RECORDING` names a folder to
/// leave the movie in, to look at the two side by side.
#[test]
#[ignore = "live desktop: opens a small window for four seconds, with a tone"]
fn records_a_window_of_its_own() -> Result<()> {
    use windows::Win32::{
        Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT},
        UI::WindowsAndMessaging::*,
    };
    use windows::core::{HSTRING, PCWSTR, w};
    const SS_BLACKRECT: u32 = 4;
    const SS_WHITERECT: u32 = 6;
    let rate = crate::encode::RATE;
    let mut tone = vec![];
    for part in [&b"RIFF"[..], &(36 + rate * 2).to_le_bytes(), b"WAVEfmt ", &16u32.to_le_bytes(), &1u16.to_le_bytes(),
        &1u16.to_le_bytes(), &rate.to_le_bytes(), &(rate * 2).to_le_bytes(), &2u16.to_le_bytes(), &16u16.to_le_bytes(),
        b"data", &(rate * 2).to_le_bytes()]
    {
        tone.extend(part);
    }
    tone.extend((0..rate).flat_map(|i| ((((i * 5000 % rate) as f32 / rate as f32 * std::f32::consts::TAU).sin() * 90.) as i16).to_le_bytes()));
    // SAFETY: a window of a built-in class, owned, pumped and destroyed by this thread.
    let hwnd = unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("Glaze recording test"),
            WS_OVERLAPPEDWINDOW | WINDOW_STYLE(SS_WHITERECT),
            80,
            80,
            481,
            321,
            None,
            None,
            None,
            None,
        )?;
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        hwnd
    };
    let dir = std::env::temp_dir().join(format!("glaze-recording-{}", std::process::id()));
    let live = Live {
        sound: Heard::new(true),
        ..Live::default()
    };
    let target = Target {
        at: (0, 0),
        area: Rect::new(0., 0., 1., 1.),
        window: Some(hwnd.0 as isize),
        pointer: false,
        gif: true,
    };
    let result = std::thread::scope(|threads| {
        let recording = threads.spawn(|| run(target, &dir, "Own window", &live));
        let opened = Instant::now();
        let (mut start, mut black, mut loudest) = (None, false, 0);
        while !recording.is_finished() {
            // Opening the device and the encoder is not part of the recording.
            if start.is_none() && std::fs::read_dir(&dir).is_ok_and(|mut files| files.next().is_some()) {
                start = Some(Instant::now());
            }
            let gone = start.unwrap_or(opened).elapsed().as_secs_f32();
            live.paused.store((2.0..3.0).contains(&gone), Ordering::Relaxed);
            live.stop.store(gone > 4.0, Ordering::Relaxed);
            loudest = loudest.max(live.sound.level());
            let mut msg = MSG::default();
            // SAFETY: pumps this thread's own messages, and changes what the window shows.
            unsafe {
                if !black && start.is_some_and(|start| start.elapsed() > Duration::from_secs(1)) {
                    black = true;
                    SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_OVERLAPPEDWINDOW | WS_VISIBLE).0 as isize | SS_BLACKRECT as isize);
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(hwnd), None, true);
                    let _ = PlaySoundW(PCWSTR(tone.as_ptr().cast()), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
                }
                let _ = SetWindowTextW(hwnd, &HSTRING::from(format!("{:?}", opened.elapsed())));
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        println!("loudest {loudest}, {:?}", live.sound.trouble());
        recording.join().expect("recording thread")
    });
    // SAFETY: destroyed on the thread that made it.
    unsafe { DestroyWindow(hwnd)? };
    let path = result?;
    let frames = glaze_app::picture::steps(&path.with_extension("gif"), 32 * 1024 * 1024)?;
    let movie = std::fs::read(&path)?;
    let header = movie.windows(4).position(|b| b == b"mvhd").context("no movie header")?;
    let number = |at: usize| u32::from_be_bytes(movie[header + at..header + at + 4].try_into().unwrap());
    let seconds = number(20) as f32 / number(16) as f32;
    println!("{} bytes, {seconds:.2} s of video, {} frames of GIF", movie.len(), frames.len());
    assert!((seconds - 3.0).abs() < 0.6, "what was paused is left out");
    assert!((frames.len() as f32 - seconds * 10.0).abs() < 2.5, "ten GIF frames a second");
    assert!(movie.windows(4).any(|b| b == b"avc1"));
    assert!(movie.windows(4).any(|b| b == b"mp4a"));
    if let Some(folder) = std::env::var_os("GLAZE_KEEP_RECORDING") {
        std::fs::copy(&path, Path::new(&folder).join("recording.mp4"))?;
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
