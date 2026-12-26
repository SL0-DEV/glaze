//! A single aligned system snapshot. Only new process identities need an open handle.
use crate::{
    counters::Counters,
    hardware::{CpuInfo, MemoryInfo},
};
use anyhow::{Result, ensure};
use glaze_config::programs::Program;
use glaze_desktop::usage_record::{EVERY, Record};
use std::{collections::HashMap, sync::Arc, time::Instant};
use windows::{
    Win32::{
        Foundation::*,
        Security::*,
        System::{
            ProcessStatus::*,
            SystemInformation::*,
            Threading::*,
            WindowsProgramming::{
                SYSTEM_PROCESS_INFORMATION as Entry, SYSTEM_THREAD_INFORMATION as Thread,
            },
        },
        UI::WindowsAndMessaging::*,
    },
    core::{BOOL, PWSTR},
};

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(class: u32, data: *mut u8, len: u32, used: *mut u32) -> i32;
    fn NtQueryInformationProcess(
        h: HANDLE,
        class: u32,
        data: *mut u8,
        len: u32,
        used: *mut u32,
    ) -> i32;
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Debug, Ord, PartialOrd)]
pub struct Id(pub u32, pub u64);

#[derive(Default, Debug, Clone)]
pub struct Info {
    pub name: String,
    pub name_lower: String,
    pub path: String,
    pub path_lower: String,
    pub user: String,
    pub command: String,
    pub session: u32,
    pub windows: bool,
    pub glaze: bool,
    /// Never offered for ending or tuning: another user's or session's process, one Windows
    /// keeps to itself, this app, or a part of the running Glaze desktop.
    pub protected: bool,
}
impl Info {
    pub fn name_lc(&self) -> std::borrow::Cow<'_, str> {
        if !self.name_lower.is_empty() || self.name.is_empty() {
            std::borrow::Cow::Borrowed(&self.name_lower)
        } else {
            std::borrow::Cow::Owned(self.name.to_lowercase())
        }
    }
    pub fn path_lc(&self) -> std::borrow::Cow<'_, str> {
        if !self.path_lower.is_empty() || self.path.is_empty() {
            std::borrow::Cow::Borrowed(&self.path_lower)
        } else {
            std::borrow::Cow::Owned(self.path.to_lowercase())
        }
    }
}

#[derive(Clone, Default, Debug)]
pub struct Task {
    pub id: Id,
    pub info: Arc<Info>,
    pub parent: u32,
    pub hung: bool,
    pub window: Option<(isize, String)>,
    pub threads: u32,
    pub handles: u32,
    pub suspended: bool,
    pub private: u64,
    pub ticks: u64,
    pub read: u64,
    pub written: u64,
    pub usage: Usage,
}
#[derive(Clone, Copy, Default, Debug)]
pub struct Usage {
    pub cpu: Option<f64>,
    pub memory: u64,
    pub io: Option<f64>,
    pub network: Option<f64>,
    pub gpu: Option<f64>,
}
impl Usage {
    pub fn add(&mut self, v: Self) {
        fn sum(a: Option<f64>, b: Option<f64>) -> Option<f64> {
            match (a, b) {
                (Some(a), Some(b)) => Some(a + b),
                _ => a.or(b),
            }
        }
        self.memory += v.memory;
        self.cpu = sum(self.cpu, v.cpu);
        self.io = sum(self.io, v.io);
        self.network = sum(self.network, v.network);
        self.gpu = sum(self.gpu, v.gpu).map(|v| v.min(100.));
    }
}
#[derive(Clone, Debug, Default)]
pub struct Sample {
    pub tasks: Vec<Task>,
    pub cpu: Option<f64>,
    pub cpu_info: Arc<CpuInfo>,
    pub memory_info: Arc<MemoryInfo>,
    pub physical: u64,
    pub free: u64,
    pub committed: u64,
    pub limit: u64,
    pub modified: Option<u64>,
    pub standby: Option<u64>,
    pub paged_pool: Option<u64>,
    pub nonpaged_pool: Option<u64>,
    pub cached: u64,
    pub uptime: u64,
    pub speed: f64,
    pub cores: Vec<f64>,
    pub devices: Vec<Device>,
    pub total: u64,
    pub idle: u64,
    /// What `glaze-core` recorded while nothing sampled here: with the first two samples and the
    /// first one after a pause.
    pub record: Option<Record>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Disk,
    Network,
    Gpu,
}
#[derive(Clone, Debug)]
pub struct Device {
    pub kind: Kind,
    pub name: String,
    pub model: String,
    pub full_name: String,
    pub value: f64,
    pub read: f64,
    pub write: f64,
    pub active: Option<f64>,
    pub response_ms: Option<f64>,
    pub queue: Option<f64>,
    pub capacity: Option<u64>,
    pub temp_c: Option<f64>,
    pub dedicated_used: Option<u64>,
    pub dedicated_total: Option<u64>,
    pub shared_used: Option<u64>,
    pub shared_total: Option<u64>,
    pub engines: Vec<(String, f64)>,
    pub facts: Vec<(String, String)>,
    pub volumes: Vec<(String, u64, u64)>,
}

pub struct Owned(pub HANDLE);
impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: sole owner of this kernel handle.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}
pub fn ticks(t: FILETIME) -> u64 {
    (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64
}

pub fn checked(id: Id, access: PROCESS_ACCESS_RIGHTS) -> Result<Owned> {
    ensure!(id.0 != 0 && id.1 != 0, "Process identity unavailable");
    // SAFETY: open by pid, compare creation time on the very handle returned.
    unsafe {
        let h = Owned(OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | access,
            false,
            id.0,
        )?);
        let [mut born, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
        GetProcessTimes(h.0, &mut born, &mut exit, &mut kernel, &mut user)?;
        ensure!(
            ticks(born) == id.1 && ticks(exit) == 0,
            "The process has exited"
        );
        Ok(h)
    }
}

fn owner(h: HANDLE) -> Option<String> {
    // SAFETY: the token, aligned TokenUser buffer and both output buffers live until lookup returns.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(h, TOKEN_QUERY, &mut token).ok()?;
        let token = Owned(token);
        let mut buf = [0u64; 128];
        GetTokenInformation(
            token.0,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            size_of_val(&buf) as u32,
            &mut 0,
        )
        .ok()?;
        let sid = (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let (mut name, mut domain) = ([0; 256], [0; 256]);
        let (mut n, mut d) = (256, 256);
        LookupAccountSidW(
            None,
            sid,
            Some(PWSTR(name.as_mut_ptr())),
            &mut n,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut d,
            &mut SID_NAME_USE::default(),
        )
        .ok()?;
        Some(format!(
            r"{}\{}",
            String::from_utf16_lossy(&domain[..d as usize]),
            String::from_utf16_lossy(&name[..n as usize])
        ))
    }
}

fn command(h: HANDLE) -> Option<String> {
    // ProcessCommandLineInformation returns a counted string in the supplied buffer.
    let mut buf = vec![0u64; 512];
    let mut used = 0;
    for _ in 0..2 {
        // SAFETY: bounded, aligned storage, decoded before it is freed.
        unsafe {
            if NtQueryInformationProcess(
                h,
                60,
                buf.as_mut_ptr().cast(),
                (buf.len() * 8) as u32,
                &mut used,
            ) >= 0
            {
                let s = &*buf.as_ptr().cast::<UNICODE_STRING>();
                return Some(counted(s));
            }
        }
        if used == 0 || used > 131072 {
            break;
        }
        buf.resize((used as usize).div_ceil(8), 0);
    }
    None
}

unsafe fn counted(s: &UNICODE_STRING) -> String {
    if s.Length == 0 {
        return String::new();
    }
    // SAFETY: callers supply a live Windows query buffer with this many UTF-16 bytes.
    String::from_utf16_lossy(unsafe {
        std::slice::from_raw_parts(s.Buffer.0, s.Length as usize / 2)
    })
}

pub fn path(h: HANDLE) -> Option<String> {
    let mut buf = [0u16; 2048];
    let mut len = buf.len() as u32;
    // SAFETY: writable buffer with length in WCHARs.
    unsafe {
        QueryFullProcessImageNameW(h, Default::default(), PWSTR(buf.as_mut_ptr()), &mut len)
            .ok()?;
    }
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}
/// The account this app runs as.
pub fn me() -> &'static str {
    static ME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    // SAFETY: the pseudo handle needs no closing.
    ME.get_or_init(|| owner(unsafe { GetCurrentProcess() }).unwrap_or_default())
}
pub fn owner_is_me(h: HANDLE) -> bool {
    !me().is_empty() && owner(h).as_deref() == Some(me())
}
/// Whether a program is a part of Windows, by where it is.
pub fn system_file(path: &str) -> bool {
    let mut buf = [0u16; 512];
    // SAFETY: query into a bounded local.
    let n = unsafe { GetWindowsDirectoryW(Some(&mut buf)) } as usize;
    n == 0
        || n >= buf.len()
        || path.is_empty()
        || path
            .to_lowercase()
            .starts_with(&(String::from_utf16_lossy(&buf[..n]).to_lowercase() + r"\"))
}
fn info(id: Id, name: String, session: u32) -> Info {
    let h = checked(id, Default::default()).ok();
    let path = h.as_ref().and_then(|h| path(h.0)).unwrap_or_default();
    let user = h
        .as_ref()
        .and_then(|h| owner(h.0))
        .unwrap_or_else(|| "Unavailable".into());
    let command = h.as_ref().and_then(|h| command(h.0)).unwrap_or_default();
    let glaze = name.to_ascii_lowercase().starts_with("glaze-")
        && (path.is_empty()
            || std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.to_owned()))
                .is_some_and(|dir| {
                    std::path::Path::new(&path)
                        .parent()
                        .is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(dir.as_os_str()))
                }));
    // Core brings back what runs the desktop. Glaze's own apps are apps like any other.
    let desktop = glaze
        && !Program::ALL
            .iter()
            .any(|app| name.eq_ignore_ascii_case(app.exe()));
    let protected = desktop
        || session == 0
        || path.is_empty()
        || me().is_empty()
        || user != me()
        || id.0 == std::process::id();
    let name_lower = name.to_lowercase();
    let path_lower = path.to_lowercase();
    Info {
        windows: system_file(&path),
        name,
        name_lower,
        user,
        path,
        path_lower,
        command,
        session,
        glaze,
        protected,
    }
}

type Windows = HashMap<u32, (isize, String)>;
pub fn windows() -> Windows {
    unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: EnumWindows calls synchronously with our map. Only copy a top-level caption.
        unsafe {
            let map = &mut *(data.0 as *mut Windows);
            let mut pid = 0;
            // Bars, widgets and floating tools have no button on the taskbar and make no app.
            let style = WINDOW_EX_STYLE(GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32);
            let tool = style.contains(WS_EX_TOOLWINDOW) && !style.contains(WS_EX_APPWINDOW);
            // Asking the desktop itself to close opens the Shut Down dialog.
            if !tool
                && IsWindowVisible(hwnd).as_bool()
                && hwnd != GetShellWindow()
                && GetWindow(hwnd, GW_OWNER).is_err()
                && GetWindowThreadProcessId(hwnd, Some(&mut pid)) != 0
                && !map.contains_key(&pid)
            {
                let mut title = [0; 512];
                let n = GetWindowTextW(hwnd, &mut title);
                if n > 0 {
                    map.insert(
                        pid,
                        (
                            hwnd.0 as isize,
                            String::from_utf16_lossy(&title[..n as usize]),
                        ),
                    );
                }
            }
        }
        true.into()
    }
    let mut map = Windows::new();
    // SAFETY: map remains exclusively available until enumeration ends.
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM((&raw mut map) as isize));
    }
    map
}

#[derive(Default)]
pub struct Sampler {
    buf: Vec<u64>,
    previous: Option<(Instant, Arc<Sample>)>,
    counters: Counters,
    /// Disks and graphics adapters have names from the second sample on.
    named: bool,
}
impl Sampler {
    pub fn read(&mut self, performance: bool, selected_gpu: Option<usize>) -> Result<Arc<Sample>> {
        let mut used = 0;
        if self.buf.is_empty() {
            self.buf.resize(2 << 17, 0);
        }
        loop {
            // SAFETY: SystemProcessInformation, aligned buffer with size in bytes.
            let status = unsafe {
                NtQuerySystemInformation(
                    5,
                    self.buf.as_mut_ptr().cast(),
                    (self.buf.len() * 8) as u32,
                    &mut used,
                )
            };
            if status >= 0 {
                break;
            }
            ensure!(
                status as u32 == 0xc0000004 && used < 128 << 20,
                "Windows process counters unavailable ({status:x})"
            );
            self.buf.resize((used as usize + 262144) / 8, 0);
        }
        let at = Instant::now();
        let mut s = Sample {
            cpu_info: CpuInfo::cached(),
            memory_info: MemoryInfo::cached(),
            ..Default::default()
        };
        let [mut idle, mut kernel, mut user] = [FILETIME::default(); 3];
        let mut mem = PERFORMANCE_INFORMATION::default();
        // SAFETY: local out parameters of the documented sizes.
        unsafe {
            GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user))?;
            GetPerformanceInfo(&mut mem, size_of_val(&mem) as u32)?;
            s.uptime = GetTickCount64() / 1000;
        }
        let bytes = |v: usize| (v * mem.PageSize) as u64;
        s.physical = bytes(mem.PhysicalTotal);
        s.free = bytes(mem.PhysicalAvailable);
        s.committed = bytes(mem.CommitTotal);
        s.limit = bytes(mem.CommitLimit);
        s.cached = bytes(mem.SystemCache);
        s.idle = ticks(idle);
        s.total = ticks(kernel) + ticks(user);
        let mut old = HashMap::new();
        let mut seconds = 0.;
        let mut delta = 0;
        if let Some((then, p)) = &self.previous {
            delta = s.total.saturating_sub(p.total);
            seconds = (at - *then).as_secs_f64();
            if delta > 0 {
                s.cpu = Some(
                    (100. - 100. * s.idle.saturating_sub(p.idle) as f64 / delta as f64)
                        .clamp(0., 100.),
                );
            }
            old.extend(p.tasks.iter().map(|p| (p.id, p)));
        }
        let mut apps = windows();
        let mut offset = 0;
        loop {
            ensure!(
                offset % 8 == 0 && offset + size_of::<Entry>() <= used as usize,
                "Incomplete process record"
            );
            // SAFETY: aligned record in the kernel snapshot. The name is owned by that same buffer.
            let e = unsafe { &*self.buf.as_ptr().add(offset / 8).cast::<Entry>() };
            // Windows SDK leaves WorkingSetPrivateSize, CreateTime, UserTime, KernelTime and I/O fields reserved.
            let time = |i: usize| u64::from_ne_bytes(e.Reserved1[i..i + 8].try_into().unwrap());
            let id = Id(e.UniqueProcessId.0 as u32, time(24));
            if id.0 != 0 {
                let prior = old.get(&id);
                let info = prior.map(|p| p.info.clone()).unwrap_or_else(|| {
                    // SAFETY: counted string from the current kernel snapshot.
                    let name = unsafe { counted(&e.ImageName) };
                    Arc::new(info(id, name, e.SessionId))
                });
                let ticks = time(32) + time(40);
                let (read, written) = (e.Reserved7[3] as u64, e.Reserved7[4] as u64);
                // Its own memory, as Windows' Task Manager counts it: what it shares would count
                // again for every program that has it. Where Windows doesn't say, all it holds.
                let own = match time(0) {
                    0 => e.WorkingSetSize as u64,
                    own => own,
                };
                let mut usage = Usage {
                    memory: own,
                    ..Default::default()
                };
                if let Some(p) = prior.filter(|_| delta > 0 && seconds > 0.) {
                    usage.cpu = Some(
                        (100. * ticks.saturating_sub(p.ticks) as f64 / delta as f64).min(100.),
                    );
                    usage.io = Some(
                        (read.saturating_sub(p.read) + written.saturating_sub(p.written)) as f64
                            / seconds,
                    );
                }
                let n = e.NumberOfThreads as usize;
                ensure!(
                    offset + size_of::<Entry>() + n * size_of::<Thread>() <= used as usize,
                    "Incomplete thread record"
                );
                // SAFETY: the thread array immediately follows the fixed-size header.
                let threads = unsafe {
                    std::slice::from_raw_parts((e as *const Entry).add(1).cast::<Thread>(), n)
                };
                let suspended = n > 0
                    && threads
                        .iter()
                        .all(|t| t.ThreadState == 5 && matches!(t.WaitReason, 5 | 12));
                s.tasks.push(Task {
                    id,
                    info,
                    parent: e.Reserved2 as u32,
                    // SAFETY: a nonblocking query of the enumerated window.
                    hung: apps
                        .get(&id.0)
                        .is_some_and(|w| unsafe { IsHungAppWindow(HWND(w.0 as _)).as_bool() }),
                    window: apps.remove(&id.0),
                    threads: e.NumberOfThreads,
                    handles: e.HandleCount,
                    suspended,
                    private: e.PrivatePageCount as u64,
                    ticks,
                    read,
                    written,
                    usage,
                });
            }
            if e.NextEntryOffset == 0 {
                break;
            }
            offset += e.NextEntryOffset as usize;
        }
        self.counters.update(&mut s, performance, selected_gpu);
        if !self.named || seconds > 3. * EVERY as f64 {
            self.named = s.cpu.is_some();
            s.record = self.counters.recorded(&s);
        }
        let s = Arc::new(s);
        self.previous = Some((at, s.clone()));
        Ok(s)
    }
}

#[test]
fn live_sample_uses_identity_and_rates() -> Result<()> {
    let mut sampler = Sampler::default();
    sampler.read(true, None)?;
    std::thread::sleep(std::time::Duration::from_millis(250));
    let s = sampler.read(true, None)?;
    assert!(s.physical > 0 && (0.0..=100.0).contains(&s.cpu.unwrap()));
    let me = s
        .tasks
        .iter()
        .find(|t| t.id.0 == std::process::id())
        .unwrap();
    println!(
        "Memory breakdown: {}, GPU metrics: {:?}",
        s.modified.is_some() && s.standby.is_some(),
        s.devices
            .iter()
            .filter(|d| d.kind == Kind::Gpu)
            .map(|d| d
                .facts
                .iter()
                .map(|(k, _)| k)
                .filter(|k| !k.contains('·'))
                .collect::<Vec<_>>())
            .collect::<Vec<_>>()
    );
    for (i, device) in s.devices.iter().filter(|d| d.kind == Kind::Gpu).enumerate() {
        let reading = sampler.read(true, Some(i))?;
        if let Some(gpu) = reading.devices.iter().find(|d| d.name == device.name) {
            println!(
                "{} fan available: {}",
                device.name,
                gpu.facts.iter().any(|(k, _)| k == "Fan")
            );
        }
    }
    assert!(me.usage.io.is_some());
    assert!(me.info.protected && !me.info.path.is_empty());
    assert!(me.info.user != "Unavailable");
    assert!(!me.info.command.is_empty());
    assert!(info(me.id, "glaze-tasks.exe".into(), me.info.session).glaze);
    assert!(checked(Id(me.id.0, me.id.1 + 1), Default::default()).is_err());
    println!(
        "{} processes, {} disks, {} interfaces, {} GPUs, {} cores",
        s.tasks.len(),
        s.devices.iter().filter(|d| d.kind == Kind::Disk).count(),
        s.devices.iter().filter(|d| d.kind == Kind::Network).count(),
        s.devices.iter().filter(|d| d.kind == Kind::Gpu).count(),
        s.cores.len()
    );
    Ok(())
}

#[test]
#[ignore = "60 second headless measurement"]
fn sample_cost() -> Result<()> {
    fn usage() -> Result<(u64, usize)> {
        let [mut born, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
        let mut mem = PROCESS_MEMORY_COUNTERS_EX::default();
        // SAFETY: own process, appropriately sized local outputs.
        unsafe {
            GetProcessTimes(
                GetCurrentProcess(),
                &mut born,
                &mut exit,
                &mut kernel,
                &mut user,
            )?;
            GetProcessMemoryInfo(
                GetCurrentProcess(),
                (&raw mut mem).cast(),
                size_of_val(&mem) as u32,
            )?;
        }
        Ok((ticks(kernel) + ticks(user), mem.PrivateUsage))
    }
    let start = Instant::now();
    let (cpu, base) = usage()?;
    let mut sampler = Sampler::default();
    let mut peak = base;
    let mut history = crate::performance::History::default();
    let mut table = crate::rows::Table::default();
    table.sort(crate::rows::Column::Memory);
    for i in 0..=60 {
        std::thread::sleep(std::time::Duration::from_secs(i).saturating_sub(start.elapsed()));
        let mut sample = sampler.read(false, None)?.as_ref().clone();
        let actual = sample.tasks.len();
        sample.tasks.resize_with(400, Task::default);
        for (index, t) in sample.tasks.iter_mut().enumerate().skip(actual) {
            t.id = Id(1_000_000 + index as u32, 1);
        }
        history.push(&sample);
        table.arrange(
            crate::rows::Page::Processes,
            &sample,
            &[],
            &[],
            &crate::rows::AppHistory::default(),
            true,
        );
        std::hint::black_box((&table, &history));
        let (now, private) = usage()?;
        peak = peak.max(private);
        if i == 60 {
            println!("{actual} sampled before normalizing");
            println!(
                "{} processes, {:.3} s, {:.1} ms CPU, {} private bytes, {} peak sampled, {} baseline",
                sample.tasks.len(),
                start.elapsed().as_secs_f64(),
                (now - cpu) as f64 / 10000.,
                private,
                peak,
                base
            );
        }
    }
    Ok(())
}
