//! Keyboard layouts: unified header, installed layouts in a scrollable grouped card with
//! type-to-filter, the foreground app's active layout checked; choosing one asks that app's
//! window to switch (`WM_INPUTLANGCHANGEREQUEST`).

use std::time::Instant;

use glaze_bars::flyouts::language::{self, Layout};
use glaze_bars::system;
use glaze_ui::icons::Icon;
use glaze_ui::layout::Stack;
use glaze_ui::{Accessory, HitId, Lead, ListRow, Rect, Scroll};

use super::filter::TypeFilter;
use super::kit::{CARD_INSET, Kit, footer, header, row_separator};
use super::{Cx, Effect, LIST, Panel};

const SETTINGS: HitId = 1;
const CLEAR_FILTER: HitId = 2;

thread_local! {
    /// The layouts when the panel last closed (the UI thread's).
    static LAST: std::cell::RefCell<(Vec<Layout>, Option<String>)> =
        const { std::cell::RefCell::new((Vec::new(), None)) };
}

impl Drop for Language {
    fn drop(&mut self) {
        let last = (std::mem::take(&mut self.layouts), self.current.take());
        LAST.with_borrow_mut(|l| *l = last);
    }
}

pub struct Language {
    layouts: Vec<Layout>,
    current: Option<String>,
    /// The app in front when it opened (before the flyout took the focus).
    window: isize,
    filter: TypeFilter,
    scroll: Scroll,
}

impl Language {
    pub fn new(cx: &mut Cx) -> Self {
        let window = cx.bars.external_foreground();
        let (layouts, current) = LAST.with_borrow(Clone::clone);
        let mut lang = Self::with(layouts, current, window);
        lang.scroll = Scroll::new(&cx.look.theme().motion);
        lang
    }

    pub fn with(layouts: Vec<Layout>, current: Option<String>, window: isize) -> Self {
        Self {
            layouts,
            current,
            window,
            filter: TypeFilter::default(),
            scroll: Scroll::default(),
        }
    }
}

impl Panel for Language {
    fn width(&self) -> f32 {
        320.0
    }

    fn view(&self, kit: &mut Kit) {
        kit.frame(|f, area| {
            let c = f.theme.color;
            let gap = f.px(8.0);
            let mut column = Stack::column(area, gap);
            header(f, &mut column, "Keyboard", false, &[]);
            self.filter.view(f, &mut column, CLEAR_FILTER);

            let footer_h = f.px(9.0) + f.px(f.theme.metrics.row_single) + gap;
            if self.layouts.is_empty() {
                let h = f.empty(
                    column.rest(),
                    Some(Icon::Keyboard),
                    "No keyboard layouts",
                    None,
                );
                column.next(h);
            } else {
                let visible: Vec<(usize, &Layout)> = self
                    .layouts
                    .iter()
                    .enumerate()
                    .filter(|(_, l)| {
                        self.filter.matches(&l.language)
                            || self.filter.matches(&l.layout)
                            || self.filter.matches(&l.short)
                    })
                    .collect();
                if visible.is_empty() {
                    let h = f.empty(
                        column.rest(),
                        Some(Icon::Search),
                        "No matching layouts",
                        Some("Press Escape to clear the filter."),
                    );
                    column.next(h);
                } else {
                    let row_h = f.px(f.theme.metrics.row);
                    let inset = f.px(CARD_INSET);
                    let content = visible.len() as f32 * row_h + 2.0 * inset;
                    let room = (column.rest().height() - footer_h).max(row_h + 2.0 * inset);
                    let viewport = column.next(content.min(room));
                    let width = viewport.width();
                    f.scroll(viewport, &self.scroll, Instant::now(), |f, at| {
                        let card = Rect::new(at.x, at.y, width, content);
                        f.fill(card, f.px(f.theme.radius.card), c.card);
                        let inner = card.inflate(-inset);
                        let mut list = Stack::column(inner, 0.0);
                        for (pos, &(idx, layout)) in visible.iter().enumerate() {
                            let rect = list.next(row_h);
                            if pos > 0 {
                                row_separator(f, inner, rect.top);
                            }
                            let current = self.current.as_deref() == Some(layout.id.as_str());
                            let accessory = if current {
                                Accessory::Check
                            } else if !layout.short.is_empty() {
                                Accessory::Text(&layout.short)
                            } else {
                                Accessory::None
                            };
                            let row = ListRow {
                                id: LIST + idx as HitId,
                                lead: Lead::Badge(Icon::Keyboard, current),
                                title: &layout.language,
                                subtitle: Some(&layout.layout),
                                accessory,
                                selected: false,
                                enabled: true,
                            };
                            f.row(&row, rect);
                        }
                        content
                    });
                }
            }
            footer(f, &mut column, SETTINGS, "Language settings");
            area.top + column.used()
        });
    }

    fn opened(&mut self, _: &mut Cx) -> bool {
        self.layouts = language::layouts();
        self.current = language::current(Some(self.window));
        true
    }

    fn activate(&mut self, id: HitId, _: &mut Cx) -> Effect {
        if id == CLEAR_FILTER {
            self.filter.clear();
            self.scroll.reset();
            return Effect::Redraw;
        }
        if id == SETTINGS {
            system::open("ms-settings:regionlanguage".into());
            return Effect::Close;
        }
        let Some(layout) = id
            .checked_sub(LIST)
            .and_then(|i| self.layouts.get(i as usize))
        else {
            return Effect::None;
        };
        if let Err(e) = language::switch(self.window, &layout.id) {
            log::warn!("language: {e}");
        }
        Effect::Close
    }

    fn wheel(&mut self, _: Option<HitId>, delta: i16, cx: &mut Cx) -> Effect {
        if self.scroll.wheel(delta, cx.scale, Instant::now()) {
            Effect::Redraw
        } else {
            Effect::None
        }
    }

    fn key(&mut self, key: u16, _: &mut Cx) -> Option<Effect> {
        use windows::Win32::UI::Input::KeyboardAndMouse::{VK_NEXT, VK_PRIOR};
        if key == VK_NEXT.0 || key == VK_PRIOR.0 {
            self.scroll.page(key == VK_NEXT.0, Instant::now());
            return Some(Effect::Redraw);
        }
        if self.filter.on_key(key) {
            self.scroll.reset();
            return Some(Effect::Redraw);
        }
        None
    }

    fn tick(&mut self, now: Instant, _: &mut Cx) -> (bool, Option<Instant>) {
        self.scroll.tick(now)
    }
}
