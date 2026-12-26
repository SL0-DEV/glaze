use glaze_bars::flyouts::clipboard;
use glaze_ui::Ui;

use super::*;
use crate::bars::OpenWindow;
use crate::flyouts::look::Look;

/// Launchers for these tests and the golden images: nothing in them comes from this PC.
impl Launcher {
    pub fn field_rect(s: f32) -> Rect {
        view::field_rects(s, Self::WIDTH).1
    }

    pub fn with(apps: Vec<App>, query: &str) -> Self {
        let mut launcher = Self::blank(Self::WIDTH, Self::field_rect(1.0));
        launcher.apps = item::apps(apps).into_iter().map(Rc::new).collect();
        launcher.own = item::commands(|_| true).into_iter().chain(item::settings(true)).map(Rc::new).collect();
        launcher.query = query.into();
        launcher.before = 1;
        launcher.rates = Some(Rates::of(&[("USD", 1.0), ("EUR", 0.92), ("GBP", 0.79), ("EGP", 48.5)]));
        launcher.answer = answer::evaluate(query, launcher.rates.as_ref());
        launcher.list = launcher.listed();
        launcher
    }

    pub fn typed_in(mut self, field: TextField) -> Self {
        self.field = Some(field);
        self
    }

    /// With the first six apps pinned.
    pub fn pinned(mut self) -> Self {
        self.config.layout = LauncherLayout::Win11;
        self.pinned = self.apps.iter().take(6).cloned().collect();
        self.list = self.listed();
        self
    }

    pub fn asking(mut self, asked: Option<Asked>) -> Self {
        self.provider = Some("Claude");
        self.asked = asked;
        self.list = self.listed();
        self
    }

    pub fn in_scope(mut self, scope: Scope) -> Self {
        self.scope = scope;
        self.fill_emoji();
        self.list = self.listed();
        self
    }

    pub fn clips(mut self, clips: clipboard::History, details: Details) -> Self {
        self.clips = Some(clips);
        self.details = Some(("clip:0".into(), Some(details)));
        self.in_scope(Scope::Clipboard)
    }

    pub fn marked(mut self, clips: &[usize]) -> Self {
        for clip in clips {
            self.mark(*clip);
        }
        self
    }

    pub fn windows(mut self, windows: &[(&str, &str)]) -> Self {
        let open = |(i, (title, app)): (usize, &(&str, &str))| OpenWindow { hwnd: i as isize + 1, title: (*title).into(), app: (*app).into(), icon: None };
        self.windows = windows.iter().enumerate().map(|w| Rc::new(item::window(&open(w)))).collect();
        self.list = self.listed();
        self
    }

    /// With window layouts, each with the names of its apps.
    pub fn layouts(mut self, layouts: &[(&str, &[&str])]) -> Self {
        use glaze_bars::layouts::{Kept, Layout};
        let kept = |app: &&str| Kept { name: (*app).into(), ..Default::default() };
        let layouts: Vec<_> = layouts.iter().map(|(name, apps)| Layout { name: (*name).into(), windows: apps.iter().map(kept).collect() }).collect();
        self.own.extend(item::layouts(&layouts).into_iter().map(Rc::new));
        self.in_scope(Scope::Windows)
    }

    /// With the chosen result's actions open.
    pub fn acting(mut self) -> Self {
        self.show_actions(0);
        self
    }

    fn names(&self) -> Vec<&str> {
        self.list.items.iter().map(|item| item.name.as_str()).collect()
    }

    fn chosen_name(&self) -> &str {
        &self.list.items[self.chosen].name
    }
}

fn app(name: &str) -> App {
    App { id: name.into(), name: name.into(), path: format!(r"C:\Apps\{name}.exe"), icon: None, keywords: vec![], packaged: false }
}

fn apps(names: &[&str]) -> Vec<App> {
    names.iter().map(|name| app(name)).collect()
}

/// The names found among apps alone.
fn found(names: &[&str], history: &History, query: &str) -> Vec<String> {
    let mut launcher = Launcher::with(apps(names), "");
    launcher.history = history.clone();
    launcher.ranked(&launcher.apps, query).iter().map(|item| item.name.clone()).collect()
}

fn draw(ui: &mut Ui, launcher: &Launcher) -> (glaze_ui::DisplayList, (u32, u32)) {
    crate::flyouts::build(launcher, &mut ui.text, &Look::default(), 1.0, 1000.0, (None, None, None), false)
}

#[test]
fn typos_initials_and_word_starts_find_the_intended_app() {
    let names = ["Discord", "Visual Studio Code", "Chrome", "Calculator", "Disk Cleanup", "Google Calendar", "Encoder"];
    for (query, expected) in [
        ("dipcord", "Discord"),
        ("dicsord", "Discord"),
        ("vsc", "Visual Studio Code"),
        ("vi co", "Visual Studio Code"),
        ("code", "Visual Studio Code"),
        ("chrme", "Chrome"),
        ("cal", "Calculator"),
        // Typed with the keyboard still on Arabic.
        ("ؤاقخةث", "Chrome"),
    ] {
        assert_eq!(found(&names, &History::default(), query).first().map(String::as_str), Some(expected), "{query}");
    }
    assert!(found(&names, &History::default(), "xyz").is_empty());
}

#[test]
fn a_choice_is_learned_for_its_text_and_never_beats_a_name_typed_in_full() {
    let names = ["Mail", "Maps", "Discord"];
    let mut history = History::default();
    assert_eq!(found(&names, &history, "ma")[0], "Mail");
    history.learn("ma", "Maps", 1);
    assert_eq!(found(&names, &history, "ma")[0], "Maps");
    assert_eq!(found(&names, &history, "m")[0], "Maps", "for the letters on the way there too");
    assert_eq!(found(&names, &history, "mail")[0], "Mail");
    history.name("Discord", "ma");
    assert_eq!(found(&names, &history, "ma")[0], "Discord", "a short name says exactly what is meant");
    history.forget("Maps");
    history.hidden.push("Discord".into());
    assert_eq!(found(&names, &history, "ma"), ["Mail", "Maps"]);
}

#[test]
fn a_file_with_that_name_goes_before_an_app_a_typo_away() {
    let mut launcher = Launcher::with(apps(&["Snipping Tool", "Discord"]), "shopping");
    assert_eq!(launcher.names()[0], "Snipping Tool", "before the files were searched");
    launcher.files = Some(vec![Rc::new(item::file("C:\\Shopping list.txt", "Shopping list.txt", false))]);
    launcher.list = launcher.listed();
    assert_eq!(launcher.names()[..2], ["Shopping list.txt", "Snipping Tool"]);
    launcher.history.learn("shopping", &launcher.apps[0].id.clone(), 1);
    launcher.list = launcher.listed();
    assert_eq!(launcher.names()[0], "Snipping Tool", "chosen for it before");
}

#[test]
fn everything_is_found_from_one_field() {
    let launcher = |query: &str| Launcher::with(apps(&["Maps", "Notepad"]), query).windows(&[("Budget 2026 - Excel", "Excel")]);
    for (query, first) in [
        ("budget", "Budget 2026"),
        ("islamic calendar", "Hijri calendar"),
        ("lock", "Lock"),
        ("nord", "Nord"),
        ("left half", "Left half"),
        ("volume 40", "Set the volume to 40%"),
    ] {
        let launcher = launcher(query);
        assert_eq!(launcher.names().first().map(|n| n.to_lowercase()), Some(first.to_lowercase()), "{query}: {:?}", launcher.names());
    }
    let sum = launcher("2 + 2 * 3");
    assert_eq!((sum.names()[0], sum.list.items[0].verb()), ("8", "Copy"));
    let money = launcher("100 usd to eur");
    assert!(money.names()[0].contains("92"), "{:?}", money.names());
    let emoji = launcher(":rocket").in_scope(Scope::All);
    assert_eq!(emoji.names()[0], "Rocket");
    // Nothing is said to be missing, or sent to the web, before the files were searched.
    let mut waiting = launcher("quarterly numbers");
    waiting.searched = false;
    waiting.config.web = glaze_bars::config::WebSearch::Duckduckgo;
    assert!(waiting.listed().items.is_empty());
    waiting.searched = true;
    assert_eq!(waiting.listed().items[0].group(), Group::Elsewhere);
    // While the drives are read for the first time, the footer says how far that is.
    waiting.config.files = true;
    let reading = glaze_index::Progress::Reading { drive: "D:".into(), files: 412_000, total: None };
    for (index, note) in [(Some(reading), Some("Reading drive D: · 412,000 files so far")), (Some(glaze_index::Progress::Ready), None), (None, None)] {
        waiting.index = index;
        assert_eq!(waiting.index_note().as_deref(), note);
    }
}

#[test]
fn what_the_guide_says_can_be_asked_is_answered() {
    let guide = include_str!("../../../../../docs/launcher.md");
    let table = guide.split("| Typed | Answer |").nth(1).unwrap().split("\n\n").next().unwrap();
    let typed: Vec<_> = table.lines().filter_map(|row| row.split('|').nth(1)).flat_map(|cell| cell.split('`').skip(1).step_by(2)).collect();
    assert!(typed.len() > 10);
    for query in typed {
        assert!(Launcher::with(vec![], query).answer.is_some(), "{query}");
    }
}

#[test]
fn what_the_guide_says_can_be_kept_is_and_searches_stay_searches() {
    let guide = include_str!("../../../../../docs/launcher.md");
    let table = guide.split("| Typed | Kept |").nth(1).unwrap().split("\n\n").next().unwrap();
    let typed: Vec<_> = table.lines().filter_map(|row| row.split('|').nth(1)).flat_map(|cell| cell.split('`').skip(1).step_by(2)).collect();
    assert!(typed.len() >= 8);
    let kept = |item: &Rc<Item>| matches!(item.run, Run::Plan(_));
    for query in typed {
        assert!(kept(&Launcher::with(vec![], query).list.items[0]), "{query}");
    }
    // A day alone may be a name: what is found comes first.
    let friday = Launcher::with(apps(&["Black Friday Deals"]), "black friday");
    assert_eq!(friday.names()[0], "Black Friday Deals");
    assert!(kept(friday.list.items.last().unwrap()));
    assert!(!Launcher::with(vec![], "5pm london in cairo").list.items.iter().any(kept), "an answer is no plan");
}

#[test]
fn the_tabs_narrow_to_one_kind_and_skip_files_that_are_off() {
    let mut launcher = Launcher::with(apps(&["Maps", "Mail"]), "ma");
    assert!(launcher.tabs().all(|tab| tab != Scope::Files));
    launcher.config.files = true;
    launcher.files = Some(vec![Rc::new(item::file(r"C:\maths.pdf", "maths.pdf", false))]);
    let launcher = launcher.in_scope(Scope::Files);
    assert_eq!(launcher.names(), ["maths.pdf"]);
    let launcher = launcher.in_scope(Scope::Apps);
    assert_eq!(launcher.names(), ["Mail", "Maps"]);
    let mut launcher = launcher.in_scope(Scope::All);
    assert_eq!(launcher.next_tab(1), Scope::Apps);
    assert_eq!(launcher.next_tab(-1), Scope::Themes);
    launcher.query.clear();
    let themes = launcher.in_scope(Scope::Themes);
    assert_eq!(themes.list.items.len(), glaze_config::themes::THEMES.len());
}

#[test]
fn arrows_keep_the_column_and_go_around() {
    let mut list = List::default();
    let some = |n: usize| (0..n).map(|i| Rc::new(item::file(&i.to_string(), &i.to_string(), false)));
    list.add("Tiles", Cells::Tiles, some(8));
    list.add("Rows", Cells::Rows, some(3));
    // Six tiles in a row.
    let step = |at: usize, step: Step| list.step(at, step, 756.0, 1.0);
    assert_eq!((step(1, Step::Down), step(4, Step::Down), step(7, Step::Down)), (7, 7, 8));
    assert_eq!((step(8, Step::Up), step(7, Step::Up), step(1, Step::Up)), (6, 1, 10));
    assert_eq!((step(10, Step::Down), step(0, Step::PageDown), step(10, Step::PageUp)), (0, 10, 0));
    assert_eq!((step(0, Step::Left), step(10, Step::Right)), (0, 10));
    let (top, bottom) = list.reach(8, 756.0, 1.0).unwrap();
    assert!(bottom - top > view::ROW, "a section's first row brings its title along");
}

#[test]
fn only_what_is_on_screen_is_drawn_and_the_size_never_changes() {
    let mut ui = Ui::new().unwrap();
    let many: Vec<_> = (0..250).map(|i| app(&format!("App {i:03}"))).collect();
    let mut launcher = Launcher::with(many, "").in_scope(Scope::Apps);
    let (first, size) = draw(&mut ui, &launcher);
    let shown = first.hits.iter().filter(|h| h.id >= LIST).count();
    assert!((5..20).contains(&shown), "{shown}");
    assert!(launcher.scroll.scroll_by(100_000.0, false, Instant::now()));
    let (last, _) = draw(&mut ui, &launcher);
    assert!(last.hits.iter().any(|h| h.id == LIST + 249) && last.hits.iter().all(|h| h.id != LIST));
    assert_eq!(draw(&mut ui, &Launcher::with(vec![], "zzzzzz")).1, size);
    launcher.point_at(LIST + 248);
    assert_eq!(launcher.chosen_name(), "App 248");
}

#[test]
fn a_click_beside_the_actions_closes_them_and_one_on_them_does_not_reach_the_results() {
    let mut ui = Ui::new().unwrap();
    let launcher = Launcher::with(apps(&["Maps", "Mail", "Magnify", "Mahjong", "Mastodon", "Matlab", "Max", "Maya"]), "ma").acting();
    let (list, _) = draw(&mut ui, &launcher);
    let run = list.hits.iter().find(|h| h.id == ACTION + 1).unwrap().rect.center();
    assert_eq!(list.hit_at(run).unwrap().id, ACTION + 1);
    assert_eq!(list.hit_at(glaze_ui::Point::new(40.0, 120.0)).unwrap().id, BESIDE);
    assert!(list.hits.iter().all(|h| h.id < LIST), "what is covered cannot be reached");
}

#[test]
fn what_lies_over_the_results_matches_its_golden_images() {
    let mut ui = Ui::new().unwrap();
    let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/flyouts");
    let names = ["Spotify", "Slack", "Steam", "Snipping Tool"];
    let actions = Launcher::with(apps(&names), "s").acting();
    let mut confirm = Launcher::with(apps(&names), "s");
    confirm.cover(Over::Confirm { question: "Restart now?".into(), detail: "Apps that are open may lose unsaved work.".into(), sure: Sure::ForceQuit(0) });
    let mut prompt = Launcher::with(apps(&names), "s");
    prompt.cover(Over::Prompt(Prompt::ShortName(prompt.list.items[0].clone())));
    for (name, launcher) in [("launcher-actions", actions), ("launcher-confirm", confirm), ("launcher-prompt", prompt)] {
        let (list, size) = draw(&mut ui, &launcher);
        let image = glaze_ui::render(&mut ui, &list, size.0, size.1).unwrap();
        glaze_ui::golden::check(&image, &golden.join(format!("{name}.png"))).unwrap();
    }
}

#[test]
fn shortcut_pins_share_indexed_icons_and_keep_their_launch_path() {
    let discord = App { id: "com.squirrel.Discord.Discord".into(), icon: Some("discord.png".into()), ..app("Discord") };
    let known: Vec<_> = item::apps(vec![discord.clone()]).into_iter().map(Rc::new).collect();
    let pin = Pinned { path: r"C:\TaskBar\Discord.lnk".into(), name: None };
    let described = glaze_bars::icons::Described { aumid: Some(discord.id.clone()), ..Default::default() };
    let resolved = item::pin(&pin, &known, Some(&described));
    assert_eq!((&resolved.id, resolved.picture(), &resolved.name), (&discord.id, Some("discord.png"), &discord.name));
    assert_eq!(resolved.app().unwrap().0, pin.path);
    let custom = item::pin(&pin, &[], Some(&glaze_bars::icons::Described { icon: Some("shortcut.png".into()), ..Default::default() }));
    assert_eq!(custom.picture(), Some("shortcut.png"));
}

#[test]
#[ignore = "times the search over this PC's own apps"]
fn search_timing() {
    let apps = index::parse_cache(&std::fs::read_to_string(files::local("apps.json").unwrap()).unwrap()).unwrap();
    for query in ["c", "vsc", "dipcord", "100 usd to eur"] {
        let mut launcher = Launcher::with(apps.clone(), query);
        let mut samples: Vec<_> = (0..101)
            .map(|_| {
                let start = Instant::now();
                launcher.list = launcher.listed();
                start.elapsed()
            })
            .collect();
        samples.sort();
        eprintln!("{} apps, {query}: median {:?}, p95 {:?}", apps.len(), samples[50], samples[95]);
    }
}

#[test]
fn clips_are_chosen_in_the_order_they_are_pasted() {
    let entry = |kind: clipboard::Kind, text: &str, styled| clipboard::Entry { kind, text: text.into(), image: None, styled, at: None };
    let clips = clipboard::History {
        enabled: true,
        entries: vec![
            entry(clipboard::Kind::Text, "name", true),
            entry(clipboard::Kind::Link, "https://a.example/?utm_source=x&id=1", false),
            entry(clipboard::Kind::Image, "Image", false),
            entry(clipboard::Kind::Text, "plain", false),
        ],
    };
    let mut launcher = Launcher::with(vec![], "").clips(clips, Details::default()).marked(&[1, 0, 2, 0]);
    // Choosing one again takes it out.
    assert_eq!(launcher.marks, [1, 2]);
    assert!(!launcher.joins(), "a picture can't join a text");
    launcher.mark(2);
    launcher.mark(0);
    assert!(launcher.marks == [1, 0] && launcher.joins());
    let names = |at: usize| launcher.actions(&launcher.list.items[at]).into_iter().map(|a| a.name).collect::<Vec<_>>();
    assert_eq!(names(0)[1..3], ["Paste as plain text", "Leave out"]);
    assert_eq!(names(1)[1..3], ["Paste without trackers", "Leave out"]);
    assert_eq!(names(3)[1], "Choose several");
}
