//! The song that plays and its buttons, as a card: quick settings and the home panel show the same.

use std::cell::RefCell;
use std::sync::Arc;

use glaze_integrations::media::Action as Control;
use glaze_integrations::{Action, Data, Lease, Provider};
use glaze_ui::icons::Icon;
use glaze_ui::layout::{Align, Stack};
use glaze_ui::{Frame, HitId, Image, Op, TextRole};

use super::kit::header_button;
use super::{Cx, data_image};

/// Clear of the panels' own ids.
const PREVIOUS: HitId = 9001;
const TOGGLE: HitId = 9002;
const NEXT: HitId = 9003;
/// Design px.
const HEIGHT: f32 = 68.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub progress: Option<f32>,
    pub artwork_src: Option<String>,
}

pub struct Player {
    /// Held only while the panel is open.
    lease: Option<Lease>,
    revision: u64,
    card: Option<Card>,
    artwork: Option<Arc<Image>>,
}

thread_local! {
    /// What played when a panel last closed: a new one's first frame has its final layout.
    static LAST: RefCell<(Option<Card>, Option<Arc<Image>>)> = RefCell::default();
}

impl Drop for Player {
    fn drop(&mut self) {
        LAST.set((self.card.take(), self.artwork.take()));
    }
}

impl Player {
    pub fn follow(cx: &mut Cx) -> Self {
        let (card, artwork) = LAST.with_borrow(Clone::clone);
        let lease = crate::integrations::acquire(Provider::Media).ok();
        let mut player = Self { lease, revision: u64::MAX, card, artwork };
        player.sync(cx);
        player
    }

    /// One that only shows `card` (tests).
    #[cfg(test)]
    pub fn showing(card: Option<Card>) -> Self {
        Self { lease: None, revision: 0, card, artwork: None }
    }

    /// Takes in what the player last said. Whether that changed the card.
    pub fn sync(&mut self, cx: &mut Cx) -> bool {
        let Some(lease) = &self.lease else { return false };
        let snapshot = lease.snapshot();
        if snapshot.revision == self.revision {
            return false;
        }
        self.revision = snapshot.revision;
        let next = match snapshot.data {
            // Not looked yet: what played when the panel last closed most likely still does.
            None => return false,
            Some(Data::Media(m)) if !m.title.is_empty() || !m.artist.is_empty() => {
                let progress = match (m.position_ms, m.duration_ms) {
                    (Some(at), Some(of)) if of > 0 => Some((at.max(0) as f32 / of as f32).clamp(0.0, 1.0)),
                    _ => None,
                };
                Some(Card {
                    title: if m.title.is_empty() { m.app_id.clone() } else { m.title },
                    artist: if m.artist.is_empty() { m.app_id } else { m.artist },
                    playing: m.playing,
                    progress,
                    artwork_src: m.artwork,
                })
            }
            _ => None,
        };
        let source = |card: &Option<Card>| card.as_ref().and_then(|c| c.artwork_src.clone());
        let picture = source(&next);
        if source(&self.card) != picture {
            self.artwork = picture.and_then(|src| decode_artwork(cx, &src));
        }
        let changed = self.card != next;
        self.card = next;
        changed
    }

    /// Whether `id` was one of its buttons.
    pub fn activate(&self, id: HitId) -> bool {
        let control = match id {
            PREVIOUS => Control::Previous,
            TOGGLE => Control::Toggle,
            NEXT => Control::Next,
            _ => return false,
        };
        if let Some(lease) = &self.lease {
            let _ = lease.action(Action::Media(control));
        }
        true
    }

    /// The song and its buttons, from `column`; nothing when none is there.
    pub fn draw(&self, f: &mut Frame, column: &mut Stack) {
        let Some(media) = &self.card else { return };
        let rect = column.next(f.px(HEIGHT));
        let c = f.theme.color;
        let inner = f.card(rect);
        let art_size = inner.height().min(f.px(44.0));
        let (art_slot, rest) = inner.take_left(art_size, f.px(10.0));
        let art_rect = art_slot.place(art_size, art_size, Align::Center, Align::Center);
        let art_radius = f.px(f.theme.radius.small + 2.0);
        if let Some(image) = &self.artwork {
            f.push(Op::RoundedImage {
                rect: art_rect,
                image: image.clone(),
                opacity: 1.0,
                source: None,
                radius: art_radius,
            });
        } else {
            f.fill(art_rect, art_radius, c.accent);
            f.icon(art_rect, Icon::Music, 20.0, c.on_accent);
        }
        // Transport controls at the right: Previous, Play/Pause (filled), Next.
        let (next_r, rest) = rest.take_right(f.px(26.0), f.px(2.0));
        let (toggle_r, rest) = rest.take_right(f.px(32.0), f.px(2.0));
        let (prev_r, info) = rest.take_right(f.px(26.0), f.px(8.0));
        header_button(f, PREVIOUS, prev_r, Icon::Previous, 26.0, "Previous track", false, true);
        f.icon_button(
            TOGGLE,
            toggle_r,
            if media.playing { Icon::Pause } else { Icon::Play },
            32.0,
            if media.playing { "Pause" } else { "Play" },
            true,
        );
        header_button(f, NEXT, next_r, Icon::Next, 26.0, "Next track", false, true);
        // Track title, artist, and optional progress bar.
        let (title_r, below) = info.take_top(f.line(TextRole::Headline), f.px(1.0));
        f.text_in(title_r, &media.title, TextRole::Headline, c.label, Align::Start);
        let (artist_r, prog_area) = below.take_top(f.line(TextRole::Footnote), f.px(4.0));
        f.text_in(artist_r, &media.artist, TextRole::Footnote, c.secondary, Align::Start);
        if let Some(progress) = media.progress
            && prog_area.height() >= f.px(3.0)
        {
            let bar = prog_area.place(prog_area.width(), f.px(3.0), Align::Start, Align::Center);
            f.progress(bar, progress, None);
        }
    }
}

/// Decodes a `data:image/...;base64,...` URI or file path into a `glaze_ui::Image`.
fn decode_artwork(cx: &mut Cx, src: &str) -> Option<Arc<Image>> {
    if src.starts_with("data:") { data_image(cx.ui, src, (96, 96)) } else { cx.image(Some(src)) }
}
