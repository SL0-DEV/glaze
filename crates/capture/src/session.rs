//! One capture from start to finish: freeze, pick, keep, and the card that says so.
use crate::{
    board::{BoardAction, BoardHost},
    capture_ext::{CaptureExtAction, CaptureExtHost},
    card::{self, Act, Card, Countdown},
    frame::Frame,
    live::Piece,
    picker::{Choice, Mode, Picker, Session},
    pin::{Action, Floating},
    record::{self, Pill, Target},
    screen::{self, Display},
    scroll::{self, Strip},
};
use anyhow::{Context, Result};
use glaze_app::{
    Handle, Overlay, Place, files,
    glaze_ui::{Event, Image, instance::Instance, next_event, platform::windows::host as system, screen_at},
    ocr::{Reading, Word},
    picture::{self, Format},
    when,
};
use glaze_config::{CaptureConfig, Config, RecordingConfig};
use std::{
    cell::RefCell,
    ffi::OsString,
    io::Write,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    rc::Rc,
    sync::{Arc, mpsc::Receiver},
    time::{Duration, Instant, SystemTime},
};
use windows::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Dwm::DwmFlush,
    UI::Shell::{FOLDERID_Pictures, FOLDERID_Screenshots},
};

/// How often the stop control looks at what is heard.
const METER: Duration = Duration::from_millis(80);

/// What `area` of `display` shows of a window: the `clicked` one, or the front one in the middle.
fn piece(display: &Display, area: glaze_app::glaze_ui::Rect, clicked: Option<isize>) -> Option<Piece> {
    let window = match clicked {
        Some(window) => window,
        None if area == display.whole() => return None,
        None => display.windows.iter().find(|(r, _)| r.contains(area.center()))?.1,
    };
    let (x, y) = display.at;
    Piece::of(window, RECT {
        left: x + area.left as i32,
        top: y + area.top as i32,
        right: x + area.right as i32,
        bottom: y + area.bottom as i32,
    })
}

/// What a worker made of a capture.
pub struct Kept {
    /// Which capture, counted from the start: a slow one must not speak on the next one's card.
    taken: usize,
    copied: Option<Result<()>>,
    saved: Option<Result<PathBuf>>,
}

enum Stage {
    Waiting(Overlay<Countdown>, Instant),
    Scrolling(Overlay<Strip>, (i32, i32)),
    Recording(Overlay<Pill>, Instant, Option<Target>, Option<Frame>),
    Picking(Vec<Overlay<Picker>>, Rc<RefCell<Session>>, Vec<Rc<Display>>),
    Board(Box<BoardHost>),
    CaptureExt(CaptureExtHost),
    Over,
}

struct Shot {
    card: Overlay<Card>,
    image: Arc<Image>,
    /// What of which window it is of.
    piece: Option<Piece>,
    taken: usize,
    base: Place,
    busy: usize,
}

enum Reply {
    Progress(scroll::Progress),
    Scrolled(Result<scroll::Finished>),
    Recorded(Result<PathBuf>),
    PinFile(Result<Image>),
    Codes(usize, Vec<String>),
    Text(usize, Result<Vec<Word>>),
    /// The words on a display that was frozen: which time, and which display.
    Words(usize, usize, Vec<Word>),
    /// Glaze's own reader is being fetched, with how much of it is here: `Session::getting`.
    Getting(usize, Option<u8>),
    Pinned(usize, Result<String>),
    Saved(Kept, bool),
    Action(usize, Result<Option<String>>),
    BoardExported(Result<Option<String>>),
}

struct Capture {
    pins: Vec<Floating>,
    cards: Vec<Shot>,
    handle: Handle<Reply>,
    config: CaptureConfig,
    with_pointer: bool,
    mode: Mode,
    /// Screens frozen so far, and the words just chosen on one.
    picks: usize,
    /// The words on the frozen screen have been asked for.
    reading: bool,
    words: Vec<Word>,
    /// What of which window was just chosen.
    piece: Option<Piece>,
    color: bool,
    /// The window that asked for a color (`--answer`): it gets it, instead of the clipboard.
    answer: Option<isize>,
    last: Option<[i32; 6]>,
    stage: Stage,
    /// Captures taken, and those a worker is still keeping: the process outlives its card by them.
    taken: usize,
    keeping: usize,
    board_exporting: bool,
}

pub fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    glaze_app::overlays(glaze_app::Process::Capture, |handle, inbox| {
        // A second Print Screen while one is under way goes to the first.
        if args.iter().any(|s| s == "--history") {
            return history();
        }
        let Some(instance) = Instance::claim("glaze-capture", args.clone())? else {
            return Ok(());
        };
        run(handle, &inbox, instance, &args)
    })
}

fn run(handle: Handle<Reply>, inbox: &Receiver<Reply>, mut instance: Instance, args: &[OsString]) -> Result<()> {
    let config = Config::load().map(|c| c.capture).unwrap_or_default();
    let last = glaze_config::dir()
        .ok()
        .and_then(|dir| std::fs::read_to_string(dir.join("capture-area")).ok())
        .and_then(|s| {
            s.split_whitespace()
                .map(str::parse)
                .collect::<Result<Vec<i32>, _>>()
                .ok()?
                .try_into()
                .ok()
        });
    let mut capture = Capture {
        last,
        mode: Mode::Picture,
        picks: 0,
        reading: false,
        words: vec![],
        piece: None,
        color: false,
        answer: None,
        pins: vec![],
        cards: vec![],
        handle,
        with_pointer: config.cursor,
        config,
        stage: Stage::Over,
        taken: 0,
        keeping: 0,
        board_exporting: false,
    };
    capture.start(args)?;
    glaze_telemetry::used(glaze_telemetry::Feature::Capture);
    while !capture.done() {
        while let Some((id, event)) = next_event() {
            capture.input(id, &event);
        }
        while let Ok(kept) = inbox.try_recv() {
            capture.reply(kept);
        }
        while let Some(args) = instance.next_args() {
            if args.iter().any(|a| a == "--clear-board-session") {
                crate::board_store::clear_all();
                if let Stage::Board(board) = &mut capture.stage {
                    board.reset_session();
                }
                continue;
            }
            if args.iter().any(|a| a == "--capture-ext") {
                match &mut capture.stage {
                    Stage::Board(board) => {
                        board.begin_windows_capture_pass();
                    }
                    Stage::CaptureExt(ext) => {
                        ext.refresh();
                    }
                    Stage::Over => {
                        capture.start(&args)?;
                    }
                    _ => {}
                }
                continue;
            }
            if args.iter().any(|a| a == "--board") {
                let toggle = args.iter().any(|a| a == "--toggle");
                if let Stage::Board(board) = &mut capture.stage {
                    if toggle {
                        board.flush_save();
                        capture.stage = Stage::Over;
                    } else {
                        board.visible(true);
                    }
                    continue;
                }
                if !matches!(capture.stage, Stage::Recording(..) | Stage::Scrolling(..)) {
                    capture.start(&args)?;
                }
                continue;
            }
            // Pressed again over the frozen screen: it is frozen already.
            let floats = args.len() == 2 && (args[0] == "--pin" || args[0] == "--live");
            if floats && !matches!(capture.stage, Stage::Over) {
                continue;
            }
            if let Stage::Recording(pill, ..) = &mut capture.stage {
                pill.update(|p| p.live.stop.store(true, std::sync::atomic::Ordering::Relaxed));
            } else if let Stage::Scrolling(strip, _) = &mut capture.stage {
                strip.update(Strip::stop);
            } else if !matches!(capture.stage, Stage::Picking(..)) {
                capture.start(&args)?;
            }
        }
        let was_picking = !matches!(capture.stage, Stage::Over);
        let wake = capture.step()?;
        if was_picking && matches!(capture.stage, Stage::Over) {
            for pin in &capture.pins {
                pin.visible(true);
            }
            for shot in &capture.cards {
                shot.card.visible(true);
            }
        }
        if !capture.done() {
            system::wake_at(wake);
            system::wait();
        }
    }
    Ok(())
}

impl Capture {
    fn done(&self) -> bool {
        matches!(self.stage, Stage::Over)
            && self.keeping == 0
            && !self.board_exporting
            && self.cards.is_empty()
            && self.pins.is_empty()
    }

    fn start(&mut self, args: &[OsString]) -> Result<()> {
        if args.iter().any(|a| a == "--clear-board-session") {
            crate::board_store::clear_all();
            return Ok(());
        }
        if args.iter().any(|a| a == "--capture-ext") {
            self.stage = Stage::CaptureExt(CaptureExtHost::open()?);
            return Ok(());
        }
        if args.iter().any(|a| a == "--board") {
            for pin in &self.pins {
                pin.visible(false);
            }
            for shot in &self.cards {
                shot.card.visible(false);
            }
            self.clear();
            return self.open_board(None);
        }
        if let [flag, path] = args
            && flag == "--pin"
        {
            let path = PathBuf::from(path);
            self.keeping += 1;
            self.handle.spawn("open-pin", move |h| {
                h.send(Reply::PinFile(picture::open(&path).map(|p| p.image)))
            });
            return Ok(());
        }
        if let [flag, window] = args
            && flag == "--live"
        {
            let window = window.to_str().and_then(|w| w.parse().ok()).context("--live takes a window")?;
            return self.float(Some(Piece { window, area: None }));
        }
        // A card still showing isn't part of the next picture.
        for pin in &self.pins {
            pin.visible(false);
        }
        for shot in &self.cards {
            shot.card.visible(false);
        }
        self.clear();
        let after = |flag: &str| args.iter().position(|a| a == flag).map(|i| args.get(i + 1));
        let modes = [("--scroll", Mode::Scroll), ("--live", Mode::Live), ("--record", Mode::Video), ("--text", Mode::Text)];
        self.mode = modes.into_iter().find(|(flag, _)| after(flag).is_some()).map_or(Mode::Picture, |(_, mode)| mode);
        self.color = after("--color").is_some();
        self.answer = after("--answer").and_then(|window| window?.to_str()?.parse().ok());
        if let Some(seconds) = after("--delay") {
            let seconds = seconds
                .and_then(|s| s.to_str()?.parse().ok())
                .context("--delay takes seconds")?;
            return self.wait(seconds);
        }
        if after("--last").is_some() && self.last.is_some() {
            let displays: Vec<_> = screen::freeze(self.with_pointer)?.into_iter().map(Rc::new).collect();
            if self.repeat(&displays)? {
                for pin in &self.pins {
                    pin.visible(true);
                }
                for shot in &self.cards {
                    shot.card.visible(true);
                }
                return Ok(());
            }
        }
        if after("--display").is_some() {
            let displays = screen::freeze(self.with_pointer)?;
            let at = screen::pointer();
            let display = displays.iter().find(|d| d.holds(at)).unwrap_or(&displays[0]);
            self.keep(display.image.clone(), display.at)?;
            for pin in &self.pins {
                pin.visible(true);
            }
            for shot in &self.cards {
                shot.card.visible(true);
            }
            return Ok(());
        }
        self.pick()
    }

    /// Takes our own windows off the screen, and waits until the screen shows that.
    fn clear(&mut self) {
        if !matches!(std::mem::replace(&mut self.stage, Stage::Over), Stage::Over)
            || !self.cards.is_empty()
            || !self.pins.is_empty()
        {
            // SAFETY: waits for the compositor, twice: the frame under way may still have us.
            unsafe {
                let _ = DwmFlush();
                let _ = DwmFlush();
            }
        }
    }

    fn wait(&mut self, seconds: u8) -> Result<()> {
        self.clear();
        let at = screen::pointer();
        let screen = screen_at(at.0, at.1);
        let ((left, top, right, _), scale) = (screen.work, screen.dpi as f32 / 96.0);
        let size = Countdown::SIZE.0 * scale;
        let place = Place {
            at: ((left + right - size as i32) / 2, top + (48.0 * scale) as i32),
            size: (size as u32, size as u32),
            scale,
        };
        let count = Overlay::new("Capture countdown", false, Countdown::new(seconds), place)?;
        self.stage = Stage::Waiting(count, Instant::now() + Duration::from_secs(seconds.into()));
        Ok(())
    }

    fn repeat(&mut self, displays: &[Rc<Display>]) -> Result<bool> {
        let Some([left, top, x, y, w, h]) = self.last else {
            return Ok(false);
        };
        let Some(d) = displays.iter().find(|d| d.at == (left, top)) else {
            return Ok(false);
        };
        if x < 0
            || y < 0
            || w <= 0
            || h <= 0
            || x.saturating_add(w) as u32 > d.image.width
            || y.saturating_add(h) as u32 > d.image.height
        {
            return Ok(false);
        }
        self.keep(
            Arc::new(picture::crop(&d.image, x as u32, y as u32, w as u32, h as u32)),
            d.at,
        )?;
        Ok(true)
    }

    fn pick(&mut self) -> Result<()> {
        let displays: Vec<_> = screen::freeze(self.with_pointer)?.into_iter().map(Rc::new).collect();
        let at = screen::pointer();
        let here = displays.iter().position(|d| d.holds(at)).unwrap_or(0);
        let session = Session {
            mode: self.mode,
            words: vec![None; displays.len()],
            repeat: self.last.is_some(),
            color: self.color,
            here,
            with_pointer: self.with_pointer,
            displays: displays.len(),
            recording: self.config.recording,
            markup: self.config.markup && !self.color,
            ..Default::default()
        };
        let session = Rc::new(RefCell::new(session));
        let panes = displays
            .iter()
            .enumerate()
            .map(|(i, display)| {
                let picker = Picker::new(session.clone(), i, display.clone(), (i == here).then_some(at));
                let place = Place {
                    at: display.at,
                    size: (display.image.width, display.image.height),
                    scale: display.scale,
                };
                Overlay::new("Capture", i == here, picker, place)
            })
            .collect::<Result<Vec<_>>>()?;
        self.stage = Stage::Picking(panes, session, displays);
        self.picks += 1;
        self.reading = false;
        Ok(())
    }

    fn input(&mut self, id: glaze_app::glaze_ui::SurfaceId, event: &Event) {
        match &mut self.stage {
            Stage::Scrolling(strip, _) if strip.id() == id => {
                if matches!(event, Event::Close) {
                    strip.update(Strip::stop);
                } else {
                    strip.handle(event);
                }
            }
            Stage::Recording(pill, ..) if pill.id() == id => pill.handle(event),
            Stage::Waiting(count, _) if count.id() == id => count.handle(event),
            Stage::Picking(_, session, _) if matches!(event, Event::Close) => {
                session.borrow_mut().choice = Some(Choice::Cancel);
            }
            Stage::Picking(panes, session, _) if matches!(event, Event::Key(_) | Event::KeyUp(_)) => {
                let pane = &mut panes[session.borrow().here];
                if matches!(event, Event::KeyUp(32)) {
                    pane.touch(|p| p.space = false);
                }
                pane.handle(event);
            }
            Stage::Picking(panes, _, _) => {
                if let Some(pane) = panes.iter_mut().find(|p| p.id() == id) {
                    pane.handle(event);
                }
            }
            Stage::Board(board) => {
                board.input(id, event);
            }
            Stage::CaptureExt(ext) => {
                ext.input(id, event);
            }
            Stage::Over => {
                for pin in &mut self.pins {
                    pin.input(id, event);
                }
                let Some(shot) = self.cards.iter_mut().find(|shot| shot.card.id() == id) else {
                    return;
                };
                let card = &mut shot.card;
                match event {
                    Event::Move(_) if card.touch(|c| c.hover(true)) => card.update(|_| {}),
                    Event::Leave if card.touch(|c| c.hover(false)) => card.update(|_| {}),
                    _ => {}
                }
                card.handle(event);
            }
            _ => {}
        }
    }

    fn begin_scroll(&mut self, target: Target, window: Option<isize>) -> Result<()> {
        use windows::Win32::UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE};
        self.clear();
        let place = Strip::place(target);
        let mut strip = Overlay::new("Scrolling capture", false, Strip::default(), place)?;
        // SAFETY: only this process's own progress window is excluded.
        if unsafe { SetWindowDisplayAffinity(strip.hwnd(), WDA_EXCLUDEFROMCAPTURE) }.is_err() {
            strip.update(|s| s.error = Some("Windows can’t hide the stop control.".into()));
        } else if let Some(window) = window {
            let stop = strip.touch(|s| s.stop.clone());
            self.handle.spawn("scroll-page", move |h| {
                let result = scroll::run(target, window, &stop, |p| h.send(Reply::Progress(p)));
                h.send(Reply::Scrolled(result.map(|(image, full)| scroll::Finished {
                    preview: small(&image, place.scale),
                    image,
                    full,
                })));
            });
        } else {
            strip.update(|s| s.error = Some("Choose a window or an area inside it.".into()));
        }
        self.stage = Stage::Scrolling(strip, target.at);
        Ok(())
    }

    fn begin_recording(&mut self, target: Target) -> Result<()> {
        use windows::Win32::UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE};
        self.clear();
        let screen = screen_at(target.at.0, target.at.1);
        let scale = screen.dpi as f32 / 96.;
        let size = ((Pill::SIZE.0 * scale) as u32, (Pill::SIZE.1 * scale) as u32);
        let place = Place {
            at: ((screen.work.0 + screen.work.2 - size.0 as i32) / 2, screen.work.1),
            size,
            scale,
        };
        let mut pill = Overlay::new("Stop recording", false, Pill::new(self.config.recording), place)?;
        // SAFETY: this process owns the top-level overlay. Do not start until exclusion succeeds.
        if unsafe { SetWindowDisplayAffinity(pill.hwnd(), WDA_EXCLUDEFROMCAPTURE) }.is_err() {
            pill.update(|p| {
                p.done = true;
                p.label = "Windows cannot hide the stop control.".into();
            });
        }
        // Only a help to the eye: a recording goes on without it.
        let frame = Frame::round(&target, scale).unwrap_or_else(|error| {
            log::warn!("The frame round what is recorded: {error:#}");
            None
        });
        self.stage = Stage::Recording(pill, Instant::now() + Duration::from_secs(3), Some(target), frame);
        glaze_telemetry::used(glaze_telemetry::Feature::ScreenRecording);
        Ok(())
    }

    /// Draws, and moves on once something has been decided. Returns when to look again.
    fn step(&mut self) -> Result<Option<Instant>> {
        match &mut self.stage {
            Stage::Scrolling(strip, at) => {
                let wake = strip.frame()?;
                if let Some(done) = strip.touch(|s| s.result.take()) {
                    let at = *at;
                    let mut card = Card::new(Some(done.preview));
                    card.limit = done.full.then_some(done.image.height);
                    self.keep_card(Arc::new(done.image), at, card)?;
                    return self.cards();
                }
                if strip.touch(|s| s.closed) {
                    self.stage = Stage::Over;
                    return self.cards();
                }
                Ok(wake)
            }
            Stage::Recording(pill, start, pending, frame) => {
                use std::sync::atomic::Ordering;
                let now = Instant::now();
                let _ = pill.frame()?;
                let mut next = None;
                let (live, done, close, reveal) = pill.touch(|p| (p.live.clone(), p.done, p.close, p.reveal));
                if close || reveal || (!done && pending.is_some() && live.stop.load(Ordering::Relaxed)) {
                    if reveal && let Some(path) = pill.touch(|p| p.result.clone()) {
                        glaze_app::aside("show-recording", move || {
                            let _ = files::reveal(&path);
                        });
                    }
                    self.stage = Stage::Over;
                    return self.cards();
                }
                if done {
                    *frame = None;
                } else {
                    let label = if now < *start {
                        let left = (*start - now).as_secs_f32().ceil() as u64;
                        next = Some(*start - Duration::from_secs(left.saturating_sub(1)));
                        format!("Starting in {left}")
                    } else if live.stop.load(Ordering::Relaxed) {
                        *frame = None;
                        pill.touch(|p| p.running = false);
                        "Saving…".into()
                    } else {
                        if let Some(target) = pending.take() {
                            pill.touch(|p| p.running = true);
                            let config = self.config.clone();
                            self.handle.spawn("record-video", move |h| {
                                let stem = name(SystemTime::now()).replace("Screenshot", "Recording");
                                h.send(Reply::Recorded(
                                    folder(&config).and_then(|dir| record::run(target, &dir, &stem, &live)),
                                ));
                            });
                        }
                        let (length, paused) = pill.touch(|p| (p.length(*start), p.paused()));
                        if let Some(frame) = frame {
                            frame.dim(paused);
                        }
                        let seconds = length.as_secs();
                        next = Some((now + Duration::from_secs(seconds + 1) - length).min(now + METER));
                        format!("{:02}:{:02}", seconds / 60, seconds % 60)
                    };
                    if pill.touch(|p| p.hear() | (p.label != label)) {
                        pill.update(|p| p.label = label);
                    }
                }
                Ok(pill.frame()?.into_iter().chain(next).min())
            }
            Stage::Waiting(count, until) => {
                if count.touch(|c| c.cancelled) {
                    self.stage = Stage::Over;
                    return self.cards();
                }
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    self.clear();
                    self.pick()?;
                    return self.step();
                }
                let shown = left.as_secs_f32().ceil() as u8;
                if count.touch(|c| c.left) != shown {
                    count.update(|c| c.left = shown);
                }
                let next = *until - Duration::from_secs(u64::from(shown) - 1);
                Ok(count.frame()?.into_iter().chain([next]).min())
            }
            Stage::Picking(panes, session, displays) => {
                let (before, sketching) = (session.borrow().here, session.borrow().sketching);
                let wakes = panes.iter_mut().map(Overlay::frame).collect::<Result<Vec<_>>>()?;
                let here = session.borrow().here;
                if let Some(at) = session.borrow().sketching.filter(|_| sketching.is_none()) {
                    // Words are typed into it, wherever the pointer was when this began.
                    panes[at].focus();
                }
                if before != here {
                    panes[before].update(Picker::left);
                    panes[here].update(|_| {});
                    return Ok(Some(Instant::now()));
                }
                self.mode = session.borrow().mode;
                if self.mode == Mode::Text && !std::mem::replace(&mut self.reading, true) {
                    // The one with the pointer first.
                    let mut order: Vec<usize> = (0..displays.len()).collect();
                    order.sort_by_key(|index| *index != here);
                    let images: Vec<_> = order.iter().map(|index| displays[*index].image.clone()).collect();
                    let pick = self.picks;
                    self.handle.spawn("read-screen", move |h| {
                        let images: Vec<&Image> = images.iter().map(|image| &**image).collect();
                        glaze_app::ocr::read_for(&images, &mut |reading| {
                            h.send(match reading {
                                Reading::Getting(percent) => Reply::Getting(pick, percent),
                                Reading::Words(at, words) => {
                                    let words = words.unwrap_or_else(|error| {
                                        log::warn!("reading the screen: {error:#}");
                                        vec![]
                                    });
                                    Reply::Words(pick, order[at], words)
                                }
                            });
                        });
                    });
                }
                let choice = session.borrow_mut().choice.take();
                let Some(choice) = choice else {
                    return Ok(wakes.into_iter().flatten().min());
                };
                let recording = session.borrow().recording;
                let marks = std::mem::take(&mut session.borrow_mut().marks);
                let markup = match self.color {
                    true => self.config.markup,
                    false => session.borrow().markup,
                };
                remember(&mut self.config, recording, markup);
                if matches!(self.mode, Mode::Video | Mode::Scroll)
                    && let Choice::Area(index, area) = choice
                {
                    let target = Target {
                        at: displays[index].at,
                        area,
                        window: session.borrow().window,
                        pointer: if self.mode == Mode::Video { recording.pointer } else { self.with_pointer },
                        gif: recording.gif,
                    };
                    if self.mode == Mode::Scroll {
                        let window = target.window.or_else(|| displays[index].windows.iter()
                            .find(|(r, _)| r.contains(area.center())).map(|(_, id)| *id));
                        self.begin_scroll(target, window)?;
                    } else {
                        self.begin_recording(target)?;
                    }
                    return self.step();
                }
                self.words = match choice {
                    Choice::Area(index, area) => session.borrow().taken(index, area),
                    _ => vec![],
                };
                let displays = std::mem::take(displays);
                self.piece = match choice {
                    Choice::Area(index, area) => piece(&displays[index], area, session.borrow().window),
                    _ => None,
                };
                if self.mode == Mode::Live && matches!(choice, Choice::Area(..)) {
                    self.stage = Stage::Over;
                    let piece = self.piece.take();
                    self.float(piece)?;
                    return self.step();
                }
                match choice {
                    Choice::Repeat => {
                        if !self.repeat(&displays)? {
                            self.clear();
                            self.pick()?;
                        }
                    }
                    Choice::Colour([b, g, r, _], _) if self.answer.is_some() => {
                        self.stage = Stage::Over;
                        self.answer(Some([r, g, b]));
                    }
                    Choice::Colour(pixel, rgb) => {
                        let colour = crate::picker::colour_text(pixel, rgb);

                        self.stage = Stage::Over;
                        let (id, owner) = self.note(colour.clone(), pixel, 1)?;
                        self.handle.spawn("copy-colour", move |h| {
                            h.send(Reply::Action(
                                id,
                                picture::copy_text(HWND(owner as _), &colour).map(|_| Some(format!("Copied {colour}"))),
                            ))
                        });
                    }
                    Choice::Cancel => {
                        self.stage = Stage::Over;
                        self.answer(None);
                    }
                    Choice::Later(seconds) => self.wait(seconds)?,
                    Choice::Pointer(on) => {
                        self.with_pointer = on;
                        self.clear();
                        self.pick()?;
                    }
                    Choice::Board(display_index) => {
                        self.clear();
                        self.open_board(Some(display_index))?;
                    }
                    Choice::Everything => {
                        let all = displays.iter().map(Rc::as_ref);
                        let image = Arc::new(screen::together(all));
                        self.keep(image, screen::pointer())?;
                    }
                    Choice::Area(display, area) => {
                        let display = &displays[display];
                        let image = if area == display.whole() {
                            display.image.clone()
                        } else {
                            let (x, y) = (area.left as u32, area.top as u32);
                            let bounds = [
                                display.at.0,
                                display.at.1,
                                x as i32,
                                y as i32,
                                area.width() as i32,
                                area.height() as i32,
                            ];
                            self.last = Some(bounds);
                            self.handle.spawn("remember-area", move |_| {
                                if let Ok(dir) = glaze_config::dir() {
                                    let _ = std::fs::create_dir_all(&dir);
                                    let _ = std::fs::write(
                                        dir.join("capture-area"),
                                        bounds.map(|v| v.to_string()).join(" "),
                                    );
                                }
                            });
                            Arc::new(picture::crop(
                                &display.image,
                                x,
                                y,
                                area.width() as u32,
                                area.height() as u32,
                            ))
                        };
                        let image = if marks.is_empty() {
                            image
                        } else {
                            let size = (image.width as f32, image.height as f32);
                            Arc::new(glaze_app::marks::drawn(image, size, &marks)?)
                        };
                        self.keep(image, display.at)?;
                    }
                }
                self.step()
            }
            Stage::Board(board) => {
                let (wake, action) = board.step()?;
                match action {
                    Some(BoardAction::Close) => {
                        self.stage = Stage::Over;
                        self.cards()
                    }
                    Some(BoardAction::Share) => {
                        self.export_board(true)?;
                        Ok(Some(Instant::now()))
                    }
                    Some(BoardAction::Copy) => {
                        self.export_board(false)?;
                        Ok(Some(Instant::now()))
                    }
                    None => Ok(wake),
                }
            }
            Stage::CaptureExt(ext) => {
                let (wake, action) = ext.step()?;
                match action {
                    Some(CaptureExtAction::OpenBoard(monitor_index)) => {
                        self.stage = Stage::Over;
                        self.open_board(Some(monitor_index))?;
                        self.step()
                    }
                    Some(CaptureExtAction::Dismiss) => {
                        self.stage = Stage::Over;
                        self.cards()
                    }
                    None => Ok(wake),
                }
            }
            Stage::Over => self.cards(),
        }
    }

    fn open_board(&mut self, preferred_monitor: Option<usize>) -> Result<()> {
        let host = BoardHost::open(preferred_monitor)?;
        self.stage = Stage::Board(Box::new(host));
        Ok(())
    }

    fn export_board(&mut self, save_as: bool) -> Result<()> {
        if self.board_exporting {
            return Ok(());
        }
        let Stage::Board(board) = &mut self.stage else {
            return Ok(());
        };
        let snapshot = board.export_snapshot();
        board.visible(false);
        // SAFETY: wait two DWM compositor frames so the board overlays disappear cleanly before
        // capturing the live desktop underneath.
        unsafe {
            let _ = DwmFlush();
            let _ = DwmFlush();
        }
        let captured = screen::capture_monitor(&snapshot.monitor);
        if !save_as {
            board.visible(true);
        }
        let owner = snapshot.owner.0 as isize;
        let size = (
            snapshot.monitor.rect.width as f32,
            snapshot.monitor.rect.height as f32,
        );
        self.board_exporting = true;
        self.handle.spawn("export-board", move |h| {
            let result = (|| -> Result<Option<String>> {
                let screen = captured?;
                let composited = glaze_app::marks::drawn_over(
                    Arc::new(screen),
                    size,
                    snapshot.backdrop,
                    &snapshot.marks,
                )?;
                if !save_as {
                    picture::copy(HWND(owner as _), &composited)?;
                    return Ok(Some("Copied screen + board".into()));
                }
                let default_name = board_export_name(&snapshot.board_name, SystemTime::now());
                let Some(path) = pick_board_save_path(&default_name) else {
                    return Ok(None);
                };
                let png = picture::encode(&composited, Format::Png)?;
                picture::write(&png, &path)?;
                let file_name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                Ok(Some(format!("Saved {file_name}")))
            })();
            h.send(Reply::BoardExported(result));
        });
        Ok(())
    }

    /// A card that only says something, about a point of the screen (`pixel`) or nothing. Which it
    /// is, and its window.
    fn note(&mut self, line: String, pixel: [u8; 4], busy: usize) -> Result<(usize, isize)> {
        let at = screen::pointer();
        let screen = screen_at(at.0, at.1);
        let scale = screen.dpi as f32 / 96.;
        let size = ((card::SIZE.0 * scale) as u32, (card::SIZE.1 * scale) as u32);
        let base = Place { at: (screen.work.2 - size.0 as i32, screen.work.3 - size.1 as i32), size, scale };
        let mut note = Card::new(None);
        note.say(line);
        note.show();
        let card = Overlay::new("Capture", false, note, base)?;
        self.taken += 1;
        let made = (self.taken, card.hwnd().0 as isize);
        self.cards.push(Shot {
            card,
            image: Arc::new(Image { width: 1, height: 1, pixels: pixel.to_vec() }),
            piece: None,
            base,
            taken: self.taken,
            busy,
        });
        Ok(made)
    }

    /// Keeps a window, or a piece of it, on top as a live picture.
    fn float(&mut self, piece: Option<Piece>) -> Result<()> {
        self.taken += 1;
        let made = piece
            .context("Choose a window, or a part of one.")
            .and_then(|piece| Floating::live(self.taken, piece, self.pins.len()));
        match made {
            Ok(pin) => self.pins.push(pin),
            Err(error) => _ = self.note(error.to_string(), [0; 4], 0)?,
        }
        Ok(())
    }

    /// Tells the window that asked which color was chosen, and gives it the keyboard back.
    fn answer(&mut self, color: Option<[u8; 3]>) {
        use windows::Win32::{
            Foundation::{LPARAM, WPARAM},
            UI::WindowsAndMessaging::{PostMessageW, SetForegroundWindow},
        };
        let Some(window) = self.answer.take() else { return };
        let window = HWND(window as _);
        if color.is_some() {
            glaze_telemetry::used(glaze_telemetry::Feature::ColorPicker);
        }
        let color = color.map_or(0, |[r, g, b]| 1 << 24 | usize::from(r) << 16 | usize::from(g) << 8 | usize::from(b));
        // SAFETY: a message without pointers; a window that is gone makes both calls fail.
        unsafe {
            let _ = SetForegroundWindow(window);
            let _ = PostMessageW(Some(window), glaze_app::COLOR_CHOSEN, WPARAM(color), LPARAM(0));
        }
    }

    fn cards(&mut self) -> Result<Option<Instant>> {
        let mut wake = None;
        for pin in &mut self.pins {
            let (next, action) = pin.frame()?;
            wake = next.into_iter().chain(wake).min();
            if let Some(action) = action
                && let Some(image) = pin.pane.touch(|p| p.image.clone())
            {
                let owner = pin.pane.hwnd().0 as isize;
                let config = self.config.clone();
                let id = pin.id;
                pin.busy = true;
                self.handle.spawn("pinned-picture", move |h| {
                    let result = match action {
                        Action::Copy => picture::copy(HWND(owner as _), &image).map(|_| "Copied".into()),
                        Action::Save => save_png(&image, &config).map(|_| "Saved a copy".into()),
                        _ => unreachable!(),
                    };
                    h.send(Reply::Pinned(id, result));
                });
            }
        }
        self.pins.retain(|p| !p.closed || p.busy);
        let mut close = false;
        let mut visible = 0;
        for shot in self.cards.iter_mut().rev() {
            if shot.card.touch(|c| !c.left()) {
                if visible == 5 {
                    shot.card.update(Card::leave);
                } else {
                    visible += 1;
                }
            }
        }
        let mut index = 0;
        for shot in &mut self.cards {
            let card = &mut shot.card;
            if card.touch(|c| !c.left()) {
                let mut place = shot.base;
                let offset = (index as f32 * 68. * place.scale) as i32;
                place.at.1 -= offset;
                let compact = index + 1 != visible;
                let stacked = visible > 1 && !compact;
                if card.touch(|c| (c.compact, c.stacked)) != (compact, stacked) {
                    card.update(|c| {
                        c.compact = compact;
                        c.stacked = stacked;
                    });
                }
                card.place(place)?;
                index += 1;
            }
            // Pointer handlers run at frame time. Dispatch their requests before sleeping.
            let _ = card.frame()?;
            let dropped = card.touch(|c| std::mem::take(&mut c.dropped));
            if !dropped.is_empty() {
                let id = shot.taken;
                shot.busy += 1;
                self.handle.spawn("open-pictures", move |h| {
                    h.send(Reply::Action(id, open_photos(dropped).map(|_| None)));
                });
            }
            if let Some(act) = card.touch(|c| c.act.take()) {
                let saved = card.touch(|c| c.saved.clone());
                let owner = card.hwnd();
                match act {
                    Act::Text => {
                        let (image, id, hwnd) = (shot.image.clone(), shot.taken, owner.0 as isize);
                        shot.busy += 1;
                        card.update(|c| {
                            c.show_codes = false;
                            c.say("Reading text…");
                        });
                        self.handle.spawn("read-text", move |h| {
                            h.send(Reply::Text(id, copy_text(&image, HWND(hwnd as _))))
                        });
                    }
                    Act::Code(i, action) => {
                        if let Some(value) = card.touch(|c| c.codes.get(i).cloned()) {
                            let (id, hwnd) = (shot.taken, owner.0 as isize);
                            shot.busy += 1;
                            self.handle.spawn("qr-action", move |h| {
                                h.send(Reply::Action(id, crate::codes::perform(action, &value, HWND(hwnd as _))))
                            });
                        }
                    }
                    Act::Snippet(i) => {
                        if let Some((kind, value)) = card.touch(|c| c.snippets.get(i).cloned()) {
                            let (id, hwnd) = (shot.taken, owner.0 as isize);
                            shot.busy += 1;
                            self.handle.spawn("copy-text", move |h| {
                                h.send(Reply::Action(
                                    id,
                                    picture::copy_text(HWND(hwnd as _), &value).map(|_| Some(format!("Copied {kind}"))),
                                ))
                            });
                        }
                    }
                    Act::Pin => {
                        self.pins
                            .push(Floating::new(shot.taken, shot.image.clone(), shot.base)?);
                        card.update(Card::leave);
                    }
                    Act::Live => {
                        if let Some(piece) = shot.piece {
                            match Floating::live(shot.taken, piece, self.pins.len()) {
                                Ok(pin) => {
                                    self.pins.push(pin);
                                    card.update(Card::leave);
                                }
                                Err(error) => card.update(|c| c.say(error.to_string())),
                            }
                        }
                    }
                    Act::CloseAll => close = true,
                    Act::Drag => {
                        if let Some(path) = saved {
                            let small = card.touch(|c| c.small.clone());
                            let result = glaze_app::drag::pictures(&[path], small.as_deref());
                            card.handle(&Event::CaptureLost);
                            card.update(|c| match result {
                                Ok(true) => c.leave(),
                                Err(e) => c.say(e.to_string()),
                                _ => {}
                            });
                        }
                    }
                    _ => {
                        let (image, id, hwnd) = (shot.image.clone(), shot.taken, owner.0 as isize);
                        let h = self.handle.clone();
                        shot.busy += 1;
                        glaze_app::aside("capture-action", move || {
                            let result = perform(act, HWND(hwnd as _), &image, saved.as_deref());
                            h.send(Reply::Action(id, result));
                        });
                    }
                }
            }
            if let Some(next) = card.frame()? {
                wake = Some(wake.map_or(next, |w: Instant| w.min(next)));
            }
        }
        if close {
            for shot in &mut self.cards {
                shot.card.update(Card::leave);
            }
            wake = Some(Instant::now());
        }
        let count = self.cards.len();
        self.cards
            .retain_mut(|s| s.busy > 0 || !s.card.touch(|c| c.left()) || s.card.animating());
        if self.cards.len() != count {
            wake = Some(Instant::now());
        }
        Ok(wake)
    }

    /// Copies and saves what was picked, as the person has set, and shows the card for it on
    /// the display `at` is on.
    fn keep(&mut self, image: Arc<Image>, at: (i32, i32)) -> Result<()> {
        let scale = screen_at(at.0, at.1).dpi as f32 / 96.;
        let card = Card::new(Some(small(&image, scale)));
        self.keep_card(image, at, card)
    }

    fn keep_card(&mut self, image: Arc<Image>, at: (i32, i32), mut card: Card) -> Result<()> {
        self.stage = Stage::Over;
        let piece = self.piece.take();
        card.live = piece.is_some();
        let screen = screen_at(at.0, at.1);
        let ((_, _, right, bottom), scale) = (screen.work, screen.dpi as f32 / 96.0);
        let size = (card::SIZE.0 * scale, card::SIZE.1 * scale);
        let place = Place {
            at: (right - size.0 as i32, bottom - size.1 as i32),
            size: (size.0 as u32, size.1 as u32),
            scale,
        };
        let mut card = Overlay::new("Capture taken", false, card, place)?;
        card.update(Card::show);
        let (config, owner, shot) = (self.config.clone(), card.hwnd().0 as isize, image.clone());
        self.taken += 1;
        let taken = self.taken;
        let scan = image.clone();
        self.handle.spawn("read-codes", move |h| {
            let codes = crate::codes::read(&scan);
            if !codes.is_empty() {
                h.send(Reply::Codes(taken, codes));
            }
        });
        if self.mode == Mode::Text {
            card.update(|c| c.say("Reading text…"));
            // What was marked on the screen is what is copied; without it the part is read alone.
            let words = std::mem::take(&mut self.words);
            self.handle.spawn("read-text", move |h| {
                let owner = HWND(owner as _);
                h.send(Reply::Text(taken, match words.is_empty() {
                    true => copy_text(&shot, owner),
                    false => picture::copy_text(owner, &glaze_app::ocr::text(&words)).map(|()| words),
                }))
            });
            self.cards.push(Shot {
                card,
                image,
                piece,
                base: place,
                taken,
                busy: 1,
            });
            return Ok(());
        }
        self.keeping += 1;
        self.handle.spawn("glaze-keep", move |handle| {
            let kept = Kept { taken, ..keep(&shot, &config, HWND(owner as _)) };
            let saved = kept.saved.as_ref().and_then(|saved| saved.as_ref().ok()).cloned();
            handle.send(Reply::Saved(kept, glaze_assist::ready().is_some()));
            // The launcher, Files and Photos find it by its words.
            if let Some(Err(error)) = saved.map(|path| glaze_app::words::remember(&path, &shot)) {
                log::info!("the words of a capture: {error:#}");
            }
        });
        self.cards.push(Shot {
            card,
            image,
            piece,
            base: place,
            taken,
            busy: 1,
        });
        Ok(())
    }

    fn reply(&mut self, reply: Reply) {
        let (kept, assist) = match reply {
            Reply::Progress(progress) => {
                if let Stage::Scrolling(strip, _) = &mut self.stage {
                    strip.update(|s| s.progress = Some(progress));
                }
                return;
            }
            Reply::Scrolled(result) => {
                if let Stage::Scrolling(strip, _) = &mut self.stage {
                    strip.update(|s| match result {
                        Ok(done) => s.result = Some(done),
                        Err(error) => s.error = Some(error.to_string()),
                    });
                }
                return;
            }
            Reply::Words(pick, ..) | Reply::Getting(pick, _) => {
                if let Stage::Picking(panes, session, _) = &mut self.stage
                    && pick == self.picks
                {
                    match reply {
                        Reply::Words(_, index, words) => session.borrow_mut().words[index] = Some(words),
                        Reply::Getting(_, percent) => session.borrow_mut().getting = percent,
                        _ => {}
                    }
                    for pane in panes {
                        pane.update(|_| {});
                    }
                }
                return;
            }
            Reply::Codes(id, codes) => {
                if let Some(shot) = self.cards.iter_mut().find(|s| s.taken == id) {
                    shot.card.update(|c| c.codes = codes);
                }
                return;
            }
            Reply::PinFile(image) => {
                self.keeping -= 1;
                self.taken += 1;
                let at = screen::pointer();
                let scale = screen_at(at.0, at.1).dpi as f32 / 96.;
                let place = Place {
                    at,
                    size: (1, 1),
                    scale,
                };
                match image.and_then(|image| Floating::new(self.taken, Arc::new(image), place)) {
                    Ok(pin) => self.pins.push(pin),
                    Err(e) => log::warn!("open pin: {e:#}"),
                }
                return;
            }
            Reply::Recorded(result) => {
                if let Stage::Recording(pill, ..) = &mut self.stage {
                    pill.update(|p| {
                        p.done = true;
                        match result {
                            Ok(path) => {
                                p.result = Some(path);
                                p.label = "Recording saved".into();
                            }
                            Err(error) => {
                                log::warn!("recording: {error:#}");
                                p.label = error.to_string();
                            }
                        }
                    });
                }
                return;
            }
            Reply::Text(id, result) => {
                if let Some(shot) = self.cards.iter_mut().find(|s| s.taken == id) {
                    shot.busy -= 1;
                    shot.card.update(|c| match result {
                        Ok(words) => {
                            c.read(&words);
                        }
                        Err(e) => {
                            c.reading = Some(e.to_string());
                            c.say("Try again");
                        }
                    });
                }
                return;
            }
            Reply::Pinned(id, result) => {
                if let Some(pin) = self.pins.iter_mut().find(|p| p.id == id) {
                    pin.say(result.unwrap_or_else(|e| glaze_app::explain(&e)));
                }
                return;
            }
            Reply::Saved(kept, assist) => (kept, assist),
            Reply::Action(id, result) => {
                if let Some(shot) = self.cards.iter_mut().find(|s| s.taken == id) {
                    shot.busy -= 1;
                    shot.card.update(|c| match result {
                        Ok(Some(line)) => c.say(line),
                        Ok(None) => c.leave(),
                        Err(e) => c.say(glaze_app::explain(&e)),
                    });
                }
                return;
            }
            Reply::BoardExported(result) => {
                self.board_exporting = false;
                if let Stage::Board(board) = &mut self.stage {
                    board.visible(true);
                    match result {
                        Ok(Some(line)) => board.say(line),
                        Ok(None) => {}
                        Err(e) => board.say(glaze_app::explain(&e)),
                    }
                }
                return;
            }
        };
        self.keeping -= 1;
        let Some(shot) = self.cards.iter_mut().find(|s| s.taken == kept.taken) else {
            return;
        };
        shot.busy -= 1;
        let card = &mut shot.card;
        let line = match (&kept.copied, &kept.saved) {
            (Some(Err(why)), _) | (_, Some(Err(why))) => {
                log::warn!("keeping a capture: {why:#}");
                glaze_app::explain(why)
            }
            (Some(Ok(())), Some(Ok(_))) => "Copied and saved".into(),
            (Some(Ok(())), None) => "Copied".into(),
            (None, Some(Ok(_))) => "Saved".into(),
            (None, None) => "Edit it or copy it".into(),
        };
        card.update(|c| {
            c.say(line);
            c.assist = assist;
            c.saved = kept.saved.and_then(Result::ok);
        });
    }
}

fn copy_text(image: &Image, owner: HWND) -> Result<Vec<Word>> {
    let words = glaze_app::ocr::read(image)?;
    picture::copy_text(owner, &glaze_app::ocr::text(&words))?;
    Ok(words)
}

/// Keeps what the switches beside a new recording were left at, for the next one.
fn remember(config: &mut CaptureConfig, recording: RecordingConfig, markup: bool) {
    if (config.recording, config.markup) == (recording, markup) {
        return;
    }
    (config.recording, config.markup) = (recording, markup);
    // Right here: after a cancel the process is over in a moment.
    let kept = Config::load().and_then(|mut config| {
        (config.capture.recording, config.capture.markup) = (recording, markup);
        config.save()
    });
    if let Err(error) = kept {
        log::warn!("keeping the choices: {error:#}");
    }
}

fn save_png(image: &Image, config: &CaptureConfig) -> Result<PathBuf> {
    let config = CaptureConfig {
        copy: false,
        save: true,
        ..config.clone()
    };
    keep(image, &config, HWND::default())
        .saved
        .context("Could not encode this picture")?
}

fn keep(image: &Image, config: &CaptureConfig, owner: HWND) -> Kept {
    if !config.copy && !config.save {
        return Kept {
            taken: 0,
            copied: None,
            saved: None,
        };
    }
    let png = match picture::encode(image, Format::Png) {
        Ok(png) => png,
        Err(why) => {
            return Kept {
                taken: 0,
                copied: Some(Err(why)),
                saved: None,
            };
        }
    };
    Kept {
        taken: 0,
        copied: config.copy.then(|| picture::copy_with(owner, image, &png)),
        saved: config.save.then(|| {
            // A second shot can finish encoding in the same second and same process.
            static WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let _guard = WRITER.lock().unwrap_or_else(|e| e.into_inner());
            let folder = folder(config)?;
            let path = files::free_name(&folder, &name(SystemTime::now()), "png")?;
            picture::write(&png, &path)?;
            if config.shelf
                && let Err(e) = shelve(&path)
            {
                log::warn!("the shelf: {e:#}");
            }
            Ok(path)
        }),
    }
}

fn shelve(path: &Path) -> Result<()> {
    glaze_config::shelf::Shelf::change(|shelf| shelf.add([path.to_owned()])).map(drop)
}

fn folder(config: &CaptureConfig) -> Result<PathBuf> {
    if let Some(folder) = &config.folder {
        return Ok(folder.into());
    }
    files::known(&FOLDERID_Screenshots)
        .or_else(|| files::known(&FOLDERID_Pictures).map(|p| p.join("Screenshots")))
        .context("Windows doesn't say where screenshots go. Choose a folder in Studio's settings.")
}

/// "Screenshot 2026-12-22 014532": sorts by time in any language.
fn name(at: SystemTime) -> String {
    let t = when::local(at);
    format!(
        "Screenshot {}-{:02}-{:02} {:02}{:02}{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

fn board_export_name(board_name: &str, at: SystemTime) -> String {
    let clean: String = board_name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '-',
            _ => c,
        })
        .collect();
    let stem = clean.trim();
    let prefix = if stem.is_empty() { "Board" } else { stem };
    let t = when::local(at);
    format!(
        "{prefix} {}-{:02}-{:02} {:02}{:02}{:02}.png",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

fn pick_board_save_path(default_name: &str) -> Option<PathBuf> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FileSaveDialog, IFileSaveDialog,
        SIGDN_FILESYSPATH,
    };
    use windows::core::{HSTRING, PCWSTR};

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: matches a successful CoInitializeEx on this worker thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    // SAFETY: runs a modal COM FileSaveDialog on an STA-initialized worker thread, using Glaze's
    // own file dialog wrapper (`file_dialogs::own`), and frees the returned shell path string.
    unsafe {
        let _com = ComGuard(CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok());
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().ok()? | FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT;
        dialog.SetOptions(opts).ok()?;
        let _ = dialog.SetTitle(&HSTRING::from("Share Transparency Board"));
        glaze_desktop::file_dialogs::begin(&dialog, "*.png");
        let _ = dialog.SetFileName(&HSTRING::from(default_name));
        let _ = dialog.SetDefaultExtension(&HSTRING::from("png"));
        let name = HSTRING::from("PNG image");
        let spec_str = HSTRING::from("*.png");
        let specs = [COMDLG_FILTERSPEC {
            pszName: PCWSTR(name.as_ptr()),
            pszSpec: PCWSTR(spec_str.as_ptr()),
        }];
        let _ = dialog.SetFileTypes(&specs);
        glaze_desktop::file_dialogs::own(|| dialog.Show(None)).ok()?;
        let item = dialog.GetResult().ok()?;
        let path = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let text = path.to_string().ok();
        CoTaskMemFree(Some(path.0.cast()));
        text.map(PathBuf::from)
    }
}

/// The capture as the card shows it, in device pixels.
pub fn small(image: &Image, scale: f32) -> Image {
    let (w, h) = card::look_size(image.width as f32, image.height as f32, scale);
    picture::cover(image, w, h)
}

/// Does what a button of the card says. What comes back is the card's new line, or nothing when
/// it is done with.
fn perform(act: Act, owner: HWND, image: &Image, saved: Option<&Path>) -> Result<Option<String>> {
    match (act, saved) {
        (Act::History, _) => history().map(|_| None),
        (Act::Copy, _) => picture::copy(owner, image).map(|()| Some("Copied".into())),
        (Act::Reveal, Some(path)) => files::reveal(path).map(|()| None),
        (Act::Shelve, Some(path)) => shelve(path).map(|()| Some("On the shelf".into())),
        (Act::Delete, Some(path)) => Ok((!files::recycle(owner, &[path.to_owned()])?).then(|| "Kept".into())),
        (Act::Delete, None) => Ok(None),

        (Act::Describe | Act::Suggest, Some(path)) => {
            let flag = if act == Act::Describe {
                "--describe"
            } else {
                "--suggest-name"
            };
            open_photos(vec![flag.into(), path.to_owned()]).map(|_| None)
        }
        (Act::Describe, None) => send_picture(image, None, true).map(|()| None),
        (Act::Edit, saved) => send_picture(image, saved, false).map(|()| None),
        (Act::Reveal | Act::Shelve, None) => Ok(None),
        _ => unreachable!("handled by card"),
    }
}

fn history() -> Result<()> {
    let dir = folder(&Config::load().map(|c| c.capture).unwrap_or_default())?;
    open_photos(vec!["--history".into(), dir])
}

fn open_photos(paths: Vec<PathBuf>) -> Result<()> {
    Command::new(std::env::current_exe()?.with_file_name("glaze-photos.exe"))
        .creation_flags(0x0800_0000)
        .args(paths)
        .spawn()?;
    Ok(())
}

/// Opens the capture in Photos' editor: by its file, or through a pipe when it was never saved.
fn send_picture(image: &Image, saved: Option<&Path>, describe: bool) -> Result<()> {
    const NO_WINDOW: u32 = 0x0800_0000;
    let mut photos = Command::new(std::env::current_exe()?.with_file_name("glaze-photos.exe"));
    photos.creation_flags(NO_WINDOW);
    if let Some(path) = saved {
        photos.arg("--edit").arg(path).spawn().context("Photos didn't open")?;
        return Ok(());
    }
    let mut photos = photos
        .arg(if describe { "--describe-capture" } else { "--capture" })
        .stdin(Stdio::piped())
        .spawn()
        .context("Photos didn't open")?;
    let mut pipe = photos.stdin.take().context("Photos didn't take the capture")?;
    pipe.write_all(&picture::encode(image, Format::Png)?)
        .context("Photos didn't take the capture")
}

#[cfg(test)]
mod tests {
    use super::*;
    use glaze_app::glaze_ui::{Button, Cursor, Point, Pointer};

    #[test]
    fn a_capture_is_saved_under_a_name_that_sorts_by_time_and_never_replaces_another() {
        let folder = std::env::temp_dir().join(format!("glaze-capture-test-{}", std::process::id()));
        let config = CaptureConfig {
            copy: false,
            folder: Some(folder.display().to_string()),
            ..Default::default()
        };
        let image = Image {
            width: 2,
            height: 1,
            pixels: vec![10, 20, 30, 255, 40, 50, 60, 255],
        };
        let paths = [(); 2].map(|()| keep(&image, &config, HWND::default()).saved.unwrap().unwrap());
        assert_ne!(paths[0], paths[1]);
        assert!(
            paths[0]
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("Screenshot 20")
        );
        assert_eq!(picture::open(&paths[1]).unwrap().image.pixels, image.pixels);
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// Moves the pointer over a view in the kind of window Capture really shows it in, far off the
    /// desktop and without focus. Returns the window and the pointer shapes it took.
    fn sweep<M: glaze_app::Model>(model: M, size: (f32, f32)) -> (Overlay<M>, Vec<Cursor>) {
        let place = Place {
            at: (-30000, -30000),
            size: (size.0 as u32, size.1 as u32),
            scale: 1.0,
        };
        let mut view = Overlay::new("Capture test", false, model, place).unwrap();
        let mut shapes = vec![];
        for y in 0..24 {
            for x in 0..24 {
                let at = Point::new(size.0 * (x as f32 + 0.5) / 24.0, size.1 * (y as f32 + 0.5) / 24.0);
                view.handle(&Event::Move(over(at)));
                view.frame().unwrap();
                if !shapes.contains(&view.cursor()) {
                    shapes.push(view.cursor());
                }
            }
        }
        (view, shapes)
    }
    fn over(at: Point) -> Pointer {
        Pointer {
            at,
            screen: (at.x as i32 - 30000, at.y as i32 - 30000),
        }
    }

    #[test]
    fn every_view_works_under_the_pointer_in_its_own_kind_of_window() {
        let image = Arc::new(Image {
            width: 1280,
            height: 720,
            pixels: vec![128; 1280 * 720 * 4],
        });
        let session = Rc::<RefCell<Session>>::default();
        let display = Display {
            at: (-30000, -30000),
            scale: 1.0,
            image: image.clone(),
            windows: vec![],
        };
        let picker = Picker::new(session.clone(), 0, Rc::new(display), None);
        let (mut picker, shapes) = sweep(picker, (1280.0, 720.0));
        assert!(shapes.contains(&Cursor::Crosshair) && shapes.contains(&Cursor::Arrow));
        // Drag an area, as far as the choice the session acts on.
        let (from, to) = (over(Point::new(300.0, 300.0)), over(Point::new(500.0, 420.0)));
        for event in [
            Event::Press(from, Button::Left),
            Event::Move(to),
            Event::Release(to, Button::Left),
        ] {
            picker.handle(&event);
            picker.frame().unwrap();
        }
        let Some(Choice::Area(0, area)) = session.borrow_mut().choice.take() else {
            panic!("a drag chooses an area");
        };
        // The pixel under the pointer at each end is part of it.
        assert_eq!((area.left, area.top, area.width(), area.height()), (300.0, 300.0, 201.0, 121.0));

        let mut card = Card::new(Some(small(&image, 1.0)));
        card.show();
        assert!(sweep(card, card::SIZE).1.contains(&Cursor::Grab));
        let pin = crate::pin::Pin::new(image);
        assert!(sweep(pin, (640.0, 360.0)).1.contains(&Cursor::Move));
        sweep(Pill::new(RecordingConfig::default()), Pill::SIZE);
        sweep(Countdown::new(3), Countdown::SIZE);
    }

    #[test]
    fn the_card_shows_a_whole_capture_of_any_shape() {
        for (w, h, shown) in [
            (2560, 1440, (276, 155)),
            (40, 30, (40, 30)),
            (300, 3000, (17, 172)),
            (3000, 2, (276, 1)),
        ] {
            let image = Image {
                width: w,
                height: h,
                pixels: vec![255; (w * h * 4) as usize],
            };
            let small = small(&image, 1.0);
            assert_eq!((small.width, small.height), shown);
        }
    }
}
