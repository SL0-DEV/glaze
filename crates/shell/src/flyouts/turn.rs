//! A page taking the open panel's place, and the way back: both slide a little and cross-fade
//! while the body takes the new size. The window spans both sizes until it is done.

use std::time::Instant;

use glaze_ui::reveal::Snapshot;
use glaze_ui::transition::{Easing, Timing, Transition};
use glaze_ui::{DisplayList, Glass, Op, Rect, Ui};

use super::{BACK, Bars, Effect, Flyouts, Kind, Request, View, content};

/// Quick off the mark, slow to land.
const EASE: Easing = Easing::Bezier([0.2, 0.0, 0.0, 1.0]);
const MS: f32 = 240.0;
/// How far a page travels, design px.
const SLIDE: f32 = 32.0;

pub(super) struct Turn {
    progress: Transition,
    /// 1 into a page, -1 back.
    way: f32,
    before: Snapshot,
    /// Where the panel was, on the screen.
    was: Rect,
    after: Option<Snapshot>,
}

impl Turn {
    /// The page being turned to, as it looks now. `false`: there is no picture to show.
    pub fn replace(&mut self, ui: &mut Ui, content: &DisplayList, size: (u32, u32)) -> bool {
        self.after = Snapshot::new(ui, content.clone(), size).ok();
        self.after.is_some()
    }

    /// The panel's content and its rectangle on the screen, `p` of the way to `rest`.
    fn frame(&self, rest: Rect, p: f32, slide: f32) -> (DisplayList, Rect) {
        let mix = |from: f32, to: f32| (from + (to - from) * p).round();
        let body = Rect {
            left: mix(self.was.left, rest.left),
            top: mix(self.was.top, rest.top),
            right: mix(self.was.right, rest.right),
            bottom: mix(self.was.bottom, rest.bottom),
        };
        let page = |snapshot: &Snapshot, size: Rect, x: f32, alpha: f32| {
            let full = Rect::new(0.0, 0.0, size.width(), size.height());
            let mut list = snapshot.frame(full, full.offset(x.round(), 0.0));
            for op in &mut list.ops {
                if let Op::Image { opacity, .. } = op {
                    *opacity = alpha.clamp(0.0, 1.0);
                }
            }
            list
        };
        let mut old = page(&self.before, self.was, -self.way * slide * p, 1.0 - 2.5 * p);
        let Some(after) = &self.after else { return (old, body) };
        let mut list = page(after, rest, self.way * slide * (1.0 - p), (p - 0.2) / 0.6);
        old.ops.append(&mut list.ops);
        let clip = Rect::new(0.0, 0.0, body.width(), body.height());
        list.ops = vec![Op::Clipped { rect: clip, ops: old.ops.into() }];
        (list, body)
    }
}

/// The smallest rectangle around both.
fn around(a: Rect, b: Rect) -> Rect {
    Rect {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    }
}

fn on_screen(origin: (i32, i32), size: (u32, u32)) -> Rect {
    Rect::new(origin.0 as f32, origin.1 as f32, size.0 as f32, size.1 as f32)
}

impl Flyouts {
    /// Puts `kind` in the open panel's place: one of its pages, or (`back`) the panel itself.
    pub(super) fn turn(&mut self, ui: &mut Ui, bars: &mut Bars, kind: Kind, back: bool) {
        let Some(open) = &self.open else { return };
        let (scale, size) = (open.scale, open.size);
        let request = Request {
            kind,
            anchor: open.anchor,
            monitor: open.monitor.clone(),
            at: Instant::now(),
            command: None,
        };
        // An overlay that follows the wallpaper by itself blinks when it changes on every frame.
        let moves = self.look.opening.enabled
            && (glaze_ui::glass::style().is_none() || glaze_ui::glass::synchronous());
        let before = moves.then(|| {
            let view = View {
                scale,
                max_height: size.1 as f32,
                min_height: size.1 as f32,
                state: (None, None, None),
                motion: None,
                from: open.from.first().map(|from| from.1),
            };
            let (list, size, _) = content(open.panel.as_ref(), &mut ui.text, &self.look, &view);
            Snapshot::new(ui, list, size).ok()
        });
        let Some(panel) = self.panel(ui, bars, &request, scale) else { return };
        if let Some(menu) = &mut self.menu {
            menu.close();
        }
        let Some(open) = &mut self.open else { return };
        let width = open.from.first().map_or_else(|| open.panel.width(), |from| from.1);
        let timing = Timing::new(true, MS, EASE);
        open.turn = before.flatten().map(|before| Turn {
            progress: timing.start(0.0, 1.0, Instant::now()),
            way: if back { -1.0 } else { 1.0 },
            before,
            was: on_screen(open.origin, open.size),
            after: None,
        });
        if back {
            open.from.pop();
        } else {
            open.from.push((open.kind, width));
        }
        (open.kind, open.panel) = (kind, panel);
        (open.motion, open.snapshot) = (None, None);
        (open.hover, open.pressed, open.drag, open.swipe) = (None, None, None, None);
        // Only the keyboard shows where it is.
        open.focus = open.focus.filter(|_| !back).map(|_| BACK);
        open.hit = open.anchor;
        open.size = (0, 0);
        let _ = self.surface.set_alpha(255);
        self.render(ui);
        // What `show` leaves for after the first frame.
        self.with_panel(ui, bars, |panel, cx| if panel.opened(cx) { Effect::Redraw } else { Effect::None });
        self.schedule_tick(ui, bars, Instant::now());
        if let Some(turn) = self.open.as_mut().and_then(|o| o.turn.as_mut()) {
            turn.progress = timing.start(0.0, 1.0, Instant::now());
            self.ticker.schedule(true);
        }
        log::info!("flyout {kind:?}: turned to in {:.1} ms", request.at.elapsed().as_secs_f64() * 1000.0);
    }

    /// One frame of the turn; at its end the new page is drawn as itself.
    pub(super) fn animate_turn(&mut self, ui: &mut Ui, now: Instant) {
        let Some(open) = &mut self.open else { return };
        if open.turn.as_ref().is_some_and(|turn| turn.progress.done(now)) {
            open.turn = None;
            self.render(ui);
            self.animate(ui, now);
            return;
        }
        let Some(turn) = &open.turn else { return };
        let rest = on_screen(open.origin, open.size);
        let (list, body) = turn.frame(rest, turn.progress.value(now), SLIDE * open.scale);
        let window = around(turn.was, rest);
        let local = body.offset(-window.left, -window.top);
        let glass = glaze_ui::glass::style();
        let size = (body.width() as u32, body.height() as u32);
        let theme = self.look.body_theme(self.look.theme(), glass.is_some());
        let list = super::on_body(list, size, &self.look, &theme, open.scale, glass.is_some());
        self.surface.set_glass(glass.map(|material| Glass {
            body: local,
            radius: self.look.radius_px(open.scale),
            material: self.look.panel_material(material, open.scale),
        }));
        let at = (window.left as i32, window.top as i32);
        let size = (window.width() as u32, window.height() as u32);
        if let Err(e) = self.surface.present(ui, at, size, list.translated(local.left, local.top)) {
            log::warn!("flyout: turning: {e:#}");
        }
        self.ticker.schedule(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glaze_ui::Rgba;

    #[test]
    fn a_turn_starts_as_the_old_page_and_ends_as_the_new_one() {
        let mut ui = Ui::new().unwrap();
        let (was, rest) = (Rect::new(100.0, 50.0, 360.0, 474.0), Rect::new(90.0, 50.0, 380.0, 210.0));
        let mut page = |at: Rect| {
            let fill = Op::Fill { rect: Rect::new(0.0, 0.0, at.width(), at.height()), radius: 0.0, color: Rgba::HIT };
            let list = DisplayList { ops: vec![fill], ..Default::default() };
            Snapshot::new(&mut ui, list, (at.width() as u32, at.height() as u32)).unwrap()
        };
        let turn = Turn {
            progress: Timing::new(true, MS, EASE).start(0.0, 1.0, Instant::now()),
            way: 1.0,
            before: page(was),
            was,
            after: Some(page(rest)),
        };
        // How much of each page shows and where it starts, old then new.
        let shown = |p: f32| {
            let (list, body) = turn.frame(rest, p, SLIDE);
            let [Op::Clipped { ops, .. }] = list.ops.as_slice() else { panic!("cut to the body: {:?}", list.ops) };
            let pages = ops.iter().filter_map(|op| match op {
                Op::Image { opacity, rect, .. } => Some((*opacity, rect.left)),
                _ => None,
            });
            (body, pages.collect::<Vec<_>>())
        };
        assert_eq!(shown(0.0), (was, vec![(1.0, 0.0), (0.0, SLIDE)]));
        assert_eq!(shown(1.0), (rest, vec![(0.0, -SLIDE), (1.0, 0.0)]));
        let (half, pages) = shown(0.5);
        assert!(half.height() < was.height() && half.height() > rest.height());
        assert!(pages[1].0 > 0.4 && pages[0].0 == 0.0, "the pages never both read at once: {pages:?}");
    }
}
