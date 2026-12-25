//! Entirely invented data; fixture actions never reach Windows.
use crate::{
    hardware::{CpuInfo, MemoryInfo},
    kernel::{Adapter, Fix, Kernel, Leak, Part},
    sample::*,
    services::Service,
    slow::{AppDelay, BootReport, BootTiming},
    startup::Startup,
};
use glaze_desktop::usage_record::{EVERY, Points, Record};
use std::sync::Arc;

/// Five hours up to `end`, as `glaze-core` would have recorded them.
pub fn record(end: u64) -> Record {
    let line = |at: &[u64], seed: f32, base: f32, by: f32| -> Vec<f32> {
        at.iter()
            .map(|at| {
                let t = (end - at) as f32 / 240. + seed * 7.;
                let calm = (t * 0.31).sin() * 0.4 + (t * 1.7).sin() * 0.2 + (t * 5.3).sin() * 0.15;
                let busy = ((t * 0.11 + seed).sin() - 0.75).max(0.) * 7.;
                (base + by * (calm + busy)).max(base * 0.3)
            })
            .collect()
    };
    let points = |every: u64, at: Vec<u64>| Points {
        every,
        lines: [
            ("CPU", 1., 14., 11.),
            ("Memory", 2., 48., 6.),
            ("Disk 0 (C:)", 3., 6., 9.),
            ("Disk 1 (D:)", 4., 2., 3.),
            ("Wi-Fi", 5., 4e5, 6e5),
            ("send:Wi-Fi", 6., 9e4, 1e5),
            ("GPU 0", 7., 9., 14.),
        ]
        .into_iter()
        .map(|(name, seed, base, by)| (name.to_string(), line(&at, seed, base, by)))
        .collect(),
        at,
    };
    let hour = end - 3600;
    Record {
        recent: points(EVERY, (hour..end).step_by(EVERY as usize).collect()),
        minutes: points(60, (hour - 4 * 3600 + 30..hour).step_by(60).collect()),
    }
}

pub fn sample(frame: usize) -> Sample {
    let wave = |seed: usize| {
        let t = (frame + seed * 13) as f64;
        (t * 0.3).sin() * 0.28 + (t * 0.87).cos() * 0.17 + (t * 0.13).cos() * 0.28 + 0.85
    };
    let cpu_info = Arc::new(CpuInfo {
        name: "AMD Ryzen 7 7800X3D 8-Core Processor".into(),
        base_mhz: 4200,
        sockets: 1,
        cores: 8,
        logical: 16,
        virtualization: Some(true),
        l1_bytes: 512 << 10,
        l2_bytes: 8 << 20,
        l3_bytes: 96 << 20,
    });
    let memory_info = Arc::new(MemoryInfo {
        installed: 32 << 30,
        speed_mts: Some(6000),
        slots_used: Some(2),
        slots_total: Some(4),
        form_factor: Some("DIMM"),
        kind: Some("DDR5"),
    });
    let mut s = Sample {
        cpu: Some(22. * wave(1)),
        cpu_info,
        memory_info,
        physical: 32 << 30,
        free: (15. * wave(0).powf(0.15) * 1073741824.) as u64,
        committed: 22 << 30,
        limit: 48 << 30,
        standby: Some(6 << 30),
        modified: Some(512 << 20),
        paged_pool: Some(542 << 20),
        nonpaged_pool: Some(318 << 20),
        cached: 7 << 30,
        uptime: 134422,
        speed: 4270.,
        cores: (0..16).map(|i| (wave(i) * (12. + i as f64)).min(100.)).collect(),
        devices: vec![
            Device {
                kind: Kind::Disk,
                name: "Disk 0 (C:)".into(),
                model: "SSD (NVMe)".into(),
                full_name: "Samsung SSD 980 PRO 1TB".into(),
                value: wave(2) * 8e6,
                read: wave(2) * 6e6,
                write: wave(2) * 2e6,
                active: Some((wave(2) * 26.).clamp(4., 95.)),
                response_ms: Some(0.6),
                queue: Some(0.4),
                capacity: Some(953 << 30),
                temp_c: None,
                dedicated_used: None,
                dedicated_total: None,
                shared_used: None,
                shared_total: None,
                engines: vec![],
                facts: vec![
                    ("Active".into(), "31%".into()),
                    ("Response".into(), "0.6 ms".into()),
                    ("Queue length".into(), "0.4".into()),
                ],
                volumes: vec![(r"C:\".into(), 145 << 30, 953 << 30)],
            },
            Device {
                kind: Kind::Disk,
                name: "Disk 1 (D:)".into(),
                model: "HDD (SATA)".into(),
                full_name: "Seagate BarraCuda 2TB".into(),
                value: wave(3) * 1.4e6,
                read: wave(3) * 1.1e6,
                write: wave(3) * 3e5,
                active: Some((55. + wave(3) * 24.).clamp(30., 98.)),
                response_ms: Some(26.4),
                queue: Some(2.6),
                capacity: Some(1863 << 30),
                temp_c: None,
                dedicated_used: None,
                dedicated_total: None,
                shared_used: None,
                shared_total: None,
                engines: vec![],
                facts: vec![
                    ("Active".into(), "82%".into()),
                    ("Response".into(), "26.4 ms".into()),
                    ("Queue length".into(), "2.6".into()),
                ],
                volumes: vec![(r"D:\".into(), 310 << 30, 1863 << 30)],
            },
            Device {
                kind: Kind::Network,
                name: "Wi-Fi".into(),
                model: "Wi-Fi".into(),
                full_name: "Intel(R) Wi-Fi 6E AX210 160MHz".into(),
                value: wave(4) * 3e6,
                read: wave(4) * 2e6,
                write: wave(4) * 1e6,
                active: None,
                response_ms: None,
                queue: None,
                capacity: None,
                temp_c: None,
                dedicated_used: None,
                dedicated_total: None,
                shared_used: None,
                shared_total: None,
                engines: vec![],
                facts: vec![
                    ("Link speed".into(), "1.2 Gbps".into()),
                    ("IPv4 address".into(), "192.168.1.42".into()),
                    ("IPv6 address".into(), "fe80::210:a4ff:fe12:3456".into()),
                ],
                volumes: vec![],
            },
            Device {
                kind: Kind::Gpu,
                name: "GPU 0".into(),
                model: "NVIDIA GeForce RTX 4070".into(),
                full_name: "NVIDIA GeForce RTX 4070".into(),
                value: wave(5) * 34.,
                read: 0.,
                write: 0.,
                active: None,
                response_ms: None,
                queue: None,
                capacity: None,
                temp_c: Some(51.),
                dedicated_used: Some(3650 << 20),
                dedicated_total: Some(12 << 30),
                shared_used: Some(214 << 20),
                shared_total: Some(16 << 30),
                engines: vec![
                    ("3D".into(), (wave(5) * 28.).min(100.)),
                    ("Copy".into(), (wave(2) * 6.).min(100.)),
                    ("Video Decode".into(), (wave(4) * 9.).min(100.)),
                    ("Video Encode".into(), 0.0),
                ],
                facts: [
                    ("Temperature", "51 °C"),
                    ("Clock", "1840 MHz"),
                    ("Memory clock", "7001 MHz"),
                    ("Fan", "950 rpm"),
                    ("Dedicated", "3.6 GB"),
                    ("Shared", "214 MB"),
                ]
                .map(|(a, b)| (a.into(), b.into()))
                .into(),
                volumes: vec![],
            },
        ],
        ..Default::default()
    };
    for (i, (name, n, mb, cpu)) in [
        ("Orbit Browser", 9, 2180, 7.4),
        ("Canvas", 3, 1130, 3.8),
        ("Notes", 1, 107, 0.2),
        ("Studio", 4, 710, 4.2),
        ("Music", 2, 372, 1.3),
        ("Terminal", 1, 96, 0.1),
        ("Atlas Research Library and Document Workspace", 2, 274, 0.4),
        ("glaze-tasks", 1, 37, 0.1),
        ("glaze-wallpaper", 1, 108, 0.2),
        ("glaze-shell", 1, 49, 0.1),
        ("File indexer", 1, 152, 0.7),
        ("Audio service", 1, 19, 0.3),
        ("Local storage", 1, 47, 0.1),
    ]
    .into_iter()
    .enumerate()
    {
        for j in 0..n {
            let pid = 1024 + s.tasks.len() as u32 * 4;
            let exe_name = format!("{name}.exe");
            let path = format!(r"C:\Apps\{name}\{name}.exe");
            let glaze = name.starts_with("glaze-");
            let cpu_share = if j == 0 {
                cpu * 0.7 + cpu * 0.3 / n as f64
            } else {
                cpu * 0.3 / n as f64
            };
            // Realistic cumulative CPU ticks (100ns units) and I/O bytes for App History.
            let base_secs = ((15 - i.min(14)) as u64 * 42 + frame as u64) * (cpu_share.max(0.2) * 10.) as u64 / 10;
            let ticks = base_secs * 10_000_000;
            let read_bytes = ((mb as u64) << 18) / n + frame as u64 * 200_000;
            let write_bytes = ((mb as u64) << 16) / n + frame as u64 * 60_000;
            s.tasks.push(Task {
                id: Id(pid, 133631424000000000 + j),
                parent: if j > 0 { pid - j as u32 * 4 } else { 0 },
                hung: i == 1 && j == 0,
                window: (i < 8 && j == 0).then(|| (1, name.into())),
                info: Info {
                    name_lower: exe_name.to_lowercase(),
                    name: exe_name,
                    user: if i < 10 { "Alex" } else { "System" }.into(),
                    command: format!("\"{path}\" --profile default"),
                    path_lower: path.to_lowercase(),
                    path,
                    windows: i >= 10,
                    glaze,
                    session: 1,
                    protected: glaze || i >= 10,
                }
                .into(),
                threads: 12 + i as u32,
                handles: 172 + i as u32 * 24,
                ticks,
                read: read_bytes,
                written: write_bytes,
                usage: Usage {
                    memory: if j == 0 {
                        (mb << 19) + (mb << 19) / n
                    } else {
                        (mb << 19) / n
                    },
                    cpu: Some(cpu_share),
                    io: Some(if j == 0 { cpu * 108432. } else { 0. }),
                    network: None,
                    gpu: Some(if i % 3 == 0 { cpu / n as f64 * 1.5 } else { 0. }),
                },
                private: (mb << 19) / n,
                ..Default::default()
            });
        }
    }

    if (34..59).contains(&frame) {
        let burst = if frame == 58 { 54. } else { wave(2) * 7. };
        s.cpu = Some((s.cpu.unwrap() + burst).min(100.));
        s.tasks.push(Task {
            id: Id(1996, 133631424000000040),
            info: Info {
                name: "Video export.exe".into(),
                name_lower: "video export.exe".into(),
                path: r"C:\Apps\Studio\Video export.exe".into(),
                path_lower: r"c:\apps\studio\video export.exe".into(),
                user: "Alex".into(),
                ..Default::default()
            }
            .into(),
            ticks: 185 * 10_000_000 + frame as u64 * 4_000_000,
            read: 2_400_000_000,
            written: 1_150_000_000,
            usage: Usage {
                cpu: Some(burst),
                memory: 760 << 20,
                io: Some(14e6),
                network: None,
                gpu: Some(22.),
            },
            ..Default::default()
        });
    }
    for i in 0..120 {
        let name = format!("Background worker {}", i + 1);
        let windows = i >= 80;
        s.tasks.push(Task {
            id: Id(3000 + i, 133631424000000000),
            info: Info {
                name_lower: name.to_lowercase(),
                name,
                user: if windows { "System" } else { "Alex" }.into(),
                windows,
                session: if windows { 0 } else { 1 },
                protected: windows,
                ..Default::default()
            }
            .into(),
            ticks: (i as u64 % 9) * 10_000_000,
            read: (i as u64 % 5) * 4_000_000,
            written: (i as u64 % 3) * 1_000_000,
            usage: Usage {
                cpu: Some(0.),
                memory: (1 + (i % 12) as u64) << 20,
                io: Some(0.),
                network: None,
                gpu: Some(0.),
            },
            threads: 3,
            handles: 42,
            ..Default::default()
        });
    }
    s
}

pub fn kernel() -> Kernel {
    let part = |tag: &str, name, bytes: u64, fixed| Part { tag: tag.into(), name, bytes: bytes << 20, pieces: 9_800_000, fixed };
    let adapter = Adapter { name: "Radeon Graphics".into(), amd: true, version: [32, 0, 21030, 2001], in_use: false, off: false, device: r"PCI\RADEON\1".into() };
    Kernel {
        paged: 1240 << 20,
        fixed: 4380 << 20,
        parts: vec![
            part("File", Some("Open files"), 3740, true),
            part("D2d", None, 300, false),
            part("DxgK", Some("Graphics"), 210, false),
            part("MmSt", Some("Files kept in memory"), 180, false),
            part("FMfn", Some("Filters over the file system, such as antivirus programs"), 120, false),
        ],
        leaks: vec![Leak {
            title: "AMD's display driver doesn't give memory back".into(),
            detail: "3.9 GB so far. It keeps something of every program that starts, until Windows restarts. No screen is connected to Radeon Graphics, so it can also be turned off.".into(),
            fix: Some(Fix::TurnOff(adapter.clone())),
        }],
        adapters: vec![adapter],
    }
}

pub fn boot_report() -> BootReport {
    BootReport {
        bios_ms: Some(14200),
        full_diagnostics: false,
        boots: vec![
            BootTiming {
                when: "2026-12-24 08:14".into(),
                seconds: 11.8,
            },
            BootTiming {
                when: "2026-12-23 19:02".into(),
                seconds: 12.4,
            },
            BootTiming {
                when: "2026-12-22 09:31".into(),
                seconds: 10.9,
            },
        ],
        app_delays: vec![AppDelay {
            name: "CloudSync.exe".into(),
            seconds: 1.85,
        }],
        note: "Measured from Windows kernel start to event logging. Full sign-in times and per-app startup delays require administrator access.".into(),
    }
}

pub fn services() -> Vec<Service> {
    [
        "Audio",
        "Print spooler",
        "Device association",
        "Search",
        "Time synchronization",
        "Background transfer",
        "Storage",
        "Diagnostics",
    ]
    .iter()
    .enumerate()
    .map(|(i, n)| Service {
        name: n.replace(' ', ""),
        title: n.to_string(),
        user: "Local system".into(),
        dependencies: "Remote procedure call".into(),
        mode: if i % 2 == 1 { "Manual" } else { "Automatic" },
        state: if i % 3 == 1 { "Stopped" } else { "Running" },
        pid: if i % 3 == 1 { 0 } else { 1116 },
        as_of: u64::MAX,
    })
    .collect()
}
pub fn startup() -> Vec<Startup> {
    [
        "Orbit Browser",
        "Canvas",
        "Studio",
        "Music",
        "Terminal",
        "Atlas Research Library and Document Workspace",
    ]
    .iter()
    .enumerate()
    .map(|(i, n)| Startup {
        name: n.to_string(),
        added: "2026-10-11".into(),
        image: Some(format!(r"C:\Apps\{n}\{n}.exe")),
        publisher: format!("{} Software", n.split_whitespace().next().unwrap()),
        location: format!(r"C:\Apps\{n}.exe"),
        common: i % 3 == 0,
        source: if i == 2 {
            "Scheduled task"
        } else if i == 1 {
            "StartupFolder"
        } else {
            "Run"
        },
        enabled: Some(i % 2 == 0),
    })
    .collect()
}
