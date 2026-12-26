//! Corner placement is stored in device pixels. Restore against the nearest surviving work area.
use crate::{
    app::Media,
    icons,
    view::{queue_panel, seek_track_only},
};
use glaze_app::{
    Model,
    glaze_ui::{
        Cursor, TextRole,
        el::{self, Align, El, Justify, PointerPhase, col, icon, row, text, token},
        icons::Icon,
    },
    parts,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Place {
    pub size: u8,
    origin: Option<(i32, i32)>,
}
impl Default for Place {
    fn default() -> Self {
        Self {
            size: 1,
            origin: None,
        }
    }
}
type Bounds = (i32, i32, i32, i32);
fn locate(
    work: Bounds,
    (w, h): (i32, i32),
    margin: i32,
    p: Option<(i32, i32)>,
    advance: bool,
) -> Bounds {
    let (x0, y0) = (work.0 + margin, work.1 + margin);
    let (x1, y1) = ((work.2 - margin - w).max(x0), (work.3 - margin - h).max(y0));
    let (x, y) = p.unwrap_or((x1, y1));
    let (x, y) = if advance {
        match (x > (x0 + x1) / 2, y > (y0 + y1) / 2) {
            (false, false) => (x1, y0),
            (true, false) => (x1, y1),
            (true, true) => (x0, y1),
            (false, true) => (x0, y0),
        }
    } else {
        let snap = |v: i32, a: i32, b: i32| {
            if v.saturating_sub(a) < margin * 2 {
                a
            } else if b.saturating_sub(v) < margin * 2 {
                b
            } else {
                v
            }
        };
        (snap(x, x0, x1), snap(y, y0, y1))
    };
    (x, y, w, h)
}
impl Media {
    pub fn place_mini(&mut self, advance: bool) {
        let Some((x, y, w, h)) = self.window.placed() else {
            return;
        };
        let p = self.store.mini.origin;
        let (cx, cy) = p.unwrap_or((x + w / 2, y + h / 2));
        let work = glaze_app::glaze_ui::screen_at(cx, cy).work;
        let scale = self.window.scale().max(1.);
        let margin = (16. * scale) as i32;
        let (width, height) = match self.store.mini.size {
            0 => (382., 76.),
            2 => (392., 664.),
            _ if self.is_video_view() => {
                let shape = self.video_shape().unwrap_or(16. / 9.);
                // As much picture as a wide one has, in its own shape.
                let width = (416. * 234. * shape).sqrt().clamp(240., 480.);
                (width, (width / shape).clamp(140., 520.))
            }
            _ => (416., 194.),
        };
        let size = (
            (width * scale) as i32,
            ((height * scale) as i32)
                .min(work.3 - work.1 - 2 * margin)
                .max(76),
        );
        let p = p.map(|(px, py)| {
            let right = self.pip && (work.2 - x - w - margin).abs() <= 2;
            let bottom = self.pip && (work.3 - y - h - margin).abs() <= 2;
            (
                if right { work.2 - size.0 - margin } else { px },
                if bottom { work.3 - size.1 - margin } else { py },
            )
        });
        let bounds = locate(work, size, margin, p, advance);
        self.window.place(bounds);
        self.store.mini.origin = Some((bounds.0, bounds.1));
        self.save_settings();
    }
    pub fn remember_mini(&mut self) {
        if let Some((x, y, _, _)) = self.window.placed() {
            self.store.mini.origin = Some((x, y));
            self.save_settings();
        }
    }
    pub fn cycle_mini(&mut self) {
        self.remember_mini();
        self.store.mini.size = (self.store.mini.size + 1) % 3;
        self.place_mini(false);
    }
    pub fn next_corner(&mut self) {
        self.remember_mini();
        self.place_mini(true);
    }
}
pub fn drag() -> El<Media> {
    row()
        .key("mini-drag")
        .cursor(Cursor::Grab)
        .align(Align::Center)
        .gap(8.)
        .grow(1.)
        .min_w(0.)
        .on_pointer(|m: &mut Media, e, _| {
            let Some((x, y, w, h)) = m.window.placed() else {
                return false;
            };
            let factor = m.window.scale();
            match e.phase {
                PointerPhase::Move => m.window.place((
                    x + ((e.at.x - e.origin.x) * factor) as i32,
                    y + ((e.at.y - e.origin.y) * factor) as i32,
                    w,
                    h,
                )),
                PointerPhase::Up | PointerPhase::Cancel => {
                    m.remember_mini();
                    m.place_mini(false);
                }
                _ => return false,
            }
            true
        })
}
pub fn resize() -> El<Media> {
    parts::tool(Icon::Resize, "Change size (Shift+I)", Media::cycle_mini).size(28.)
}
fn back() -> El<Media> {
    parts::tool(icons::PIP, "Return to full window (Esc)", Media::toggle_pip).size(28.)
}
fn close() -> El<Media> {
    parts::tool(Icon::Close, "Close", |m: &mut Media| {
        if m.may_close() {
            m.window.close();
        }
    })
    .size(28.)
}
fn play(m: &Media) -> El<Media> {
    parts::tool(
        if m.playing { Icon::Pause } else { Icon::Play },
        if m.playing {
            "Pause (Space)"
        } else {
            "Play (Space)"
        },
        Media::toggle_play,
    )
    .size(38.)
    .radius(19.)
    .fill(token::ACCENT)
    .color(token::ON_ACCENT)
}
pub fn view(m: &Media) -> El<Media> {
    let (w, h) = m.window.size();
    let Some(track) = m.queue.current_track() else {
        return col();
    };
    let art = |side: f32| {
        track
            .cover
            .as_ref()
            .or(m.fixture_frame.as_ref().filter(|_| m.is_video_view()))
            .map_or_else(
                || {
                    row()
                        .fill(token::WELL)
                        .justify(Justify::Center)
                        .align(Align::Center)
                        .child(
                            icon(if m.is_video_view() {
                                Icon::Video
                            } else {
                                Icon::Music
                            })
                            .color(token::SECONDARY),
                        )
                },
                |img| el::image(img.clone()),
            )
            .size(side)
            .radius(9.)
    };
    let names = || {
        col()
            .min_w(0.)
            .grow(1.)
            .gap(2.)
            .child(text(track.title.clone()).font(TextRole::Headline))
            .child(
                text(track.subtitle())
                    .font(TextRole::Footnote)
                    .color(token::SECONDARY),
            )
    };
    let next = || parts::tool(Icon::Next, "Next (N)", |m: &mut Media| m.next_track(true)).size(30.);
    if h < 140. || m.store.mini.size == 0 {
        return row()
            .pad_x(12.)
            .gap(5.)
            .align(Align::Center)
            .radius(38.)
            .fill(token::WELL)
            .child(drag().child(art(44.)).child(names()))
            .child(play(m))
            .child(next())
            .child(resize())
            .child(back())
            .child(close());
    }
    let tall = m.store.mini.size == 2 && h > 375.;
    let header = row()
        .h(36.)
        .align(Align::Center)
        .child(
            drag()
                .child(icon(Icon::Grip).size(14.).color(token::TERTIARY))
                .child(
                    text("Now playing")
                        .font(TextRole::Footnote)
                        .color(token::SECONDARY),
                ),
        )
        .child(resize())
        .child(back())
        .child(close());
    let mut content = col().pad_x(14.).gap(5.).child(header);
    if tall {
        let side = (h - 390.).clamp(100., 228.);
        let media = if m.uses_live_underlay() {
            el::native("video").w_full().h(w * 9. / 16.)
        } else if m.is_video_view() {
            m.fixture_frame
                .as_ref()
                .map_or_else(col, |im| el::image(im.clone()).w_full().h(w * 9. / 16.))
        } else {
            art(side)
        };
        content = content
            .child(col().align(Align::Center).child(media))
            .child(row().h(48.).align(Align::Center).child(names()));
    } else {
        content = content.child(
            row()
                .h(58.)
                .gap(12.)
                .align(Align::Center)
                .child(art(58.))
                .child(names()),
        );
    }
    content = content.child(seek_track_only(m)).child(
        row()
            .h(44.)
            .align(Align::Center)
            .justify(Justify::Center)
            .gap(16.)
            .child(parts::tool(
                Icon::Previous,
                "Previous (P)",
                Media::prev_track,
            ))
            .child(play(m))
            .child(next()),
    );
    let mut root = col().child(content);
    if tall {
        root = root.child(queue_panel(m, w).h(0.).grow(1.));
    }
    root
}
#[test]
fn snaps_with_negative_monitor_offsets() {
    assert_eq!(
        locate(
            (-1920, 0, 0, 1080),
            (400, 200),
            16,
            Some((-1919, 890)),
            false
        ),
        (-1904, 864, 400, 200)
    );
    assert_eq!(
        locate((0, 0, 1920, 1080), (400, 200), 16, None, true),
        (16, 864, 400, 200)
    );
}
