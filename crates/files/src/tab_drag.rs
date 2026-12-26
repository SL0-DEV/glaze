//! Dragging a tab: along its own strip, into another Files window, or out into its own window.
//!
//! Every Files window is a process, so windows talk through `WM_COPYDATA`. A window for a
//! carried tab is started as soon as the tab leaves the strip. It loads the folder out of sight,
//! ready to appear where the tab is dropped.
use crate::{
    app::{App, LEAST, TAB},
    model::Entry,
    native,
    tabs::Tab,
};
use anyhow::{Context as _, Result};
use glaze_ui::{
    icons::Icon, Align, Frame, Image, Interaction, Kind, Op, Point, Rect, Role, Surface, TextRole, Theme,
    Ui,
};
use serde::{Deserialize, Serialize};
use std::{
    process::Child,
    sync::Arc,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::*,
    System::DataExchange::COPYDATASTRUCT,
    UI::{
        Input::KeyboardAndMouse::{ReleaseCapture, SetCapture},
        WindowsAndMessaging::*,
    },
};

/// Marks a window whose strip takes tabs.
const PROPERTY: windows::core::PCWSTR = windows::core::w!("GlazeFilesTabs");
/// `COPYDATASTRUCT::dwData` of our messages.
pub const MESSAGE: usize = 0x4746_5442;
/// A carried window (`wparam`) is loaded and waits for its place.
pub const READY: u32 = WM_APP + 173;
/// How long tabs take to make room.
const SLIDE: Duration = Duration::from_millis(150);

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub enum Message {
    /// A tab of another window is held at this screen position.
    Over { x: i32, y: i32, name: String, path: String },
    /// It moved on.
    Left,
    /// It was dropped here.
    Drop { x: i32, y: i32, path: String },
    /// Appear here, as the window a tab was dropped into.
    Appear { x: i32, y: i32, width: i32, height: i32, activate: bool },
}

/// Where tabs are drawn. The view sets the measures; x positions slide when the order changes.
pub struct Strip {
    pub area: Rect,
    /// From one tab to the next.
    pub step: f32,
    /// The first place in view.
    pub first: usize,
    from: Vec<f32>,
    goal: Vec<f32>,
    since: Option<Instant>,
}

impl Default for Strip {
    fn default() -> Self {
        Self {
            area: Rect::default(),
            step: 1.0,
            first: 0,
            from: Vec::new(),
            goal: Vec::new(),
            since: None,
        }
    }
}

impl Strip {
    /// The tabs' x positions now, on their way to `goal` while tabs are being moved.
    pub fn slide(&mut self, goal: Vec<f32>, moving: bool, now: Instant) -> Vec<f32> {
        if self.goal.len() != goal.len() || !(moving || self.since.is_some()) {
            self.from = goal.clone();
            self.goal = goal;
            self.since = None;
        } else if self.goal != goal {
            self.from = self.now(now);
            self.goal = goal;
            self.since = Some(now);
        }
        self.now(now)
    }

    fn now(&self, now: Instant) -> Vec<f32> {
        let t = self.since.map_or(1.0, |since| {
            (now.saturating_duration_since(since).as_secs_f32() / SLIDE.as_secs_f32()).min(1.0)
        });
        let eased = 1.0 - (1.0 - t).powi(3);
        self.from
            .iter()
            .zip(&self.goal)
            .map(|(from, goal)| from + (goal - from) * eased)
            .collect()
    }

    /// Whether tabs still slide.
    pub fn tick(&mut self, now: Instant) -> bool {
        if self.since.is_some_and(|since| now.saturating_duration_since(since) >= SLIDE) {
            self.since = None;
            return true; // one last frame, at rest
        }
        self.since.is_some()
    }

    /// The place among `others` tabs that a tab with its left edge at `x` would take.
    fn place(&self, x: f32, others: usize) -> usize {
        let place = ((x - self.area.left) / self.step.max(1.0)).round().max(0.0) as usize;
        (self.first + place).min(others)
    }
}

/// The person's own tab under the pointer.
pub struct Carry {
    pub index: usize,
    start: Point,
    /// The pointer inside the tab.
    grab: Point,
    pub at: Point,
    pub state: Place,
    /// The window under the tab that shows a place for it.
    host: Option<HWND>,
}

impl Carry {
    /// The tab's left edge under the pointer.
    pub fn left(&self) -> f32 {
        self.at.x - self.grab.x
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    /// Pressed, not moved yet.
    Pressed,
    /// Within its own strip, at a place among the other tabs.
    Strip(usize),
    /// Outside. Dropped here it becomes a window.
    Away,
}

/// Another window's tab, held over this strip.
pub struct Guest {
    pub slot: usize,
    pub tab: Tab,
    pub name: String,
}

/// A window started for a carried tab, and where to show it once both are known.
struct Spare {
    child: Child,
    path: String,
    window: Option<HWND>,
    appear: Option<(Message, Instant)>,
}

/// The picture of the window to come, under the pointer.
struct Ghost {
    surface: Surface,
    size: (u32, u32),
    /// The pointer inside the picture.
    grab: (i32, i32),
}

#[derive(Default)]
pub struct TabDrag {
    pub strip: Strip,
    pub carry: Option<Carry>,
    pub guest: Option<Guest>,
    ghost: Option<Ghost>,
    spare: Option<Spare>,
}

impl TabDrag {
    /// Whether tabs are making room for one.
    pub fn moving(&self) -> bool {
        self.guest.is_some() || self.carried().is_some()
    }
    /// The tab that is out of the row, following the pointer.
    pub fn carried(&self) -> Option<&Carry> {
        self.carry.as_ref().filter(|c| c.state != Place::Pressed)
    }
    /// The place kept free among the other tabs.
    pub fn gap(&self) -> Option<usize> {
        match self.carried() {
            Some(Carry { state: Place::Strip(slot), .. }) => Some(*slot),
            Some(_) => None,
            None => self.guest.as_ref().map(|g| g.slot),
        }
    }
}

impl App {
    pub fn press_tab(&mut self, index: usize, at: Point) -> Result<()> {
        // SAFETY: this UI thread keeps the pointer for its own window until the release.
        unsafe { SetCapture(self.surface.hwnd()) };
        // Shown on the press, so the tab that starts to move is the one in view.
        self.switch_tab(index)?;
        let left = self
            .surface
            .shown()
            .hits
            .iter()
            .find(|hit| hit.id == TAB + index as u32)
            .map_or(at, |hit| Point::new(hit.rect.left, hit.rect.top));
        self.tab_drag.carry = Some(Carry {
            index,
            start: at,
            grab: Point::new(at.x - left.x, at.y - left.y),
            at,
            state: Place::Pressed,
            host: None,
        });
        Ok(())
    }

    /// Follows the pointer. Whether to draw the window again.
    pub fn move_tab(&mut self, ui: &mut Ui, at: Point, screen: (i32, i32)) -> Result<bool> {
        let scale = self.surface.scale();
        let others = self.tabs.len() - 1;
        let Some(carry) = &mut self.tab_drag.carry else {
            return Ok(false);
        };
        carry.at = at;
        let strip = &self.tab_drag.strip;
        if carry.state == Place::Pressed
            && (at.x - carry.start.x).abs() + (at.y - carry.start.y).abs() <= 6.0 * scale
        {
            return Ok(false);
        }
        // Leaving takes a clear pull, so a wavy line along the strip stays in it.
        let slack = if carry.state == Place::Away { 4.0 } else { 26.0 } * scale;
        let was = carry.state;
        carry.state = if strip.area.inflate(slack).contains(at) {
            Place::Strip(strip.place(carry.left(), others))
        } else {
            Place::Away
        };
        if carry.state != Place::Away {
            self.leave_host();
            self.hide_ghost();
            return Ok(true);
        }
        if was != Place::Away {
            self.menu.close();
            if others > 0 && self.tab_drag.spare.is_none() {
                match self.start_spare() {
                    Ok(spare) => self.tab_drag.spare = Some(spare),
                    Err(error) => log::warn!("Preparing a window for a tab: {error:#}"),
                }
            }
        }
        if self.over_host(screen) {
            self.hide_ghost();
        } else {
            self.show_ghost(ui, screen)?;
        }
        Ok(was != Place::Away)
    }

    /// The pointer was released.
    pub fn drop_tab(&mut self, screen: (i32, i32)) -> Result<()> {
        let Some(carry) = self.tab_drag.carry.take() else {
            return Ok(());
        };
        // SAFETY: gives back the pointer taken by `press_tab`.
        let _ = unsafe { ReleaseCapture() };
        match carry.state {
            Place::Pressed => {}
            Place::Strip(slot) => {
                self.cancel_spare();
                let tab = self.tabs.remove(carry.index);
                self.tabs.insert(slot.min(self.tabs.len()), tab);
                self.active_tab = slot.min(self.tabs.len() - 1);
                let mut order: Vec<_> = (0..self.tabs.len()).collect();
                let moved = order.remove(carry.index);
                order.insert(self.active_tab, moved);
                self.tab_drag.strip.reorder(&order, carry.index, carry.left());
                self.save_session_best_effort();
            }
            Place::Away => {
                let path = self.tabs[carry.index].path.clone();
                let taken = carry.host.is_some_and(|host| {
                    let taken = send(
                        host,
                        &Message::Drop { x: screen.0, y: screen.1, path: path.clone() },
                        Duration::from_millis(1500),
                    );
                    if taken && self.takes_focus() {
                        // SAFETY: a request for a window this process just handed a tab to.
                        let _ = unsafe { SetForegroundWindow(host) };
                    }
                    taken
                });
                if taken {
                    self.cancel_spare();
                    self.hide_ghost();
                    return self.give_away(carry.index);
                }
                self.leave_host_window(carry.host);
                let (left, top) = self.window_under(&carry, screen);
                if self.tabs.len() == 1 {
                    self.hide_ghost();
                    self.move_window(left, top)?;
                } else {
                    let (width, height) = self
                        .surface
                        .placed()
                        .filter(|_| !self.surface.is_maximized())
                        .map_or_else(|| self.restored_size(), |(_, _, w, h)| (w, h));
                    let appear = Message::Appear {
                        x: left,
                        y: top,
                        width,
                        height,
                        activate: self.takes_focus(),
                    };
                    if self.tab_drag.spare.is_none() {
                        self.tab_drag.spare = Some(self.start_spare()?);
                    }
                    let spare = self.tab_drag.spare.as_mut().context("no window for the tab")?;
                    spare.appear = Some((appear, Instant::now()));
                    self.land_spare();
                    self.give_away(carry.index)?;
                }
            }
        }
        Ok(())
    }

    /// Escape, or another program took the pointer. The tab goes back.
    pub fn cancel_tab_drag(&mut self) -> bool {
        let Some(carry) = self.tab_drag.carry.take() else {
            return false;
        };
        self.leave_host_window(carry.host);
        self.cancel_spare();
        self.hide_ghost();
        // SAFETY: gives back the pointer taken by `press_tab`.
        let _ = unsafe { ReleaseCapture() };
        true
    }

    /// The tab lives in another window now.
    fn give_away(&mut self, index: usize) -> Result<()> {
        if self.tabs.len() == 1 {
            // The other window saves its own tabs. This one leaves none behind.
            self.carried_from = Some(HWND::default());
            self.request_close();
            return Ok(());
        }
        self.remove_tab(index, false)
    }

    fn takes_focus(&self) -> bool {
        !self.no_activate
    }

    /// Where a window has its first tab under the pointer as the tab was held.
    fn window_under(&self, carry: &Carry, screen: (i32, i32)) -> (i32, i32) {
        let (left, top) = native::origin(self.surface.hwnd());
        let frame = self
            .surface
            .placed()
            .map_or((0, 0), |(x, y, ..)| (left - x, top - y));
        let strip = self.tab_drag.strip.area;
        (
            screen.0 - (strip.left + carry.grab.x) as i32 - frame.0,
            screen.1 - (strip.top + carry.grab.y) as i32 - frame.1,
        )
    }

    fn restored_size(&self) -> (i32, i32) {
        let mut placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        // SAFETY: our own window and a sized local.
        let _ = unsafe { GetWindowPlacement(self.surface.hwnd(), &mut placement) };
        let r = placement.rcNormalPosition;
        ((r.right - r.left).max(LEAST.0 as i32), (r.bottom - r.top).max(LEAST.1 as i32))
    }

    fn move_window(&self, left: i32, top: i32) -> Result<()> {
        // SAFETY: our own window, restored first so it can stand anywhere.
        unsafe {
            if self.surface.is_maximized() {
                let _ = ShowWindow(self.surface.hwnd(), SW_SHOWNOACTIVATE);
            }
            SetWindowPos(
                self.surface.hwnd(),
                None,
                left,
                top,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )?;
        }
        Ok(())
    }

    // The window for a carried tab.

    fn start_spare(&self) -> Result<Spare> {
        use std::os::windows::process::CommandExt;
        let path = self.tabs[self.active_tab].path.clone();
        let mut command = std::process::Command::new(std::env::current_exe()?);
        if self.no_activate {
            command.arg("--no-activate");
        }
        let child = command
            .args(["--carried", &(self.surface.hwnd().0 as usize).to_string(), "--", &path])
            .creation_flags(0x0800_0000)
            .spawn()
            .context("starting a window for the tab")?;
        Ok(Spare { child, path, window: None, appear: None })
    }

    /// The window started for a tab has loaded.
    pub fn spare_ready(&mut self, window: HWND) {
        match &mut self.tab_drag.spare {
            Some(spare) if process_of(window) == spare.child.id() => {
                spare.window = Some(window);
                self.land_spare();
            }
            _ => close(window),
        }
    }

    /// Shows the new window once it has loaded and its place is known.
    fn land_spare(&mut self) {
        let ready = self
            .tab_drag
            .spare
            .as_ref()
            .is_some_and(|s| s.window.is_some() && s.appear.is_some());
        if ready && let Some(spare) = self.tab_drag.spare.take() {
            let (window, (appear, _)) = (spare.window.unwrap(), spare.appear.unwrap());
            // SAFETY: lets the window the person just made come to the front.
            let _ = unsafe { AllowSetForegroundWindow(spare.child.id()) };
            send(window, &appear, Duration::from_millis(1500));
            self.hide_ghost();
        }
    }

    fn cancel_spare(&mut self) {
        if let Some(mut spare) = self.tab_drag.spare.take() {
            match spare.window {
                Some(window) => close(window),
                // Not up yet: it has nothing to lose.
                None => drop(spare.child.kill().and_then(|()| spare.child.wait())),
            }
        }
    }

    /// Whether to draw again, and when to look next.
    pub fn tick_tabs(&mut self, now: Instant) -> (bool, Option<Duration>) {
        // A window that never came up must not leave its picture on the screen.
        let failed = self.tab_drag.spare.as_mut().is_some_and(|spare| {
            spare.appear.as_ref().is_some_and(|(_, since)| now - *since > Duration::from_secs(8))
                || !matches!(spare.child.try_wait(), Ok(None))
        });
        if failed && let Some(spare) = self.tab_drag.spare.take() {
            self.hide_ghost();
            if spare.appear.is_some() {
                self.error = Some("The new window did not open. The tab is back here.".into());
                self.tabs.push(Tab::new(spare.path));
            }
        }
        if self.tab_drag.strip.tick(now) {
            (true, Some(Duration::from_millis(8)))
        } else if self.tab_drag.spare.as_ref().is_some_and(|s| s.appear.is_some()) {
            (failed, Some(Duration::from_millis(250)))
        } else {
            (failed, None)
        }
    }

    // Other Files windows.

    /// Shows the tab in the strip of the window under the pointer, if that is one of ours.
    fn over_host(&mut self, screen: (i32, i32)) -> bool {
        let window = host_at(screen, self.surface.hwnd());
        let was = self.tab_drag.carry.as_ref().and_then(|c| c.host);
        if was.is_some() && was != window {
            self.leave_host();
        }
        let Some(window) = window else {
            return false;
        };
        let (_, name) = self.tabs[self.active_tab].presentation(&self.sidebar);
        let over = Message::Over {
            x: screen.0,
            y: screen.1,
            name: name.into(),
            path: self.tabs[self.active_tab].path.clone(),
        };
        let taken = send(window, &over, Duration::from_millis(80));
        if let Some(carry) = &mut self.tab_drag.carry {
            carry.host = taken.then_some(window);
        }
        taken
    }

    fn leave_host(&mut self) {
        let host = self.tab_drag.carry.as_mut().and_then(|c| c.host.take());
        self.leave_host_window(host);
    }

    fn leave_host_window(&self, host: Option<HWND>) {
        if let Some(host) = host {
            send(host, &Message::Left, Duration::from_millis(80));
        }
    }

    /// Another window's word. Whether it was taken, and whether to draw again.
    pub fn tab_message(&mut self, message: Message) -> Result<(bool, bool)> {
        let (left, top) = native::origin(self.surface.hwnd());
        let scale = self.surface.scale();
        let busy = self.palette.is_some() || self.batch_rename.is_some() || self.quick_look;
        let slot = |app: &Self, x: i32, y: i32| {
            let at = Point::new((x - left) as f32, (y - top) as f32);
            let strip = &app.tab_drag.strip;
            (strip.area.inflate(10.0 * scale).contains(at) && !busy && app.tabs.len() < 32)
                .then(|| strip.place(at.x - strip.step / 2.0, app.tabs.len()))
        };
        Ok(match message {
            Message::Over { x, y, name, path } => {
                let was = self.tab_drag.guest.as_ref().map(|g| g.slot);
                let Some(slot) = slot(self, x, y) else {
                    self.tab_drag.guest = None;
                    return Ok((false, was.is_some()));
                };
                if was != Some(slot) {
                    self.tab_drag.guest = Some(Guest { slot, tab: Tab::new(path), name });
                }
                (true, was != Some(slot))
            }
            Message::Left => (true, self.tab_drag.guest.take().is_some()),
            Message::Drop { x, y, path } => {
                let slot = slot(self, x, y).or(self.tab_drag.guest.as_ref().map(|g| g.slot));
                self.tab_drag.guest = None;
                let Some(slot) = slot else {
                    return Ok((false, true));
                };
                self.snapshot_tab();
                self.tabs.insert(slot, Tab::new(path));
                if slot <= self.active_tab {
                    self.active_tab += 1;
                }
                self.switch_tab(slot)?;
                (true, true)
            }
            Message::Appear { x, y, width, height, activate } => {
                // SAFETY: our own window, placed before it is first shown.
                unsafe {
                    SetWindowPos(
                        self.surface.hwnd(),
                        None,
                        x,
                        y,
                        width,
                        height,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    )?;
                }
                self.carried_from = None;
                self.show(!activate);
                self.save_session_best_effort();
                (true, true)
            }
        })
    }

    // The picture under the pointer.

    fn show_ghost(&mut self, ui: &mut Ui, screen: (i32, i32)) -> Result<()> {
        if self.tab_drag.ghost.is_none() {
            let scale = self.surface.scale();
            let grab = self.tab_drag.carry.as_ref().map_or(Point::default(), |c| c.grab);
            let tab = &self.tabs[self.active_tab];
            let (icon, name) = tab.presentation(&self.sidebar);
            let small = self.icon_size();
            let rows: Vec<_> = self
                .shown
                .iter()
                .take(6)
                .map(|entry| {
                    let shown = self.decorations.get(entry, small, small);
                    (entry, shown.and_then(|d| d.image.clone()))
                })
                .collect();
            let (list, size, inset) = picture(ui, &self.theme, scale, (icon, name), &rows);
            let mut surface =
                Surface::new(Kind::Popup { activate: false }, "Glaze Files tab", Role::Pane)?;
            surface.set_click_through(true);
            let grab = (
                (inset + grab.x.min(size.0 as f32 - inset * 2.5)) as i32,
                (inset + 8.0 * scale + grab.y) as i32,
            );
            surface.present(ui, (screen.0 - grab.0, screen.1 - grab.1), size, list)?;
            surface.set_alpha(236)?;
            self.tab_drag.ghost = Some(Ghost { surface, size, grab });
        }
        if let Some(ghost) = &mut self.tab_drag.ghost {
            ghost.surface.move_to((screen.0 - ghost.grab.0, screen.1 - ghost.grab.1))?;
            if !ghost.surface.is_visible() {
                ghost.surface.show();
            }
            debug_assert!(ghost.size.0 > 0);
        }
        Ok(())
    }

    fn hide_ghost(&mut self) {
        self.tab_drag.ghost = None;
    }
}

impl Strip {
    /// Tabs were put in a new order. Each slides on from where it is; the carried one from `x`.
    fn reorder(&mut self, order: &[usize], carried: usize, x: f32) {
        if self.goal.len() != order.len() {
            return;
        }
        let mut now = self.now(Instant::now());
        now[carried] = x;
        self.from = order.iter().map(|&i| now[i]).collect();
        // The view compares with its own goals next, and starts the slide.
        self.goal = self.from.clone();
        self.since = Some(Instant::now());
    }
}

/// A small window with the tab and its folder's first items. Returns the space kept for its
/// shadow too.
pub fn picture(
    ui: &mut Ui,
    theme: &Theme,
    scale: f32,
    (icon, name): (Icon, &str),
    entries: &[(&Entry, Option<Arc<Image>>)],
) -> (glaze_ui::DisplayList, (u32, u32), f32) {
    let px = |v: f32| (v * scale).round();
    let shadow = px(18.0);
    let size = (px(272.0) + shadow * 2.0, px(206.0) + shadow * 2.0);
    let interaction = Interaction::default();
    let mut f = Frame::new(&mut ui.text, theme, scale, &interaction);
    let color = theme.color;
    let card = Rect::new(shadow, shadow, size.0 - shadow * 2.0, size.1 - shadow * 2.0);
    f.push(Op::Shadow {
        rect: card,
        radius: px(12.0),
        spread: px(16.0),
        drop: px(5.0),
        color: color.shadow.with_alpha(color.shadow.a * 0.4),
    });
    f.fill(card, px(12.0), color.elevated.with_alpha(1.0));
    let (head, body) = card.take_top(px(50.0), 0.0);
    let tab = Rect::new(
        head.left + px(8.0),
        head.top + px(8.0),
        px(190.0).min(head.width() - px(16.0)),
        px(36.0),
    );
    f.fill(tab, px(8.0), color.fill);
    f.fill(
        Rect::new(tab.left + px(14.0), tab.bottom - px(3.0), tab.width() - px(28.0), px(3.0)),
        px(2.0),
        color.accent,
    );
    let (symbol, label) = tab.take_left(px(38.0), 0.0);
    crate::view::location_icon(&mut f, symbol, icon, 18.0);
    f.text_in(label, name, TextRole::Headline, color.label, Align::Start);
    f.separator(card.left, card.right, head.bottom);
    let row = px(22.0);
    let rows = body.left + px(16.0);
    for (i, (entry, image)) in entries.iter().enumerate() {
        // Fades out toward the end: there is more below.
        let ink = 1.0 - i as f32 * 0.13;
        let area = Rect::new(rows, body.top + px(8.0) + row * i as f32, body.width() - px(32.0), row);
        let (slot, text) = area.take_left(px(18.0), px(8.0));
        if let Some(image) = image {
            f.push(Op::Image {
                rect: crate::view::fit_image(
                    slot.place(px(16.0), px(16.0), Align::Center, Align::Center),
                    image.width,
                    image.height,
                ),
                image: image.clone(),
                opacity: ink,
                source: None,
            });
        } else {
            let icon = if entry.directory { Icon::Folder } else { Icon::File };
            f.icon(slot, icon, 14.0, color.secondary.with_alpha(color.secondary.a * ink));
        }
        f.text_in(
            text,
            &entry.name,
            TextRole::Footnote,
            color.label.with_alpha(color.label.a * ink),
            Align::Start,
        );
    }
    if entries.is_empty() {
        f.text_in(body, "Empty folder", TextRole::Footnote, color.secondary, Align::Center);
    }
    (f.list, (size.0 as u32, size.1 as u32), shadow)
}

/// Lets other Files windows drop tabs into `window`.
pub fn accept_tabs(window: HWND) {
    // SAFETY: a constant name and a plain marker on our own window, gone with it.
    let _ = unsafe { SetPropW(window, PROPERTY, Some(HANDLE(1 as _))) };
}

/// The Files window at a screen position, other than `own`.
fn host_at(screen: (i32, i32), own: HWND) -> Option<HWND> {
    // SAFETY: plain window queries; a window that closes meanwhile fails them.
    unsafe {
        let at = WindowFromPoint(POINT { x: screen.0, y: screen.1 });
        let root = GetAncestor(at, GA_ROOT);
        (!root.is_invalid() && root != own && !GetPropW(root, PROPERTY).is_invalid()).then_some(root)
    }
}

fn process_of(window: HWND) -> u32 {
    let mut id = 0;
    // SAFETY: a query with a local out-pointer.
    unsafe { GetWindowThreadProcessId(window, Some(&mut id)) };
    id
}

fn close(window: HWND) {
    // SAFETY: a standard request; a window that is gone fails it.
    let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
}

/// Hands a message to another Files window. Whether it took it in time.
fn send(window: HWND, message: &Message, patience: Duration) -> bool {
    let Ok(text) = serde_json::to_vec(message) else {
        return false;
    };
    let data = COPYDATASTRUCT {
        dwData: MESSAGE,
        cbData: text.len() as u32,
        lpData: text.as_ptr() as _,
    };
    let mut answer = 0usize;
    // SAFETY: `data` and its bytes live through the synchronous call, which Windows copies.
    unsafe {
        SendMessageTimeoutW(
            window,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(&data as *const _ as isize),
            SMTO_ABORTIFHUNG,
            patience.as_millis() as u32,
            Some(&mut answer),
        )
        .0 != 0
            && answer == 1
    }
}

/// Reads a message from another Files window.
///
/// # Safety
/// `data` must be the `lparam` of a `WM_COPYDATA` that is being handled.
pub unsafe fn receive(data: LPARAM) -> Option<Message> {
    let data = data.0 as *const COPYDATASTRUCT;
    if data.is_null() {
        return None;
    }
    // SAFETY: Windows keeps the structure and its bytes readable while the message is handled.
    let bytes = unsafe {
        let data = &*data;
        if data.dwData != MESSAGE || data.lpData.is_null() || data.cbData > 256 * 1024 {
            return None;
        }
        std::slice::from_raw_parts(data.lpData.cast::<u8>(), data.cbData as usize)
    };
    serde_json::from_slice(bytes).ok()
}

/// Tells the window a tab came from that this one has loaded.
pub fn announce(source: HWND, window: HWND) -> bool {
    // SAFETY: plain values to a window that may be gone.
    unsafe { PostMessageW(Some(source), READY, WPARAM(window.0 as usize), LPARAM(0)) }.is_ok()
}
