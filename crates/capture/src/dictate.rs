//! Writes what is said into whichever program has the keyboard (docs/dictation.md).
//! `glaze-capture --dictate` listens at once; the shell starts it with Ctrl and the Windows key and
//! tells it what becomes of them through events ([`glaze_desktop::typing::Listening`]). Without
//! those keys held it ends by itself once nobody speaks. Nothing said is kept or sent anywhere, and
//! the process is gone once the words are written. `--write-down <file>` shows the same pill while a
//! sound or video file is written down beside it.
use std::{
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering::Relaxed},
        mpsc::Receiver,
    },
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};
use glaze_app::{
    Handle, Model, Overlay, Place, Window,
    glaze_ui::{
        ShadowLevel, TextRole,
        el::{self, Align, El, Justify, col, row, text, token},
        icons::Icon,
        next_event,
        platform::windows::host as system,
        screen_at,
    },
    kit::{Button, ButtonKind},
    parts,
};
use glaze_config::{Config, DictationConfig};
use glaze_desktop::typing::{self, Listening, Told};
use windows::Win32::{
    Foundation::RECT,
    System::Com::{COINIT_MULTITHREADED, CoInitializeEx},
    UI::{
        Input::KeyboardAndMouse::{MOD_NOREPEAT, RegisterHotKey, VK_ESCAPE},
        WindowsAndMessaging::{GetForegroundWindow, GetMessageW, GetWindowRect, MSG, WM_HOTKEY},
    },
};

use crate::{sound, speech, transcript};

/// Steps of the picture of the voice, and how long each is.
const STEPS: usize = 26;
const STEP: Duration = Duration::from_millis(60);
/// A note stays this long.
const NOTE: Duration = Duration::from_secs(5);
/// Longer than this is not one thought any more, but a forgotten microphone.
const LONGEST: Duration = Duration::from_secs(15 * 60);
/// Who has said nothing yet may still be thinking.
const BEFORE: Duration = Duration::from_secs(10);
/// The keys were for something else, or touched by accident.
const BRIEF: Duration = Duration::from_millis(1500);
/// The last word is still on its way when the key is pressed: the microphone goes on for this long.
const LAST: Duration = Duration::from_millis(120);
/// A pause as long as this is part of speaking.
const BREATH: Duration = Duration::from_secs(1);

/// What the microphone's thread, the engine's and the picture share.
#[derive(Default)]
struct Voice {
    /// [`speech::RATE`], one channel.
    heard: Mutex<Vec<f32>>,
    level: AtomicU8,
    /// Milliseconds since the last word, or since the start.
    quiet: AtomicU32,
    /// Somebody has spoken.
    spoke: AtomicBool,
    /// Nothing more is said.
    over: AtomicBool,
    /// All of it was searched for a voice, after that.
    searched: AtomicBool,
}

enum Reply {
    Key(Told),
    Finish,
    Cancel,
    /// Why nothing is heard.
    Deaf(&'static str),
    /// What was said so far, for the picture.
    SoFar(String),
    /// What the listening with this number has heard.
    Written(u32, Result<String>),
    /// Bytes of the download that are there.
    Got(u64),
    Ready(Result<()>),
    /// Seconds of the file that are written, of how many.
    Heard(u32, u32),
    /// Where the text of the file is.
    Saved(Result<PathBuf>),
}

#[derive(Debug, Clone, PartialEq)]
enum Stage {
    /// The speech files aren't on this PC yet: how many bytes they are.
    Offer(u64),
    Getting { got: u64, of: u64 },
    Listening,
    Writing,
    /// A file: seconds that are done, of how many.
    Hearing { done: u32, of: u32 },
    /// What there is to say, and whether something went wrong.
    Note(String, bool),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Act {
    Get,
    Finish,
    Close,
}

pub struct Pill {
    window: Window,
    stage: Stage,
    levels: [u8; STEPS],
    /// How much of the pause that ends it is left, from 1 to 0.
    left: f32,
    so_far: String,
    act: Option<Act>,
}

impl Pill {
    /// The window, with room for the shadow.
    pub const SIZE: (f32, f32) = (420., 236.);
    const ROOM: f32 = 24.;

    fn new(stage: Stage) -> Self {
        Self { window: Window::default(), stage, levels: [0; STEPS], left: 1., so_far: String::new(), act: None }
    }

    /// One for the headless pictures.
    pub fn fixture(name: &str) -> Self {
        let mut pill = Self::new(match name {
            "offer" => Stage::Offer(354_824_765),
            "getting" => Stage::Getting { got: 120_000_000, of: 354_824_765 },
            "writing" => Stage::Writing,
            "file" => Stage::Hearing { done: 247, of: 1480 },
            "note" => Stage::Note("Copied. Press Ctrl+V to paste it.".into(), false),
            _ => Stage::Listening,
        });
        pill.levels = std::array::from_fn(|i| ((i * 37 + i * i * 11) % 90) as u8);
        match name {
            "words" => pill.so_far = "so we could meet on Thursday, and bring the plans for the second floor".into(),
            "arabic" => pill.so_far = "طيب خلينا نلتقي يوم الخميس ونراجع الـ dashboard قبل ما نرسل التقرير".into(),
            "pause" => pill.left = 0.4,
            _ => {}
        }
        pill
    }

    /// The voice as it comes in, the newest at the right.
    fn wave(&self) -> El<Self> {
        let levels = self.levels;
        el::paint(move |f, r, _| {
            let color = f.theme.color.accent;
            let gap = r.width() / STEPS as f32;
            let wide = gap * 0.5;
            for (i, level) in levels.iter().enumerate() {
                let high = (r.height() * f32::from(*level) / 100.).max(wide);
                let mut bar = r;
                bar.left += gap * i as f32 + (gap - wide) / 2.;
                bar.right = bar.left + wide;
                bar.top = r.center().y - high / 2.;
                bar.bottom = bar.top + high;
                f.fill(bar, wide / 2., color.with_alpha(0.35 + 0.65 * i as f32 / STEPS as f32));
            }
        })
    }

    fn act(act: Act) -> impl Fn(&mut Self) + 'static {
        move |pill| pill.act = Some(act)
    }

    fn body(&self) -> El<Self> {
        let glyph = |icon, color| el::icon(icon).size(18.).color(color);
        let close = |label| parts::tool(Icon::Close, label, Self::act(Act::Close));
        let line = |icon, color| row().w_full().gap(10.).align(Align::Center).child(glyph(icon, color));
        let said = |words: String| text(words).grow(1.).min_w(0.).wrap(2);
        let progress = |icon, what: &str, far: String, part: f64| {
            let part = if part.is_finite() { part as f32 } else { 0. };
            col()
                .w_full()
                .gap(10.)
                .child(
                    line(icon, token::ACCENT)
                        .child(said(what.into()))
                        .child(text(far).font(TextRole::Caption).color(token::SECONDARY))
                        .child(close("Stop")),
                )
                .child(el::paint(move |f, r, _| f.progress(r, part, None)).w_full().h(4.))
        };
        match &self.stage {
            Stage::Listening => {
                let left = self.left;
                let ring = el::paint(move |f, r, _| {
                    if left < 1. {
                        f.ring(r.center(), r.width() / 2. - 1., 2., left, None);
                    }
                });
                let finish = row()
                    .key("finish")
                    .size(28.)
                    .radius(14.)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .fill(token::ACCENT)
                    .label("Write it")
                    .tooltip("Write it")
                    .on_press(Self::act(Act::Finish))
                    .child(el::icon(Icon::Check).size(16.).color(token::ON_ACCENT));
                let finish = el::el()
                    .size(36.)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .child(ring.absolute(0., 0.).size(36.))
                    .child(finish);
                let voice = line(Icon::Mic, token::ACCENT)
                    .child(el::el().grow(1.).h(26.).child(self.wave().w_full().h_full()))
                    .child(close("Forget it (Esc)"))
                    .child(finish);
                // The end of what was said: the beginning was read already.
                let tail = self.so_far.char_indices().rev().nth(46).map_or(self.so_far.as_str(), |(at, _)| {
                    self.so_far[at..].split_once(' ').map_or("", |(_, rest)| rest)
                });
                let words = (!tail.is_empty())
                    .then(|| text(tail.to_owned()).font(TextRole::Caption).color(token::SECONDARY).w_full());
                col().w_full().gap(6.).children(words).child(voice)
            }
            Stage::Writing => line(Icon::Mic, token::ACCENT).child(said("Writing…".into())).child(close("Forget it (Esc)")),
            Stage::Note(note, wrong) => {
                let (icon, color) = if *wrong { (Icon::Warning, token::ACCENT) } else { (Icon::Check, token::ACCENT) };
                line(icon, color).child(said(note.clone())).child(close("Close"))
            }
            Stage::Offer(bytes) => {
                let size = glaze_theme::media::size_label(*bytes);
                col()
                    .w_full()
                    .gap(10.)
                    .child(line(Icon::Mic, token::ACCENT).child(text("Write what you say").font(TextRole::Headline)))
                    .child(
                        text(format!(
                            "Speak, and the words appear where you type. This PC does it alone: nothing you say leaves it. The speech files are a {size} download, once. After that, hold Ctrl and the Windows key to speak."
                        ))
                        .color(token::SECONDARY)
                        .w_full()
                        .wrap(6),
                    )
                    .child(
                        row()
                            .w_full()
                            .gap(8.)
                            .justify(Justify::End)
                            .child(Button::new("Not now").key("no").kind(ButtonKind::Gray).on_press(Self::act(Act::Close)).build())
                            .child(Button::new("Download").key("get").kind(ButtonKind::Filled).on_press(Self::act(Act::Get)).build()),
                    )
            }
            Stage::Getting { got, of } => {
                let size = glaze_theme::media::size_label;
                let far = format!("{} of {}", size(*got), size(*of));
                progress(Icon::Download, "Getting the speech files", far, *got as f64 / *of as f64)
            }
            Stage::Hearing { done, of } => {
                let time = transcript::time;
                let far = if *of == 0 { time(*done) } else { format!("{} of {}", time(*done), time(*of)) };
                progress(Icon::Mic, "Writing down what is said", far, f64::from(*done) / f64::from(*of))
            }
        }
    }
}

impl Model for Pill {
    type Message = ();
    fn window(&mut self) -> &mut Window {
        &mut self.window
    }
    fn message(&mut self, _: ()) {}
    fn view(&self) -> El<Self> {
        let card = matches!(self.stage, Stage::Offer(_) | Stage::Getting { .. } | Stage::Hearing { .. });
        let pill = el::el()
            .w(if card { 360. } else { 300. })
            .pad_x(if card { 16. } else { 14. })
            .pad_y(if card { 16. } else { 11. })
            .radius(if card { 18. } else { 26. })
            .fill(el::Paint::Theme(|t| t.color.elevated.with_alpha(1.)))
            .shadow_level(ShadowLevel::Popover)
            .child(self.body());
        // It grows upwards from its place above the dock.
        col().w_full().h_full().pad_y(Self::ROOM).align(Align::Center).justify(Justify::End).child(pill)
    }
}

pub fn main() -> ExitCode {
    // Another one listens already: that one is to write.
    let Some(ours) = Listening::begin() else {
        typing::tell_listener(Told::Again);
        return ExitCode::SUCCESS;
    };
    glaze_app::overlays(glaze_app::Process::Capture, |handle, inbox| {
        ours.on_keys({
            let handle = handle.clone();
            move |told| handle.send(Reply::Key(told))
        });
        run(handle, &inbox, None)
    })
}

/// `--write-down <file>`.
pub fn write_down(file: PathBuf) -> ExitCode {
    glaze_app::overlays(glaze_app::Process::Capture, |handle, inbox| run(handle, &inbox, Some(file)))
}

/// At the bottom of the display with the window in front.
fn place() -> Place {
    // SAFETY: read-only queries of a window that may be gone.
    let at = unsafe {
        let mut frame = RECT::default();
        let _ = GetWindowRect(GetForegroundWindow(), &mut frame);
        ((frame.left + frame.right) / 2, (frame.top + frame.bottom) / 2)
    };
    let screen = screen_at(at.0, at.1);
    let scale = screen.dpi as f32 / 96.;
    let (left, _, right, bottom) = screen.work;
    let size = ((Pill::SIZE.0 * scale) as u32, (Pill::SIZE.1 * scale) as u32);
    Place { at: ((left + right - size.0 as i32) / 2, bottom - size.1 as i32), size, scale }
}

/// Listens to the person, or to `file`.
fn run(handle: Handle<Reply>, inbox: &Receiver<Reply>, file: Option<PathBuf>) -> Result<()> {
    let config = Config::load().map(|c| c.dictation).unwrap_or_default();
    let mut voice = Arc::new(Voice::default());
    let mut turn = 0;
    let pause = (config.pause > 0).then(|| Duration::from_secs(config.pause.into()));
    let cancelled = Arc::new(AtomicBool::new(false));
    let read = |file: &Path| {
        let (file, config, cancelled) = (file.to_owned(), config.clone(), cancelled.clone());
        handle.spawn("transcript", move |h| h.send(Reply::Saved(text_of(&file, &config, &cancelled, h))));
        Stage::Hearing { done: 0, of: 0 }
    };
    let mut stage = match &file {
        _ if !config.model().is_here() => Stage::Offer(config.model().missing()),
        Some(file) => read(file),
        None => {
            voice = listen(&handle, turn, &config);
            Stage::Listening
        }
    };
    if file.is_none() {
        handle.spawn("escape", |h| on_escape(h));
        if config.model().is_here() {
            let helped = config.clone();
            handle.spawn("helpers", move |_| {
                if let Err(error) = speech::get_helpers(&helped) {
                    log::info!("dictation: what helps it: {error:#}");
                }
            });
        }
    }
    let (mut stopped, mut brief) = (false, false);
    let mut since = Instant::now();
    let mut pill = Overlay::new("Dictation", false, Pill::new(stage.clone()), place())?;
    glaze_telemetry::used(glaze_telemetry::Feature::Capture);
    while !stopped {
        while let Some((id, event)) = next_event() {
            if id == pill.id() {
                pill.handle(&event);
            }
        }
        let before = stage.clone();
        let mut replies: Vec<Reply> = std::iter::from_fn(|| inbox.try_recv().ok()).collect();
        match pill.touch(|p| p.act.take()) {
            Some(Act::Finish) => replies.push(Reply::Finish),
            Some(Act::Close) => replies.push(Reply::Cancel),
            Some(Act::Get) => {
                stage = Stage::Getting { got: 0, of: config.model().missing() };
                let (model, cancelled) = (config.model(), cancelled.clone());
                handle.spawn("speech-files", move |h| {
                    let mut told = Instant::now();
                    let done = speech::get(model, &mut |got| {
                        if told.elapsed() > Duration::from_millis(200) {
                            told = Instant::now();
                            h.send(Reply::Got(got));
                        }
                        !cancelled.load(Relaxed)
                    });
                    h.send(Reply::Ready(done));
                });
            }
            None => {}
        }
        for reply in replies {
            match (reply, &mut stage) {
                (Reply::Cancel, _) => stopped = true,
                (Reply::Finish | Reply::Key(Told::Again | Told::Up), Stage::Listening) => {
                    voice.over.store(true, Relaxed);
                    brief = since.elapsed() < BRIEF;
                    stage = Stage::Writing;
                }
                (Reply::Key(Told::Forget), Stage::Listening) if since.elapsed() < BRIEF => stopped = true,
                (Reply::Key(Told::Again), Stage::Note(..)) if file.is_none() && config.model().is_here() => {
                    turn += 1;
                    voice = listen(&handle, turn, &config);
                    pill.update(|p| (p.so_far, p.levels, p.left) = (String::new(), [0; STEPS], 1.));
                    stage = Stage::Listening;
                }
                (Reply::Deaf(why), Stage::Listening) => {
                    voice.over.store(true, Relaxed);
                    stage = Stage::Note(why.into(), true);
                }
                (Reply::SoFar(words), _) => pill.update(|p| p.so_far = words),
                (Reply::Got(got), Stage::Getting { got: shown, .. }) => *shown = got,
                (Reply::Ready(done), Stage::Getting { .. }) => {
                    stage = match (done.and_then(|()| if file.is_some() { Ok(()) } else { switch_on() }), &file) {
                        (Ok(()), Some(file)) => read(file),
                        (Ok(()), None) => Stage::Note("Ready. Hold Ctrl and the Windows key while you speak.".into(), false),
                        (Err(error), _) => Stage::Note(format!("{error}. Try again later."), true),
                    };
                }
                (Reply::Heard(done, of), Stage::Hearing { .. }) => stage = Stage::Hearing { done, of },
                (Reply::Saved(Ok(_)), _) => stopped = true,
                (Reply::Saved(Err(error)), Stage::Hearing { .. }) => stage = Stage::Note(error.to_string(), true),
                (Reply::Written(of, done), Stage::Writing | Stage::Listening) if of == turn => match done {
                    // Let go as soon as they were held: it was nothing.
                    Ok(words) if words.is_empty() && brief => stopped = true,
                    Ok(words) if words.is_empty() => stage = Stage::Note("Nothing was heard".into(), true),
                    Ok(words) => {
                        pill.visible(false);
                        // A space after it, so the next one goes on from here.
                        let space = if words.ends_with('\n') { "" } else { " " };
                        if typing::insert(&format!("{words}{space}"), 0, 0) {
                            stopped = true;
                        } else {
                            pill.visible(true);
                            stage = match glaze_app::picture::copy_text(pill.hwnd(), &words) {
                                Ok(()) => Stage::Note("This window takes no typing. The words are copied: Ctrl+V.".into(), false),
                                Err(error) => Stage::Note(error.to_string(), true),
                            };
                        }
                    }
                    Err(error) => {
                        log::warn!("dictation: {error:#}");
                        stage = Stage::Note("Speech can’t be written on this PC. See Glaze’s log.".into(), true);
                    }
                },
                _ => {}
            }
        }
        let now = Instant::now();
        if stage != before {
            since = now;
            pill.update(|p| p.stage = stage.clone());
        }
        let mut wake = pill.frame()?;
        let next = match &stage {
            Stage::Listening => {
                let left = match pause {
                    _ if typing::talk_keys_held() => 1.,
                    None => 1.,
                    Some(pause) => {
                        let pause = if voice.spoke.load(Relaxed) { pause } else { pause.max(BEFORE) };
                        let quiet = Duration::from_millis(voice.quiet.load(Relaxed).into());
                        // The first second is a breath, and not shown.
                        1. - quiet.saturating_sub(BREATH).as_secs_f32() / pause.saturating_sub(BREATH).as_secs_f32().max(0.1)
                    }
                };
                if since.elapsed() > LONGEST || left <= 0. {
                    handle.send(Reply::Finish);
                }
                let level = voice.level.load(Relaxed);
                pill.update(|p| {
                    p.left = left.clamp(0., 1.);
                    p.levels.rotate_left(1);
                    p.levels[STEPS - 1] = level;
                });
                Some(now + STEP)
            }
            Stage::Note(..) if since.elapsed() >= NOTE => {
                stopped = true;
                None
            }
            Stage::Note(..) => Some(since + NOTE),
            _ => None,
        };
        if let Some(next) = next {
            wake = Some(wake.map_or(next, |at| at.min(next)));
        }
        if !stopped {
            system::wake_at(wake);
            system::wait();
        }
    }
    voice.over.store(true, Relaxed);
    cancelled.store(true, Relaxed);
    Ok(())
}

/// Writes `file` down beside it and opens the text.
fn text_of(file: &Path, config: &DictationConfig, cancelled: &AtomicBool, tell: &Handle<Reply>) -> Result<PathBuf> {
    let parts = transcript::write_down(file, config, &mut |done, of| {
        tell.send(Reply::Heard(done, of));
        !cancelled.load(Relaxed)
    })?;
    ensure!(!parts.is_empty(), "Nobody speaks in this file");
    let saved = transcript::save(file, &parts)?;
    let text = saved.to_string_lossy();
    if !glaze_bars::system::open_file_and_wait(&text) {
        glaze_desktop::opening::open("open", &text, None, None)?;
    }
    Ok(saved)
}

/// Ctrl and the Windows key listen from here on: the person has just asked for it.
fn switch_on() -> Result<()> {
    let mut config = Config::load()?;
    config.dictation.shortcut = true;
    config.save()
}

/// Escape ends it all.
fn on_escape(tell: &Handle<Reply>) {
    // SAFETY: a hot key of this thread, whose messages come to it; it goes with the thread.
    unsafe {
        if RegisterHotKey(None, 1, MOD_NOREPEAT, VK_ESCAPE.0.into()).is_err() {
            return;
        }
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            if message.message == WM_HOTKEY {
                tell.send(Reply::Cancel);
            }
        }
    }
}

/// Starts the microphone, the search for a voice, and the engine.
fn listen(handle: &Handle<Reply>, turn: u32, config: &DictationConfig) -> Arc<Voice> {
    let voice = Arc::new(Voice::default());
    let to = voice.clone();
    handle.spawn("microphone", move |h| {
        if let Err(why) = hear(&to) {
            h.send(Reply::Deaf(why));
        }
    });
    let to = voice.clone();
    handle.spawn("voice", move |_| search(&to));
    let (from, config) = (voice.clone(), config.clone());
    handle.spawn("speech", move |h| h.send(Reply::Written(turn, write(&from, &config, h))));
    voice
}

/// Keeps up with where somebody speaks in `voice` until it is over.
fn search(voice: &Voice) {
    /// Shorter than this is a click or a cough: three frames.
    const LEAST: usize = 3;
    let mut ear = speech::Ear::open().ok();
    let (mut done, mut run, mut last, mut loud) = (0, 0, 0, 0_f32);
    loop {
        let over = voice.over.load(Relaxed);
        if over {
            std::thread::sleep(LAST + Duration::from_millis(30));
        }
        let new = {
            let heard = voice.heard.lock().unwrap_or_else(PoisonError::into_inner);
            heard[done..done + (heard.len() - done) / speech::Ear::FRAME * speech::Ear::FRAME].to_vec()
        };
        let speaks: Vec<bool> = match ear.as_mut().map(|ear| ear.hear(&new).map(<[f32]>::to_vec)) {
            Some(Ok(sure)) => sure.into_iter().map(|sure| sure >= 0.5).collect(),
            failed => {
                // Without the ear, whatever is loud beside the rest.
                if failed.is_some() {
                    ear = None;
                }
                let frames = new.as_chunks::<{ speech::Ear::FRAME }>().0;
                frames
                    .iter()
                    .map(|frame| {
                        let level = loudness(frame);
                        loud = loud.max(level);
                        level > (loud * 0.08).max(QUIET)
                    })
                    .collect()
            }
        };
        for speaks in speaks {
            done += speech::Ear::FRAME;
            run = if speaks { run + 1 } else { 0 };
            if run >= LEAST {
                last = done;
                voice.spoke.store(true, Relaxed);
            }
        }
        voice.quiet.store(((done - last) * 1000 / speech::RATE as usize) as u32, Relaxed);
        if over {
            voice.searched.store(true, Relaxed);
            return;
        }
        std::thread::sleep(Duration::from_millis(60));
    }
}

/// Fills `voice` until it is over.
fn hear(voice: &Voice) -> Result<(), &'static str> {
    // SAFETY: this thread's own; it ends with the process.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let mut input = sound::Microphone::open(speech::RATE)?;
    let mut last = false;
    loop {
        let mut heard = voice.heard.lock().unwrap_or_else(PoisonError::into_inner);
        let level = input.read(&mut heard)?;
        drop(heard);
        voice.level.store(level.max(voice.level.load(Relaxed).saturating_sub(12)), Relaxed);
        if last {
            return Ok(());
        }
        last = voice.over.load(Relaxed);
        std::thread::sleep(if last { LAST } else { Duration::from_millis(20) });
    }
}

/// Writes down what is heard: all but the last sentence while it is still spoken, so that little is
/// left to do once it is over.
fn write(voice: &Voice, config: &DictationConfig, tell: &Handle<Reply>) -> Result<String> {
    let mut engine = speech::Engine::open(config.model())?;
    let (mut done, mut words, mut finish) = (0, String::new(), None);
    loop {
        let over = voice.over.load(Relaxed);
        if over {
            finish = Some(speech::Finish::open(config));
            std::thread::sleep(LAST + Duration::from_millis(30));
            // The search for a voice opens its own model first, which can take a moment.
            let since = Instant::now();
            while !voice.searched.load(Relaxed) && since.elapsed() < Duration::from_secs(1) {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        let piece = {
            let heard = voice.heard.lock().unwrap_or_else(PoisonError::into_inner);
            let rest = &heard[done..];
            let end = if over { Some(rest.len()) } else { cut(rest) };
            end.map(|end| rest[..end].to_vec())
        };
        if let Some(piece) = piece {
            done += piece.len();
            // The models hear words in mere noise.
            if loudest(&piece) > QUIET && voice.spoke.load(Relaxed) {
                let said = engine.write(&piece, config)?;
                if !said.is_empty() {
                    if !words.is_empty() {
                        words.push(' ');
                    }
                    words.push_str(&said);
                    tell.send(Reply::SoFar(words.clone()));
                }
            }
        }
        if let Some(finish) = finish.take() {
            return Ok(finish.write(&words, config));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// How loud a stretch of 20 ms is.
const STRETCH: usize = speech::RATE as usize / 50;
/// Nobody speaks this quietly into a microphone.
pub const QUIET: f32 = 0.004;

fn loudness(sound: &[f32]) -> f32 {
    (sound.iter().map(|s| s * s).sum::<f32>() / sound.len().max(1) as f32).sqrt()
}

pub fn loudest(sound: &[f32]) -> f32 {
    sound.chunks(STRETCH).map(loudness).fold(0., f32::max)
}

/// Where to end a piece that begins with `sound`: at a pause, or at the quietest place of someone who
/// makes none for half a minute. `None` until there is one.
pub fn cut(sound: &[f32]) -> Option<usize> {
    const LEAST: usize = 10 * 50;
    const MOST: usize = 30 * 50;
    pause(sound).or_else(|| {
        let loud: Vec<f32> = sound.as_chunks::<STRETCH>().0.iter().take(MOST).map(|s| loudness(s)).collect();
        let quietest = |at: &usize| loud[at - 3..at + 3].iter().sum::<f32>();
        (loud.len() == MOST)
            .then(|| (LEAST..MOST - 3).min_by(|a, b| quietest(a).total_cmp(&quietest(b))).unwrap_or(MOST) * STRETCH)
    })
}

/// Where a sentence may have ended in `sound`: the middle of the longest pause of half a second or
/// more, once there are ten seconds before it. Shorter pieces are understood less well.
fn pause(sound: &[f32]) -> Option<usize> {
    const LEAST: usize = 10 * 50;
    const PAUSE: usize = 25;
    if sound.len() < (LEAST + PAUSE) * STRETCH {
        return None;
    }
    let loud: Vec<f32> = sound.as_chunks::<STRETCH>().0.iter().map(|s| loudness(s)).collect();
    let quiet = (loud.iter().copied().fold(0., f32::max) * 0.08).max(QUIET);
    let (mut run, mut longest, mut found) = (0, PAUSE, None);
    for (i, level) in loud.iter().enumerate() {
        run = if *level < quiet { run + 1 } else { 0 };
        if run >= longest && i >= LEAST {
            longest = run;
            found = Some((i + 1 - run / 2) * STRETCH);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tones and pauses, in seconds.
    fn sound(parts: &[(f32, f32)]) -> Vec<f32> {
        let samples = |seconds: f32| (seconds * speech::RATE as f32) as usize;
        parts
            .iter()
            .flat_map(|&(seconds, loud)| (0..samples(seconds)).map(move |i| (i as f32 * 0.2).sin() * loud))
            .collect()
    }

    #[test]
    fn a_long_thought_is_cut_in_its_longest_pause() {
        let second = speech::RATE as usize;
        assert_eq!(pause(&sound(&[(4., 0.3), (1., 0.001), (4., 0.3)])), None, "too short to cut");
        assert_eq!(pause(&sound(&[(30., 0.3)])), None, "no pause");
        assert_eq!(pause(&sound(&[(12., 0.3), (0.2, 0.001), (5., 0.3)])), None, "a breath");
        let cut = pause(&sound(&[(12., 0.3), (1., 0.001), (5., 0.3)])).unwrap();
        assert!((12 * second..13 * second).contains(&cut), "{cut}");
        let cut = pause(&sound(&[(12., 0.3), (1.2, 0.001), (8., 0.3), (0.6, 0.001), (3., 0.3)])).unwrap();
        assert!((12 * second..14 * second).contains(&cut), "{cut}");
        // A noisy room is quiet beside the voice.
        let cut = pause(&sound(&[(6., 0.3), (1., 0.01), (6., 0.3), (1., 0.01), (2., 0.3)])).unwrap();
        assert!((13 * second..14 * second).contains(&cut), "{cut}");
    }

    #[test]
    fn someone_who_never_pauses_is_cut_where_they_are_quietest() {
        let second = speech::RATE as usize;
        assert_eq!(cut(&sound(&[(29., 0.3)])), None, "a pause may still come");
        let cut = cut(&sound(&[(5., 0.3), (0.2, 0.05), (15., 0.3), (0.2, 0.1), (12., 0.3)])).unwrap();
        assert!((20 * second..21 * second).contains(&cut), "{cut}");
    }

    #[test]
    fn silence_is_not_speech() {
        assert!(loudest(&sound(&[(1., 0.002)])) < QUIET);
        assert!(loudest(&sound(&[(1., 0.002), (0.1, 0.05), (1., 0.)])) > QUIET);
    }
}
