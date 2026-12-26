//! The screens as they stand on the desk, to drag into place. A dragged one follows the pointer
//! and holds on to the place where it will land; nothing reaches Windows before "Apply".
use super::{Screen, State, area, attempt};
use crate::{app::App, ui};
use anyhow::Result;
use glaze_app::{
    Model, Overlay, Place, Window,
    glaze_ui::{
        Role, TextRole,
        el::{self, Align, El, Justify, KeyCode, PointerPhase, col, row, text, token},
    },
};
use std::time::Duration;
use windows::Win32::Devices::Display::SDC_APPLY;

/// The board's height, and the closest the screens come to its edge, in design px.
const TALL: f32 = 320.0;
const EDGE: f32 = 14.0;
/// How near its place a dragged screen has to be to hold on to it, in design px.
const HOLD: f32 = 16.0;

type Spot = (i32, i32);

/// A place on the desktop and a size there.
type Piece = (Spot, Spot);

/// How the desktop shows on the board.
#[derive(Clone, Copy)]
struct Scale {
    left: f32,
    top: f32,
    by: f32,
}

/// One screen in the hand.
pub struct Drag {
    screen: usize,
    /// Where the pointer has it.
    at: Spot,
    /// The board as the drag began: it must not move under the pointer.
    scale: Scale,
}

fn apart(a: Spot, b: Spot) -> i64 {
    (i64::from(a.0 - b.0)).pow(2) + (i64::from(a.1 - b.1)).pow(2)
}

fn overlap(((ax, ay), (aw, ah)): Piece, ((bx, by), (bw, bh)): Piece) -> bool {
    ax < bx + bw && bx < ax + aw && ay < by + bh && by < ay + ah
}

/// Whether they touch, be it at a corner.
fn touch(((ax, ay), (aw, ah)): Piece, ((bx, by), (bw, bh)): Piece) -> bool {
    ax <= bx + bw && bx <= ax + aw && ay <= by + bh && by <= ay + ah
}

/// The closest place to `at` where a screen's edge touches another's, never over one. Tops,
/// middles and bottoms fall in line when they are close.
fn snap(at: Spot, size: Spot, others: &[Piece]) -> Spot {
    let ((x, y), (w, h)) = (at, size);
    let mut places = Vec::new();
    for &((ox, oy), (ow, oh)) in others {
        let line = |at: i32, own: i32, other: i32, size: i32| {
            let near = [other, other + (size - own) / 2, other + size - own];
            let close = near.into_iter().min_by_key(|to| to.abs_diff(at)).filter(|to| to.abs_diff(at) < 240);
            close.unwrap_or(at.clamp(other - own + 1, other + size - 1))
        };
        let (along_y, along_x) = (line(y, h, oy, oh), line(x, w, ox, ow));
        places.extend([(ox - w, along_y), (ox + ow, along_y), (along_x, oy - h), (along_x, oy + oh)]);
    }
    places.retain(|&place| !others.iter().any(|&other| overlap((place, size), other)));
    places.into_iter().min_by_key(|&place| apart(place, at)).unwrap_or(at)
}

/// The others move along when `moved` left a gap between them: Windows takes none.
fn settle(places: &mut [Spot], sizes: &[Spot], moved: usize) {
    let mut done = vec![moved];
    while done.len() < places.len() {
        let there: Vec<Piece> = done.iter().map(|&at| (places[at], sizes[at])).collect();
        let next = (0..places.len())
            .filter(|at| !done.contains(at))
            .map(|at| {
                let own = (places[at], sizes[at]);
                let fits = there.iter().any(|&o| touch(own, o)) && !there.iter().any(|&o| overlap(own, o));
                (at, if fits { own.0 } else { snap(own.0, own.1, &there) })
            })
            .min_by_key(|&(at, to)| apart(places[at], to));
        let Some((at, to)) = next else { return };
        places[at] = to;
        done.push(at);
    }
}

/// Where `moved` lands when it is let go at its place in `places`.
fn landing(screens: &[Screen], places: &[Spot], moved: usize) -> Spot {
    let others: Vec<Piece> =
        (0..screens.len()).filter(|&at| at != moved).map(|at| (places[at], area(&screens[at]))).collect();
    snap(places[moved], area(&screens[moved]), &others)
}

/// Where all are after `moved` was let go: touching, with the main one at the corner Windows
/// counts from.
fn arranged(screens: &[Screen], mut places: Vec<Spot>, moved: usize) -> Vec<Spot> {
    let sizes: Vec<_> = screens.iter().map(area).collect();
    places[moved] = landing(screens, &places, moved);
    settle(&mut places, &sizes, moved);
    let (x, y) = places[screens.iter().position(Screen::main).unwrap_or(0)];
    places.iter().map(|at| (at.0 - x, at.1 - y)).collect()
}

/// The screens' places as the board shows them: put there by the person, or Windows' own.
pub fn places(state: &State, screens: &[Screen]) -> Vec<Spot> {
    state.placed.clone().unwrap_or_else(|| screens.iter().map(|screen| screen.at).collect())
}

fn put(state: &mut State, new: Vec<Spot>) {
    let same = state.screens.iter().flatten().zip(&new).all(|(screen, to)| screen.at == *to);
    state.placed = (!same).then_some(new);
}

fn release(state: &mut State) -> bool {
    let (Some(drag), Some(screens)) = (state.drag.take(), &state.screens) else { return false };
    let mut now = places(state, screens);
    now[drag.screen] = drag.at;
    let new = arranged(screens, now, drag.screen);
    put(state, new);
    true
}

/// An arrow key puts the screen on that side of the others, in line with the closest.
fn nudge(state: &mut State, moved: usize, key: KeyCode) -> bool {
    let Some(screens) = &state.screens else { return false };
    let mut now = places(state, screens);
    let (w, h) = area(&screens[moved]);
    let others = || (0..screens.len()).filter(|&at| at != moved);
    let far = |side: fn(Spot) -> i32| others().map(|at| side(now[at]) + side(area(&screens[at]))).max().unwrap_or(0);
    let near = |side: fn(Spot) -> i32| others().map(|at| side(now[at])).min().unwrap_or(0);
    let Some((x, y)) = others().map(|at| now[at]).min_by_key(|&at| apart(at, now[moved])) else { return false };
    now[moved] = match key {
        KeyCode::LEFT => (near(|p| p.0) - w, y),
        KeyCode::RIGHT => (far(|p| p.0), y),
        KeyCode::UP => (x, near(|p| p.1) - h),
        KeyCode::DOWN => (x, far(|p| p.1)),
        _ => return false,
    };
    let new = arranged(screens, now, moved);
    put(state, new);
    true
}

/// Makes room for the largest screen all around, so that a dragged one is never cut off where it lands.
fn scale(screens: &[Screen], places: &[Spot], (w, h): (f32, f32)) -> Scale {
    let most = |of: &dyn Fn(usize) -> i32| (0..screens.len()).map(of).max().unwrap_or(0) as f32;
    let (left, top) = (-most(&|at| -places[at].0), -most(&|at| -places[at].1));
    let right = most(&|at| places[at].0 + area(&screens[at]).0);
    let bottom = most(&|at| places[at].1 + area(&screens[at]).1);
    let (wide, high) = (most(&|at| area(&screens[at]).0), most(&|at| area(&screens[at]).1));
    let by = ((w - 2.0 * EDGE) / (right - left + 2.0 * wide)).min((h - 2.0 * EDGE) / (bottom - top + 2.0 * high)).min(0.12);
    Scale { left: (left + right - w / by) / 2.0, top: (top + bottom - h / by) / 2.0, by }
}

fn tile(app: &App, at: usize, screen: &Screen, place: Spot, scale: Scale) -> ui::V {
    let state = &app.state.display;
    let (w, h) = area(screen);
    let (wide, high) = (w as f32 * scale.by, h as f32 * scale.by);
    let chosen = at == state.chosen;
    let held = state.drag.as_ref().is_some_and(|drag| drag.screen == at);
    let ink = if chosen { token::ON_ACCENT } else { token::LABEL };
    let line = |words: String| text(words).font(TextRole::Caption).color(ink).max_w(wide - 14.0);
    let mut inside = col().align(Align::Center).child(text((at + 1).to_string()).font(TextRole::Title2).color(ink));
    let words = wide > 84.0;
    if words && high > 62.0 {
        inside = inside.child(line(screen.name.clone()));
    }
    if words && high > 78.0 {
        inside = inside.child(line(if screen.main() { "Main screen".into() } else { format!("{w} × {h}") }));
    }
    let says = format!("{}. {}{}", at + 1, screen.name, if screen.main() { ", main screen" } else { "" });
    let tile = col()
        .key(format!("screen/{at}"))
        .absolute((place.0 as f32 - scale.left) * scale.by + 1.5, (place.1 as f32 - scale.top) * scale.by + 1.5)
        .w(wide - 3.0)
        .h(high - 3.0)
        .align(Align::Center)
        .justify(Justify::Center)
        .radius(token::RADIUS_SMALL)
        .fill(if chosen { token::ACCENT } else { token::FILL })
        .animate()
        .role(Role::Button)
        .label(says)
        .on_press(move |app: &mut App| app.state.display.chosen = at)
        .on_key(move |app: &mut App, key, _| {
            let state = &mut app.state.display;
            (state.trial.is_none() && nudge(state, at, key)).into()
        })
        .on_pointer(move |app: &mut App, event, _| {
            let state = &mut app.state.display;
            let Some(screens) = state.screens.as_ref().filter(|_| state.trial.is_none()) else { return false };
            match event.phase {
                PointerPhase::Move => {
                    let start = places(state, screens)[at];
                    let far = event.travel();
                    let to = (start.0 + (far.x / scale.by) as i32, start.1 + (far.y / scale.by) as i32);
                    let scale = state.drag.as_ref().map_or(scale, |drag| drag.scale);
                    state.drag = Some(Drag { screen: at, at: to, scale });
                    state.chosen = at;
                    true
                }
                PointerPhase::Up => release(state),
                PointerPhase::Cancel => state.drag.take().is_some(),
                _ => false,
            }
        })
        .child(inside);
    if held { tile.shadow() } else { tile }
}

/// The board, and under it what to do with a new arrangement.
pub fn board(app: &App, screens: &[Screen]) -> [ui::V; 2] {
    let state = &app.state.display;
    let size = ((app.window.size().0 - 348.0).clamp(260.0, 760.0), TALL);
    let mut now = places(state, screens);
    let scale = state.drag.as_ref().map_or_else(|| scale(screens, &now, size), |drag| drag.scale);
    let mut tiles = el::el().w(size.0).h(size.1);
    let mut held = None;
    if let Some(drag) = &state.drag {
        now[drag.screen] = drag.at;
        let lands = landing(screens, &now, drag.screen);
        if (apart(lands, drag.at) as f32).sqrt() * scale.by < HOLD {
            now[drag.screen] = lands;
        } else {
            let (w, h) = area(&screens[drag.screen]);
            tiles = tiles.child(
                el::el()
                    .key("lands")
                    .absolute((lands.0 as f32 - scale.left) * scale.by + 1.5, (lands.1 as f32 - scale.top) * scale.by + 1.5)
                    .w(w as f32 * scale.by - 3.0)
                    .h(h as f32 * scale.by - 3.0)
                    .radius(token::RADIUS_SMALL)
                    .border(1.5, token::ACCENT),
            );
        }
        held = Some(drag.screen);
    }
    // The one in the hand goes over the others.
    for at in (0..screens.len()).filter(|&at| Some(at) != held).chain(held) {
        tiles = tiles.child(tile(app, at, &screens[at], now[at], scale));
    }
    let board = row().key("screens").w_full().h(TALL).justify(Justify::Center).radius(token::RADIUS_CARD).fill(token::CARD).clip();
    let changed = state.placed.is_some() && state.trial.is_none();
    let words = if changed { "Nothing has changed yet." } else { "Drag the screens to where they stand on your desk." };
    let mut end = vec![ui::button("Show numbers", identify).key("numbers")];
    if changed {
        end = vec![
            ui::button("Undo", |app| app.state.display.placed = None).key("undo"),
            ui::main_button("Apply", apply).key("apply"),
        ];
    }
    let under = row().w_full().gap(12.0).align(Align::Center).child(ui::note(words).grow(1.0).min_w(0.0)).child(ui::buttons(end));
    [board.child(tiles), under]
}

fn apply(app: &mut App) {
    let state = &app.state.display;
    let (Some(screens), Some(placed)) = (&state.screens, &state.placed) else { return };
    let new: Vec<_> = screens.iter().map(|screen| screen.path).zip(placed.iter().copied()).collect();
    attempt(app, move |now| now.clone().with_places(&new).set(SDC_APPLY));
}

/// A number, large, on the screen it belongs to.
struct Number {
    number: usize,
    window: Window,
}

impl Model for Number {
    type Message = ();
    fn window(&mut self) -> &mut Window {
        &mut self.window
    }
    fn message(&mut self, (): ()) {}
    fn view(&self) -> El<Self> {
        col().align(Align::Center).justify(Justify::Center).radius(token::RADIUS_CARD).fill(token::SURFACE).child(
            text(self.number.to_string()).font(TextRole::LargeTitle).color(token::LABEL),
        )
    }
}

/// Shows on every screen which number it has here.
fn identify(app: &mut App) {
    let screens: Vec<_> = app.state.display.screens.iter().flatten().map(|screen| (screen.at, area(screen))).collect();
    app.slow(
        "display-numbers",
        move || -> Result<()> {
            let mut shown = Vec::new();
            for (at, ((x, y), (w, h))) in screens.into_iter().enumerate() {
                let side = h.min(w) / 6;
                let place = Place { at: (x + (w - side) / 2, y + (h - side) / 2), size: (side as u32, side as u32), scale: side as f32 / 96.0 };
                shown.push(Overlay::new("Screen number", false, Number { number: at + 1, window: Window::default() }, place)?);
            }
            std::thread::sleep(Duration::from_millis(2500));
            Ok(())
        },
        |app, done| {
            if let Err(error) = done {
                app.fail(&error);
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::super::tests::at;
    use super::*;

    #[test]
    fn a_dragged_screen_lands_beside_another() {
        let screens = [at((0, 0), 1920, 1080, 0), at((1920, 0), 2560, 1440, 1)];
        // Let go over the first one's left half: it goes to its left, tops in line.
        assert_eq!(arranged(&screens, vec![(0, 0), (-2400, 40)], 1), [(0, 0), (-2560, 0)]);
        // The main screen stays where Windows counts from, so the other one moves.
        assert_eq!(arranged(&screens, vec![(4600, 30), (1920, 0)], 0), [(0, 0), (-2560, 0)]);
    }

    #[test]
    fn no_gap_stays_where_a_screen_was_taken_out() {
        let row = [at((0, 0), 1920, 1080, 0), at((1920, 0), 2560, 1440, 1), at((4480, 0), 1920, 1080, 2)];
        // The middle one goes to the right end.
        assert_eq!(arranged(&row, vec![(0, 0), (6500, 20), (4480, 0)], 1), [(0, 0), (3840, 0), (1920, 0)]);
        // Above the first one: the last moves next to it.
        let up = arranged(&row, vec![(0, 0), (-300, -1500), (4480, 0)], 1);
        assert_eq!(up[1].1, -1440);
        let pieces: Vec<Piece> = up.iter().zip(&row).map(|(&to, screen)| (to, area(screen))).collect();
        assert!(touch(pieces[2], pieces[0]) || touch(pieces[2], pieces[1]), "{up:?}");
        assert!(!overlap(pieces[2], pieces[0]) && !overlap(pieces[2], pieces[1]), "{up:?}");
    }

    #[test]
    fn arrows_put_a_screen_on_each_side() {
        let screens = vec![at((0, 0), 1920, 1080, 0), at((1920, 0), 1920, 1080, 1)];
        let mut state = State { screens: Some(screens), ..Default::default() };
        for (key, to) in [
            (KeyCode::UP, (0, -1080)),
            (KeyCode::LEFT, (-1920, 0)),
            (KeyCode::DOWN, (0, 1080)),
            (KeyCode::RIGHT, (1920, 0)),
        ] {
            assert!(nudge(&mut state, 1, key));
            let now = places(&state, state.screens.as_ref().unwrap())[1];
            assert_eq!(now, to, "{key:?}");
        }
        assert!(state.placed.is_none(), "back where it was: nothing to apply");
    }

    #[test]
    fn the_board_shows_every_side_whole() {
        let screens = [at((0, 0), 2560, 1440, 0), at((-2560, 0), 2560, 1440, 1)];
        let board = (744.0, TALL);
        let scale = scale(&screens, &[(0, 0), (-2560, 0)], board);
        for (x, y) in [(2560, 0), (-2560, 0), (0, -1440), (0, 1440)] {
            let (left, top) = ((x as f32 - scale.left) * scale.by, (y as f32 - scale.top) * scale.by);
            assert!(left >= 0.0 && left + 2560.0 * scale.by <= board.0, "{x} {y}: {left}");
            assert!(top >= 0.0 && top + 1440.0 * scale.by <= board.1, "{x} {y}: {top}");
        }
    }
}
