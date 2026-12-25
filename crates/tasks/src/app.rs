use crate::{
    action::{self, Action},
    fixture,
    glaze::{Edit, Measurement, Reading},
    indexing::{self, Plan},
    kernel::{self, Adapter, Kernel},
    performance::History,
    rows::{self, AppHistory, Column, GroupKind, Page, Table},
    sample::{Id, Sample, Sampler, Task},
    services::{self, Service, Verb},
    slow::{self, BootReport},
    startup::{self, Startup},
    view,
};
use anyhow::Result;
use glaze_app::{
    Handle, Model, Pool, Window,
    glaze_ui::{
        Image, dialog,
        el::{El, VirtualRows},
    },
    picture,
};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Default, Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct Prefs {
    pub rail_wide: bool,
}

fn prefs_path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("glaze/tasks.json"))
}

fn load_prefs_from(path: &Path) -> Prefs {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save_prefs_to(path: &Path, prefs: &Prefs) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(bytes) = serde_json::to_vec(prefs) {
        let _ = std::fs::write(path, bytes);
    }
}

pub enum Message {
    Journal(Result<bool>),
    Sample(u64, Result<Arc<Sample>>),
    Services(u64, Result<Vec<Service>>),
    Startup(u64, Result<Vec<Startup>>),
    Boot(BootReport),
    Kernel(Kernel),
    /// A program's icon, and what it calls itself.
    Icon(String, Option<Arc<Image>>, Option<Arc<str>>),
    Done(Result<Effect>),
    Dump(Task, PathBuf),
    Program(String),
    Folder(PathBuf),
}
pub enum Effect {
    Matches(String, HashSet<Id>),
    Note(String),
    Refresh,
    Review(Prompt),
    Saved(Option<String>),
    Index(bool, Result<()>),
    Roster(Vec<Service>),
    Closed(Vec<Task>),
}
pub enum Prompt {
    Mode(Verb, String),
    About(crate::about::About),
    Restart(Task),
    Freeze(Task),
    Close(Vec<Task>),
    Affinity(Task, usize, usize),
    Columns,
    Ended(String, String),
    Priority,
    Run,
    End(Vec<Task>),
    EndTree(Vec<Task>),
    Index(Plan),
    Efficiency(Edit),
    /// Turn this display adapter off, or on again.
    Adapter(Adapter, bool),
}
#[derive(Default)]
pub struct Run {
    pub exe: String,
    pub args: String,
    pub admin: bool,
}
pub const ROW_HEIGHT: f32 = 28.;

pub struct App {
    pub window: Window,
    handle: Handle<Message>,
    pub fixture: bool,
    pub page: Page,
    previous_page: Page,
    pub rail_wide: bool,
    pub columns: [Option<Vec<Column>>; 2],
    pub table: Table,
    pub rows: VirtualRows,
    pub sample: Arc<Sample>,
    pub history: History,
    pub app_history: AppHistory,
    pub boot_report: Option<BootReport>,
    /// What the kernel holds, since What's slow was opened.
    pub kernel: Option<Kernel>,
    pub boot_loading: bool,
    pub device: String,
    pub small: bool,
    previous_size: Option<(i32, i32, i32, i32)>,
    pub cores: bool,
    pub services: Vec<Service>,
    pub startup: Vec<Startup>,
    pub menu: Option<(f32, f32)>,
    pub prompt: Option<Prompt>,
    pub run: Run,
    pub paused: bool,
    pub visible: bool,
    pub busy: bool,
    pub loading: bool,
    pub notice: String,
    pub reports: Vec<Reading>,
    pub measurement: Option<Measurement>,
    pub history_id: Option<String>,
    pub restore: bool,
    pub tick: u64,
    pub due: Instant,
    version: u64,
    pending: bool,
    typeahead: (String, Instant),
    sampler: Pool<Option<(u64, bool, Option<usize>)>>,
    icons: RefCell<HashMap<String, Option<Arc<Image>>>>,
    images: Pool<String>,
    pub requested: HashSet<Id>,
    host: Option<Service>,
}
impl App {
    pub fn new(args: &[String], handle: Handle<Message>) -> Result<Self> {
        let fixture = args.iter().any(|a| a == "--fixture");
        let sampler = Pool::new(&handle, "tasks-sample", 1, |job, h| {
            // PDH handles and the reusable system buffer stay on their single worker.
            thread_local! {static SAMPLER:RefCell<Option<Sampler>>=const{RefCell::new(None)};}
            SAMPLER.with_borrow_mut(|slot| match job {
                Some((v, perf, gpu)) => h.send(Message::Sample(
                    v,
                    slot.get_or_insert_with(Sampler::default).read(perf, gpu),
                )),
                None => *slot = None,
            });
        });
        let images = Pool::new(&handle, "tasks-icons", 1, |path: String, h| {
            let image = picture::icon(path.as_ref(), 32).map(Arc::new);
            let name = crate::startup::program_name(&path).map(Arc::from);
            h.send(Message::Icon(path, image, name));
        });
        let rail_wide = if fixture {
            args.iter().any(|a| a == "--rail-wide")
        } else {
            args.iter().any(|a| a == "--rail-wide")
                || prefs_path().is_some_and(|p| load_prefs_from(&p).rail_wide)
        };
        let mut app = Self {
            window: Window::default(),
            handle,
            fixture,
            page: Page::Processes,
            previous_page: Page::Processes,
            rail_wide,
            columns: Default::default(),
            table: Table::default(),
            rows: VirtualRows::new(ROW_HEIGHT),
            sample: Arc::default(),
            history: History::default(),
            app_history: AppHistory::default(),
            boot_report: None,
            kernel: None,
            boot_loading: false,
            device: "CPU".into(),
            small: false,
            previous_size: None,
            cores: false,
            services: vec![],
            startup: vec![],
            menu: None,
            prompt: None,
            run: Run::default(),
            paused: false,
            visible: true,
            busy: false,
            loading: true,
            notice: String::new(),
            reports: vec![],
            measurement: None,
            history_id: None,
            restore: false,
            tick: 0,
            due: Instant::now(),
            version: 0,
            pending: false,
            typeahead: (String::new(), Instant::now()),
            sampler,
            images,
            icons: Default::default(),
            requested: Default::default(),
            host: None,
        };
        if fixture {
            for i in 0..60 {
                let mut s = fixture::sample(i);
                if args.iter().any(|a| a == "--empty") {
                    s.tasks.clear()
                }
                if args.iter().any(|a| a == "--one") {
                    s.tasks.truncate(1)
                }
                app.history.record(&s, 1740000000 + i as u64);
                app.app_history.update(&s);
                app.sample = Arc::new(s);
            }
            app.history.fill(&fixture::record(1740000000));
            app.boot_report = Some(fixture::boot_report());
        }
        app.opened(args);
        Ok(app)
    }

    pub fn toggle_rail(&mut self) {
        self.rail_wide = !self.rail_wide;
        if !self.fixture
            && !self.window.is_headless()
            && let Some(path) = prefs_path()
        {
            save_prefs_to(
                &path,
                &Prefs {
                    rail_wide: self.rail_wide,
                },
            );
        }
    }

    pub fn icon(&self, path: &str) -> Option<Arc<Image>> {
        if self.fixture || !self.visible || path.as_bytes().get(1) != Some(&b':') {
            return None;
        }
        let mut icons = self.icons.borrow_mut();
        if let Some(image) = icons.get(path) {
            return image.clone();
        }
        icons.insert(path.into(), None);
        self.images.push(path.to_string());
        None
    }

    pub fn storage(&mut self, path: String) {
        self.work(move || {
            std::process::Command::new(std::env::current_exe()?.with_file_name("glaze-files.exe"))
                .arg(format!("storage:{path}"))
                .spawn()?;
            Ok(Effect::Refresh)
        });
    }

    pub fn open_page(&mut self, url: &'static str) {
        self.work(move || {
            glaze_desktop::opening::open("open", url, None, None)?;
            Ok(Effect::Refresh)
        });
    }

    pub fn inspect_task(&mut self, id: Id) {
        if self.sample.tasks.iter().any(|t| t.id == id) {
            self.go(Page::Details);
            let key = format!("pid-{}-{}", id.0, id.1);
            self.table.selected = Some(key.clone());
            self.rows.reveal(key);
        } else {
            self.notice = format!("Process {} has exited.", id.0);
        }
    }

    pub fn go_to_details(&mut self) {
        let Some(row) = self.table.selected() else {
            return;
        };
        let id = self.sample.tasks[row.index()].id;
        self.inspect_task(id);
    }

    pub fn inspect_history(&mut self, p: &crate::performance::Program) {
        if self.sample.tasks.iter().any(|t| t.id == p.id) {
            self.go(Page::Details);
            self.filter(&p.id.0.to_string());
            self.table.matches = Some(HashSet::from([p.id]));
            self.arrange(false);
            let key = format!("pid-{}-{}", p.id.0, p.id.1);
            self.table.selected = Some(key.clone());
            self.rows.reveal(key);
        } else {
            self.prompt = Some(Prompt::Ended(
                p.name.clone(),
                format!("PID {} · {}", p.id.0, p.status(self.history.last())),
            ));
        }
    }

    pub fn toggle_small(&mut self) {
        if !self.small {
            self.previous_page = self.page;
            self.small = true;
            self.menu = None;
            self.prompt = None;
            if !self.window.is_maximized()
                && let Some((x, y, w, h)) = self.window.placed()
            {
                self.previous_size = Some((x, y, w, h));
                let scale = self.window.scale();
                self.window
                    .place((x, y, (360. * scale) as i32, (440. * scale) as i32));
            }
            self.refresh();
        } else {
            let target = self.previous_page;
            self.go(target);
        }
    }

    pub fn open_device_full(&mut self, device: String) {
        self.device = device;
        self.go(Page::Performance);
    }

    pub fn go(&mut self, page: Page) {
        self.history.reset();
        if self.small {
            self.small = false;
            if let Some(bounds) = self.previous_size.take() {
                self.window.place(bounds);
            } else if let Some((x, y, _, _)) = self.window.placed() {
                let scale = self.window.scale();
                self.window
                    .place((x, y, (1120. * scale) as i32, (740. * scale) as i32));
            }
        }
        self.version += 1;
        self.pending = false;
        self.sampler.keep(0);
        self.page = page;
        self.menu = None;
        self.measurement = None;
        self.notice.clear();
        self.host = None;
        self.prompt = None;
        self.table = Table::default();
        self.rows = VirtualRows::new(ROW_HEIGHT);
        match page {
            Page::Processes | Page::Details | Page::Users | Page::Glaze => {
                self.table.sort(Column::Memory);
            }
            Page::AppHistory => {
                self.table.sort(Column::CpuTime);
            }
            _ => {}
        }
        self.services = vec![];
        self.startup = vec![];
        if !page.process() {
            self.icons.borrow_mut().clear();
            self.images.keep(0);
        }
        if page == Page::Glaze && !self.fixture {
            self.handle.spawn("tasks-journal", |h| {
                h.send(Message::Journal(
                    indexing::journal().map(|path| path.exists()),
                ))
            });
        }
        if matches!(page, Page::Slow | Page::Startup) && self.boot_report.is_none() {
            self.load_boot_report();
        }
        self.loading =
            self.sample.tasks.is_empty() || matches!(page, Page::Startup | Page::Services);
        self.arrange(false);
        self.refresh();
    }

    pub fn load_boot_report(&mut self) {
        if self.fixture {
            self.boot_report = Some(fixture::boot_report());
            self.kernel = Some(fixture::kernel());
            self.boot_loading = false;
            return;
        }
        if self.boot_loading {
            return;
        }
        self.boot_loading = true;
        self.handle.spawn("tasks-kernel", |h| {
            h.send(Message::Kernel(kernel::read()));
        });
        self.handle.spawn("tasks-boot", |h| {
            h.send(Message::Boot(slow::read_boot_report()));
        });
    }

    pub fn clear_app_history(&mut self) {
        self.app_history.clear(&self.sample);
        self.arrange(false);
        self.notice = "App history reset for this session.".into();
    }

    /// What a running program calls itself, else its file's name. Windows' own parts share names
    /// like "Host Process", so they keep their files'.
    pub fn own_name(&self, id: Id, file: &str) -> String {
        let task = self.sample.tasks.iter().find(|t| t.id == id && t.info.session != 0 && !t.info.windows);
        task.and_then(|t| self.table.names.get(&t.info.path)).map_or_else(|| file.to_owned(), |name| name.to_string())
    }

    pub fn arrange(&mut self, freeze: bool) {
        // With its icon comes a program's name, which rows out of sight are sorted by too.
        if self.page == Page::Processes {
            for task in self.sample.tasks.iter().filter(|t| t.info.session != 0 && !t.info.windows) {
                self.icon(&task.info.path);
            }
        }
        self.table.arrange(
            self.page,
            &self.sample,
            &self.services,
            &self.startup,
            &self.app_history,
            freeze,
        );
        self.rows
            .set_keys(self.table.rows.iter().map(|r| r.key.clone()));
        if self.table.selected.is_none() {
            self.menu = None
        }
    }

    pub fn lookup(&mut self, query: &str) {
        let q = query.trim().trim_matches('"');
        if !matches!(self.page, Page::Processes | Page::Details)
            || !(q.starts_with(':') || q.starts_with("port:") || q.as_bytes().get(1) == Some(&b':'))
        {
            return;
        }
        let snapshot = self.sample.clone();
        let key = self.table.query.clone();
        let q = q.to_string();
        self.work(move || Ok(Effect::Matches(key, crate::lookup::lookup(&q, &snapshot)?)));
    }
    pub fn filter(&mut self, q: &str) {
        self.host = None;
        if self.table.matches.take().is_some() {
            self.notice.clear()
        }
        self.table.query = q.into();
        self.table.selected = None;
        self.arrange(false);
        if let Some(first) = self.table.rows.iter().find(|r| r.selectable()) {
            self.rows.reveal(first.key.clone());
        }
    }
    pub fn jump_char(&mut self, c: char) -> Option<String> {
        let now = Instant::now();
        let fresh = now.duration_since(self.typeahead.1) > Duration::from_millis(900);
        let lower = c.to_ascii_lowercase();
        let cycle = !fresh
            && self.typeahead.0.chars().count() == 1
            && self.typeahead.0.chars().next() == Some(lower);
        if fresh {
            self.typeahead.0.clear();
            self.typeahead.0.push(lower);
        } else if !cycle {
            self.typeahead.0.push(lower);
        }
        self.typeahead.1 = now;
        let found = self.table.jump_to(&self.typeahead.0, cycle).or_else(|| {
            if self.typeahead.0.len() > 1 {
                self.typeahead.0.clear();
                self.typeahead.0.push(lower);
                self.table.jump_to(&self.typeahead.0, false)
            } else {
                None
            }
        });
        if let Some(key) = &found {
            self.rows.reveal(key.clone());
        }
        found
    }

    pub fn toggle(&mut self, id: Id) {
        if !self.table.expanded.remove(&id) {
            self.table.expanded.insert(id);
        }
        self.arrange(true);
    }

    pub fn toggle_group(&mut self, group: GroupKind) {
        if !self.table.collapsed_groups.remove(&group) {
            self.table.collapsed_groups.insert(group);
        }
        self.arrange(true);
    }

    pub fn pause(&mut self) {
        self.paused = !self.paused;
        self.suspend();
        if !self.paused {
            self.refresh();
        }
    }
    fn suspend(&mut self) {
        self.version += 1;
        self.pending = false;
        self.measurement = None;
        self.sampler.keep(0);
    }
    pub fn interval(&self) -> Option<Duration> {
        if !self.visible || self.fixture || self.paused {
            return None;
        }
        Some(Duration::from_secs(1))
    }
    pub fn refresh(&mut self) {
        if self.fixture {
            if self.page == Page::Services {
                self.services = fixture::services();
            }
            if self.page == Page::Startup {
                self.startup = fixture::startup();
            }
            if matches!(self.page, Page::Slow | Page::Startup) && self.boot_report.is_none() {
                self.boot_report = Some(fixture::boot_report());
            }
            self.loading = false;
            self.arrange(false);
            return;
        }
        if !self.visible || self.pending {
            return;
        }
        self.pending = true;
        let v = self.version;
        self.tick += 1;
        self.due = Instant::now() + self.interval().unwrap_or_default();
        let perf = self.small || self.page == Page::Performance;
        let gpu = if self.page == Page::Performance && !self.small {
            self.device
                .strip_prefix("GPU ")
                .and_then(|n| n.parse().ok())
        } else {
            None
        };
        self.sampler.push(Some((v, perf, gpu)));
        match self.page {
            Page::Startup => self.handle.spawn("tasks-startup", move |h| {
                h.send(Message::Startup(v, startup::list()))
            }),
            Page::Services => self.handle.spawn("tasks-services", move |h| {
                h.send(Message::Services(v, services::list(true)))
            }),
            Page::Slow => {
                if self.boot_report.is_none() {
                    self.load_boot_report();
                }
            }
            _ => {}
        }
    }
    pub fn timer(&mut self) {
        if self.pending {
            self.tick += 1;
            self.due = Instant::now() + Duration::from_secs(1);
        } else if matches!(self.page, Page::Services | Page::Startup)
            && !(self.page == Page::Services && self.tick.is_multiple_of(10))
        {
            self.pending = true;
            self.tick += 1;
            self.due = Instant::now() + Duration::from_secs(1);
            self.sampler.push(Some((self.version, false, None)));
        } else {
            self.refresh();
        }
    }
    fn work(&mut self, f: impl FnOnce() -> Result<Effect> + Send + 'static) {
        self.menu = None;
        if self.fixture {
            self.notice = "Preview only".into();
            return;
        }
        if self.busy {
            return;
        }
        self.busy = true;
        self.notice.clear();
        self.handle.spawn("tasks-action", move |h| {
            use windows::Win32::System::Com::{
                COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
            };
            // SAFETY: shell operations such as Properties require an STA on this fresh worker.
            let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
            h.send(Message::Done(f()));
            if com {
                // SAFETY: balance only a successful initialization.
                unsafe {
                    CoUninitialize();
                }
            }
        });
    }

    pub fn about(&mut self) {
        let Some(row) = self.table.selected() else {
            return;
        };
        let task = row.task(&self.sample);
        if self.fixture {
            self.prompt = Some(Prompt::About(crate::about::About {
                name: task.info.name.clone(),
                folder: r"C:\Apps".into(),
                publisher: "Canvas Software".into(),
                signature: "Verified locally",
                provider: None,
                answer: String::new(),
            }));
        } else {
            self.work(move || {
                Ok(Effect::Review(Prompt::About(crate::about::About::read(
                    &task,
                ))))
            });
        }
    }
    pub fn ask(&mut self) {
        if let Some(Prompt::About(mut info)) = self.prompt.take() {
            self.work(move || {
                info.ask()?;
                Ok(Effect::Review(Prompt::About(info)))
            });
        }
    }
    pub fn affinity(&mut self) {
        let Some(row) = self.table.selected() else {
            return;
        };
        let task = row.task(&self.sample);
        self.work(move || {
            let (current, all) = action::affinity(&task)?;
            Ok(Effect::Review(Prompt::Affinity(task, current, all)))
        });
    }
    pub fn dump(&mut self) {
        if self.fixture {
            return;
        }
        let Some(row) = self.table.selected() else {
            return;
        };
        let task = row.task(&self.sample);
        let h = self.handle.clone();
        self.window.modal(move |_| {
            if let Some(path) = dialog::save_file(
                "Save diagnostic dump",
                None,
                &format!("process-{}.dmp", task.id.0),
            ) {
                h.send(Message::Dump(task, path));
            }
        })
    }
    pub fn act(&mut self, action: Action) {
        let Some(r) = self.table.selected() else {
            return;
        };
        let t = r.task(&self.sample);
        self.work(move || Ok(Effect::Note(action::perform(&t, action)?)));
    }
    /// Whether `program` keeps its full speed behind a busy app in front (docs/system.md,
    /// "Foreground first"). `None` while nothing is made to wait.
    pub fn never_waits(&self, program: &str) -> Option<bool> {
        if self.fixture {
            return Some(false);
        }
        let system = glaze_config::Config::load().ok()?.system;
        system.foreground_first.unwrap_or(true).then(|| system.never_waits(program))
    }
    pub fn toggle_never_waits(&mut self) {
        let Some(row) = self.table.selected() else {
            return;
        };
        let name = row.task(&self.sample).info.name.clone();
        self.work(move || {
            let mut config = glaze_config::Config::load()?;
            let never = !config.system.never_waits(&name);
            config.system.set_never_waits(&name, never);
            config.save()?;
            Ok(Effect::Note(if never {
                format!("{name} never waits for the app in front")
            } else {
                format!("{name} waits when the PC is full")
            }))
        });
    }
    pub fn ending(&self) -> bool {
        self.table
            .selected()
            .is_some_and(|r| self.requested.contains(&self.sample.tasks[r.index()].id))
    }
    pub fn can_end_selected(&self) -> bool {
        self.page.process()
            && self
                .table
                .selected()
                .is_some_and(|r| !self.sample.tasks[r.index()].info.protected)
    }
    pub fn end(&mut self, all: bool) {
        self.menu = None;
        let Some(row) = self.table.selected() else {
            return;
        };
        let tasks: Vec<_> = row
            .members
            .iter()
            .take(if all { usize::MAX } else { 1 })
            .map(|&i| self.sample.tasks[i].clone())
            .collect();
        self.end_tasks(tasks);
    }
    pub fn end_task_id(&mut self, id: Id) {
        if let Some(t) = self.sample.tasks.iter().find(|t| t.id == id).cloned() {
            self.end_tasks(vec![t]);
        }
    }
    fn end_tasks(&mut self, tasks: Vec<Task>) {
        let Some(t) = tasks.first() else {
            return;
        };
        if t.info.protected {
            self.notice = "Windows, another account or the Glaze desktop needs this one.".into();
            return;
        }
        // Without a window there is nobody to ask, so only the question here is left.
        if self.requested.contains(&t.id) || t.window.is_none() {
            self.prompt = Some(Prompt::End(tasks));
        } else if tasks.iter().any(action::unsaved) {
            self.prompt = Some(Prompt::Close(tasks))
        } else {
            self.close_tasks(tasks);
        }
    }
    pub fn end_tree(&mut self) {
        self.menu = None;
        let Some(row) = self.table.selected() else {
            return;
        };
        let root = &self.sample.tasks[row.index()];
        if root.info.protected {
            self.notice = "Windows, another account or the Glaze desktop needs this one.".into();
            return;
        }
        let tree: Vec<Task> = rows::descendants(&self.sample, root.id)
            .into_iter()
            .filter(|t| !t.info.protected)
            .collect();
        if tree.is_empty() {
            return;
        }
        self.prompt = Some(Prompt::EndTree(tree));
    }
    fn close_tasks(&mut self, tasks: Vec<Task>) {
        self.work(move || {
            for p in tasks.iter().filter(|p| p.window.is_some()) {
                action::perform(p, Action::Close)?;
            }
            Ok(Effect::Closed(tasks))
        });
    }
    pub fn change_service(&mut self, verb: Verb) {
        let Some(row) = self.table.selected() else {
            return;
        };
        let name = self.services[row.index()].name.clone();
        if matches!(verb, Verb::Automatic | Verb::Manual | Verb::Disabled) {
            self.prompt = Some(Prompt::Mode(verb, name));
            return;
        }
        self.work(move || {
            services::change(verb, &name)?;
            Ok(Effect::Refresh)
        });
    }
    pub fn toggle_startup(&mut self, i: usize) {
        let item = self.startup[i].clone();
        self.work(move || {
            item.toggle()?;
            Ok(Effect::Refresh)
        });
    }
    pub fn drill(&mut self) {
        let Some(row) = self.table.selected() else {
            return;
        };
        if self.page == Page::Users {
            let owner = row.title.clone();
            self.go(Page::Details);
            self.table.owner = Some(owner);
            self.arrange(false);
        } else if self.page == Page::Services {
            let service = self.services[row.index()].clone();
            if self.fixture {
                self.go(Page::Details);
                self.filter(&service.pid.to_string());
            } else {
                self.go(Page::Details);
                self.table.query = service.pid.to_string();
                self.host = Some(service);
                self.table.rows.clear();
                self.rows.set_keys(Vec::<String>::new());
            }
        }
    }
    pub fn measure(&mut self) {
        self.work(|| Ok(Effect::Roster(services::list(false)?)));
    }
    pub fn efficiency(&mut self, undo: bool) {
        let id = if undo { self.history_id.clone() } else { None };
        self.work(move || Ok(Effect::Review(Prompt::Efficiency(Edit::review(id)?))));
    }
    pub fn index(&mut self) {
        if self.restore {
            self.work(|| {
                Ok(Effect::Review(Prompt::Index(Plan::read(
                    &indexing::journal()?,
                )?)))
            });
        } else if !self.fixture {
            let h = self.handle.clone();
            self.window.modal(move |_| {
                if let Some(p) = dialog::pick_folder("Choose a build or cache folder", None) {
                    h.send(Message::Folder(p));
                }
            });
        }
    }
    pub fn browse(&mut self) {
        if self.fixture {
            return;
        }
        let h = self.handle.clone();
        self.window.modal(move |_| {
            if let Some(p) = dialog::pick_files("Choose a program", None, false).first() {
                h.send(Message::Program(p.display().to_string()));
            }
        });
    }
    pub fn confirm(&mut self) {
        match self.prompt.take() {
            Some(Prompt::Close(tasks)) => self.close_tasks(tasks),
            Some(Prompt::Mode(verb, name)) => self.work(move || {
                services::change(verb, &name)?;
                Ok(Effect::Refresh)
            }),
            Some(Prompt::Freeze(task)) => {
                self.work(move || Ok(Effect::Note(action::perform(&task, Action::Freeze(true))?)))
            }
            Some(Prompt::Adapter(adapter, on)) => self.work(move || {
                kernel::turn(&adapter, on)?;
                let done = if on { "is on again" } else { "is off. Restart Windows to get the memory back" };
                Ok(Effect::Note(format!("{} {done}.", adapter.name)))
            }),
            Some(Prompt::Restart(task)) => self.work(move || {
                action::restart(&task)?;
                Ok(Effect::Refresh)
            }),
            Some(Prompt::Affinity(task, mask, _)) => self.work(move || {
                Ok(Effect::Note(action::perform(
                    &task,
                    Action::Affinity(mask),
                )?))
            }),
            Some(Prompt::About(_)) => {}
            Some(Prompt::End(tasks)) => self.work(move || {
                action::end(&tasks)?;
                Ok(Effect::Refresh)
            }),
            Some(Prompt::EndTree(tasks)) => self.work(move || {
                action::end_tree(&tasks)?;
                Ok(Effect::Refresh)
            }),
            Some(Prompt::Index(plan)) => self.work(move || {
                let path = indexing::journal()?;
                let result = plan.apply(&path);
                // A partial rollback also leaves a journal that needs a Restore action.
                Ok(Effect::Index(path.exists(), result))
            }),
            Some(Prompt::Efficiency(edit)) => self.work(move || Ok(Effect::Saved(edit.apply()?))),
            Some(Prompt::Columns | Prompt::Priority | Prompt::Ended(..)) => {}
            Some(Prompt::Run) => {
                let r = std::mem::take(&mut self.run);
                self.work(move || {
                    action::run(&r.exe, &r.args, r.admin)?;
                    Ok(Effect::Refresh)
                });
            }
            None => {}
        }
    }
    fn receive(&mut self, message: Message) -> Result<()> {
        match message {
            Message::Sample(v, result) if v == self.version => {
                self.pending = false;
                if !matches!(self.page, Page::Services | Page::Startup) {
                    self.loading = false;
                }
                let sample = result?;
                if sample.cpu.unwrap_or_default() >= 90.
                    && self.sample.cpu.is_some_and(|v| v < 75.)
                    && self.notice.is_empty()
                {
                    self.notice =
                        "CPU just passed 90%. Open Performance to see which processes were busiest."
                            .into();
                }
                self.history.push(&sample);
                if let Some(record) = &sample.record {
                    self.history.fill(record);
                }
                self.app_history.update(&sample);
                if let Some(m) = &mut self.measurement
                    && let Some(report) = m.push(&sample)
                {
                    if self.reports.len() == 2 {
                        self.reports.clear()
                    }
                    self.reports.push(report);
                    self.measurement = None;
                }
                self.requested
                    .retain(|id| sample.tasks.iter().any(|t| t.id == *id));
                self.sample = sample;
                if let Some(service) = &self.host {
                    if let Some(p) = self.sample.tasks.iter().find(|p| service.hosts(p.id)) {
                        self.table.selected = Some(format!("pid-{}-{}", p.id.0, p.id.1));
                    } else {
                        self.table.query.clear();
                        self.host = None;
                        self.notice = "The service host has exited.".into();
                    }
                }
                if self.icons.borrow().len() > 128 {
                    let live: HashSet<_> = self.sample.tasks.iter().map(|t| &t.info.path).collect();
                    self.icons.borrow_mut().retain(|k, _| live.contains(k));
                }
                if !self.small && !matches!(self.page, Page::Performance | Page::Slow) {
                    self.arrange(
                        self.table.selected.is_some() || self.menu.is_some() || over_window(),
                    );
                }
            }
            Message::Services(v, r) if v == self.version => {
                self.loading = false;
                self.services = r?;
                self.arrange(self.table.selected.is_some() || self.menu.is_some() || over_window());
            }
            Message::Startup(v, r) if v == self.version => {
                self.loading = false;
                self.startup = r?;
                self.arrange(false);
            }
            Message::Boot(report) => {
                self.boot_loading = false;
                self.boot_report = Some(report);
            }
            Message::Kernel(now) => self.kernel = Some(now),
            Message::Icon(path, image, name) => {
                self.icons.borrow_mut().insert(path.clone(), image);
                if let Some(name) = name {
                    self.table.names.insert(path, name);
                    self.arrange(true);
                }
            }
            Message::Journal(exists) => self.restore = exists?,
            Message::Dump(task, path) => self.work(move || {
                action::dump(&task, &path)?;
                Ok(Effect::Note(format!("Saved {}", path.display())))
            }),
            Message::Program(file) => self.run.exe = file,
            Message::Folder(path) => {
                self.work(move || Ok(Effect::Review(Prompt::Index(indexing::review(path)?))))
            }
            Message::Done(r) => {
                self.busy = false;
                match r? {
                    Effect::Matches(q, ids) => {
                        if self.table.query == q && self.page.process() {
                            self.table.matches = Some(ids);
                            self.arrange(false);
                            self.notice =
                                "Snapshot of open files or TCP listeners. Press Enter to check again."
                                    .into();
                        }
                    }
                    Effect::Note(note) => self.notice = note,
                    Effect::Review(p) => self.prompt = Some(p),
                    Effect::Refresh => self.refresh(),
                    Effect::Saved(id) => {
                        self.history_id = id;
                        self.notice = "Settings saved".into();
                    }
                    Effect::Index(restore, result) => {
                        self.restore = restore;
                        result?;
                    }
                    Effect::Roster(roster)
                        if self.page == Page::Glaze && self.visible && !self.paused =>
                    {
                        self.measurement = Some(Measurement {
                            roster,
                            readings: vec![],
                            start: Instant::now(),
                        });
                    }
                    Effect::Roster(_) => {}
                    Effect::Closed(tasks) => {
                        self.requested.extend(tasks.iter().map(|p| p.id));
                        self.notice =
                            "Close requested. If the app stays open, you can force it to quit."
                                .into();
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
}
fn over_window() -> bool {
    use windows::Win32::{Foundation::POINT, UI::WindowsAndMessaging::*};
    let mut point = POINT::default();
    let mut pid = 0;
    // SAFETY: one hit test per sample. No pointer tracking or wakeups when the list is idle.
    unsafe {
        if GetCursorPos(&mut point).is_ok() {
            GetWindowThreadProcessId(WindowFromPoint(point), Some(&mut pid));
        }
    }
    pid == std::process::id()
}
impl Model for App {
    type Message = Message;
    fn window(&mut self) -> &mut Window {
        &mut self.window
    }
    fn view(&self) -> El<Self> {
        view::page(self)
    }
    fn message(&mut self, message: Message) {
        if let Err(e) = self.receive(message) {
            self.notice = glaze_app::explain(&e);
        }
    }
    fn resized(&mut self) {
        self.rows.invalidate();
    }
    fn shown(&mut self, visible: bool) {
        self.visible = visible;
        self.suspend();
        if !visible {
            self.sampler.push(None);
            self.images.keep(0);
            self.icons.borrow_mut().clear();
        }
        if visible && !self.paused {
            self.refresh();
        }
    }
    fn opened(&mut self, args: &[String]) {
        if let Some(pos) = args.iter().position(|a| a == "--device")
            && let Some(dev) = args.get(pos + 1)
        {
            self.device = dev.clone();
        }
        if args.iter().any(|a| a == "--cores") {
            self.cores = true;
        }
        if args.iter().any(|a| a == "--all") {
            self.history.range = crate::performance::RANGES.len() - 1;
        }
        if args.iter().any(|a| a == "--rail-wide") {
            self.rail_wide = true;
        }
        if args.iter().any(|a| a == "--small") {
            if !self.small {
                self.toggle_small();
            }
            return;
        }
        let target = args
            .iter()
            .position(|a| a == "--page")
            .and_then(|i| args.get(i + 1))
            .and_then(|name| Page::from_arg(name))
            .unwrap_or_else(|| {
                if args.iter().any(|a| a == "--performance") {
                    Page::Performance
                } else {
                    Page::Processes
                }
            });
        self.go(target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefs_round_trip_rail_width() {
        let dir = std::env::temp_dir().join(format!("glaze-tasks-prefs-{}", std::process::id()));
        let path = dir.join("tasks.json");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(load_prefs_from(&path), Prefs { rail_wide: false });
        save_prefs_to(&path, &Prefs { rail_wide: true });
        assert_eq!(load_prefs_from(&path), Prefs { rail_wide: true });
        let _ = std::fs::remove_dir_all(&dir);
    }
}
