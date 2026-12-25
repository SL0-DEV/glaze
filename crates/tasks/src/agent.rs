//! What the person's own agents can ask of Task Manager (`glaze_agent`, `--agent`), behind the
//! same checks as its own buttons: never Windows' processes, Glaze's, or another person's.
use crate::{
    action, hardware,
    kernel::{self, Kernel},
    performance, rows,
    sample::{Kind, Sample, Sampler, Task, Usage},
    slow,
    startup::{self, Startup},
};
use anyhow::{Context, Result, bail, ensure};
use glaze_agent::{Answer, Call, SoFar};
use glaze_app::{ask, files::size, when};
use glaze_desktop::usage_record::Record;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc, time::{Duration, UNIX_EPOCH}};

pub fn answer(call: &Call, so_far: SoFar) -> Result<Answer> {
    match call.tool.as_str() {
        "programs" => Ok(programs(&*sample(false)?, &call.read()?).into()),
        "program_end" => end(call, so_far),
        "performance" => Ok(performance_json(&*sample(true)?).into()),
        "whats_slow" => {
            let snap = sample(false)?;
            let (boot, kernel) = std::thread::scope(|scope| {
                let kernel = scope.spawn(kernel::read);
                (slow::read_boot_report(), kernel.join().unwrap_or_default())
            });
            Ok(slow_json(&snap, &boot, &kernel).into())
        }
        "app_history" => Ok(app_history_json(&*sample(false)?, &call.read()?).into()),
        "startup_programs" => {
            let rows: Vec<_> = startup::list()?.iter().map(startup_row).collect();
            Ok(json!({"programs": rows}).into())
        }
        "startup_change" => startup_change(&call.read()?),
        other => bail!("Task Manager has no tool {other}."),
    }
}

/// How busy everything is needs two looks, a second apart.
fn sample(perf: bool) -> Result<Arc<Sample>> {
    let mut sampler = Sampler::default();
    sampler.read(perf, None)?;
    std::thread::sleep(Duration::from_secs(1));
    sampler.read(perf, None)
}

/// An app's processes together, as its row shows them.
struct Group<'a> {
    tasks: Vec<&'a Task>,
    usage: Usage,
}

fn groups(sample: &Sample) -> Vec<Group<'_>> {
    let mut found: HashMap<_, Group> = HashMap::new();
    for task in &sample.tasks {
        let info = &task.info;
        // Windows hides the path of its own; those are one program each by name.
        let what = if info.path.is_empty() {
            &info.name
        } else {
            &info.path
        };
        let key = (what.to_lowercase(), info.user.as_str(), info.session);
        let group = found.entry(key).or_insert_with(|| Group {
            tasks: Vec::new(),
            usage: Usage::default(),
        });
        group.tasks.push(task);
        group.usage.add(task.usage);
    }
    found.into_values().collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Programs {
    #[serde(default)]
    sort: Sort,
    limit: Option<usize>,
}

#[derive(Deserialize, Default, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Sort {
    #[default]
    Cpu,
    Memory,
    Disk,
    Gpu,
}

fn percent(value: f64) -> Value {
    json!(format!("{value:.1}%"))
}
fn rate(value: f64) -> Value {
    json!(format!("{}/s", size(value.max(0.) as u64)))
}

fn programs(sample: &Sample, input: &Programs) -> Value {
    let mut groups = groups(sample);
    groups.sort_by(|a, b| {
        let by = |g: &Group| match input.sort {
            Sort::Cpu => g.usage.cpu.unwrap_or(0.),
            Sort::Memory => g.usage.memory as f64,
            Sort::Disk => g.usage.io.unwrap_or(0.),
            Sort::Gpu => g.usage.gpu.unwrap_or(0.),
        };
        by(b).total_cmp(&by(a))
    });
    let rows: Vec<_> = groups
        .iter()
        .take(input.limit.unwrap_or(15).clamp(1, 100))
        .map(program)
        .collect();
    let devices: Vec<_> = sample
        .devices
        .iter()
        .map(|d| match d.kind {
            Kind::Disk => {
                let busy = d.active.map(|v| format!("{v:.0}%"));
                json!({"disk": d.name, "type": d.model, "busy": busy, "read": rate(d.read), "write": rate(d.write)})
            }
            Kind::Network => {
                json!({"network": d.name, "receive": rate(d.read), "send": rate(d.write)})
            }
            Kind::Gpu => json!({"gpu": d.name, "model": d.full_name, "busy": percent(d.value)}),
        })
        .collect();
    json!({
        "processor": sample.cpu.map(percent),
        "memory": {"used": size(sample.physical.saturating_sub(sample.free)), "of": size(sample.physical)},
        "devices": devices,
        "programs": rows,
        "programs_in_all": groups.len(),
    })
}

fn program(group: &Group) -> Value {
    let task = group
        .tasks
        .iter()
        .find(|t| t.window.is_some())
        .unwrap_or(&group.tasks[0]);
    let usage = group.usage;
    let mut row = json!({"name": task.info.name, "cpu": usage.cpu.map(percent), "memory": size(usage.memory)});
    if let Some(io) = usage.io.filter(|io| *io >= 1024.) {
        row["disk"] = rate(io);
    }
    if let Some(gpu) = usage.gpu.filter(|gpu| *gpu >= 0.1) {
        row["gpu"] = percent(gpu);
    }
    match group.tasks.as_slice() {
        [one] => row["pid"] = json!(one.id.0),
        more => row["processes"] = json!(more.len()),
    }
    if rows::status(task) != "Running" {
        row["status"] = json!(rows::status(task));
    }
    if group.tasks.iter().any(|t| stays(t)) {
        row["can_end"] = json!(false);
    }
    row
}

fn performance_json(s: &Sample) -> Value {
    let cpu = &s.cpu_info;
    let mem = &s.memory_info;
    let threads: u32 = s.tasks.iter().map(|t| t.threads).sum();
    let handles: u64 = s.tasks.iter().map(|t| t.handles as u64).sum();
    let disks: Vec<Value> = s
        .devices
        .iter()
        .filter(|d| d.kind == Kind::Disk)
        .map(|d| {
            json!({
                "name": d.name,
                "model": d.full_name,
                "type": d.model,
                "active": d.active.map(percent),
                "response_ms": d.response_ms.map(|v| (v * 10.).round() / 10.),
                "queue": d.queue.map(|v| (v * 10.).round() / 10.),
                "read": rate(d.read),
                "write": rate(d.write),
                "capacity": d.capacity.map(size),
            })
        })
        .collect();
    let networks: Vec<Value> = s
        .devices
        .iter()
        .filter(|d| d.kind == Kind::Network)
        .map(|d| {
            json!({
                "name": d.name,
                "model": d.full_name,
                "type": d.model,
                "receive": rate(d.read),
                "send": rate(d.write),
                "facts": d.facts.iter().cloned().collect::<HashMap<_, _>>(),
            })
        })
        .collect();
    let gpus: Vec<Value> = s
        .devices
        .iter()
        .filter(|d| d.kind == Kind::Gpu)
        .map(|d| {
            json!({
                "name": d.name,
                "model": d.full_name,
                "utilization": percent(d.value),
                "temperature_c": d.temp_c.map(|v| v.round()),
                "dedicated_used": d.dedicated_used.map(size),
                "dedicated_total": d.dedicated_total.map(size),
                "shared_used": d.shared_used.map(size),
                "shared_total": d.shared_total.map(size),
                "engines": d.engines.iter().map(|(k, v)| (k.clone(), format!("{v:.1}%"))).collect::<HashMap<_, _>>(),
            })
        })
        .collect();
    json!({
        "cpu": {
            "name": cpu.name,
            "utilization": s.cpu.map(percent),
            "speed_ghz": (s.speed > 0.).then(|| format!("{:.2}", s.speed / 1000.)),
            "base_speed_ghz": (cpu.base_mhz > 0).then(|| format!("{:.2}", cpu.base_mhz as f64 / 1000.)),
            "sockets": cpu.sockets,
            "cores": cpu.cores,
            "logical_processors": cpu.logical.max(s.cores.len() as u32),
            "virtualization": cpu.virtualization,
            "l1": hardware::cache_size(cpu.l1_bytes),
            "l2": hardware::cache_size(cpu.l2_bytes),
            "l3": hardware::cache_size(cpu.l3_bytes),
            "processes": s.tasks.len(),
            "threads": threads,
            "handles": handles,
            "uptime": performance::uptime_hms(s.uptime),
        },
        "memory": {
            "used": size(s.physical.saturating_sub(s.free)),
            "available": size(s.free),
            "total": size(s.physical),
            "committed": size(s.committed),
            "commit_limit": size(s.limit),
            "cached": size(s.cached),
            "modified": s.modified.map(size),
            "standby": s.standby.map(size),
            "paged_pool": s.paged_pool.map(size),
            "nonpaged_pool": s.nonpaged_pool.map(size),
            "type": mem.kind,
            "speed_mts": mem.speed_mts,
            "slots_used": mem.slots_used,
            "slots_total": mem.slots_total,
            "form_factor": mem.form_factor,
        },
        "disks": disks,
        "networks": networks,
        "gpus": gpus,
        "since_sign_in": s.record.as_ref().map(record_json),
    })
}

/// Average and peak of everything `glaze-core` recorded: up to a day, by the minute.
fn record_json(record: &Record) -> Value {
    let time = |at: u64| {
        let t = when::local(UNIX_EPOCH + Duration::from_secs(at));
        format!("{:02}:{:02}", t.wHour, t.wMinute)
    };
    let hour = record.recent.at.first().copied().unwrap_or(u64::MAX);
    let first = record.minutes.at.first().copied().unwrap_or(hour).min(hour);
    let mut out = json!({"since": (first < u64::MAX).then(|| time(first))});
    for (name, _) in record.recent.lines.iter().filter(|(name, _)| !name.starts_with("core-")) {
        let points: Vec<(u64, f64, f64)> = [&record.minutes, &record.recent]
            .into_iter()
            .flat_map(|p| {
                let line = p.lines.iter().find(|(n, _)| n == name).map(|(_, v)| v);
                p.at.iter().zip(line.into_iter().flatten()).map(|(at, v)| (*at, f64::from(*v), p.every as f64))
            })
            .filter(|(at, v, every)| *v >= 0. && (*every < 60. || *at < hour))
            .collect();
        let Some(peak) = points.iter().max_by(|a, b| a.1.total_cmp(&b.1)) else { continue };
        let seconds: f64 = points.iter().map(|p| p.2).sum();
        let average = points.iter().map(|p| p.1 * p.2).sum::<f64>() / seconds;
        let network = name.starts_with("send:") || record.recent.lines.iter().any(|(n, _)| *n == format!("send:{name}"));
        let show = |v: f64| if network { rate(v) } else { percent(v) };
        out[name] = json!({"average": show(average), "peak": show(peak.1), "peak_at": time(peak.0)});
    }
    out
}

fn slow_json(s: &Sample, boot: &slow::BootReport, kernel: &Kernel) -> Value {
    let summary = slow::analyze(s);
    json!({
        "issues": summary.issue_count() + kernel.leaks.len(),
        "windows_and_drivers": {
            "memory": size(kernel.fixed + kernel.paged),
            "never_paged_out": size(kernel.fixed),
            "leaks": kernel.leaks.iter().map(|l| json!({"title": l.title, "detail": l.detail})).collect::<Vec<_>>(),
            "largest": kernel.largest(8).into_iter().map(|(name, bytes)| json!({"for": name, "memory": size(bytes)})).collect::<Vec<_>>(),
        },
        "unresponsive_windows": summary.hung.iter().map(|h| json!({
            "pid": h.id.0,
            "name": h.name,
            "window": h.title,
            "can_end": h.can_end,
        })).collect::<Vec<_>>(),
        "pressure": summary.pressure.iter().map(|p| json!({
            "title": p.title,
            "detail": p.detail,
        })).collect::<Vec<_>>(),
        "disks": summary.disks.iter().map(|d| json!({
            "name": d.name,
            "type": d.model,
            "busy": d.busy,
            "active": d.active.map(percent),
            "queue": d.queue.map(|v| (v * 10.).round() / 10.),
            "response_ms": d.response_ms.map(|v| (v * 10.).round() / 10.),
        })).collect::<Vec<_>>(),
        "boot": {
            "last_bios_seconds": boot.bios_ms.map(|ms| (ms as f64 / 100.).round() / 10.),
            "full_diagnostics": boot.full_diagnostics,
            "recent_boots": boot.boots.iter().map(|b| json!({"when": b.when, "seconds": b.seconds})).collect::<Vec<_>>(),
            "app_delays": boot.app_delays.iter().map(|d| json!({"name": d.name, "seconds": d.seconds})).collect::<Vec<_>>(),
            "note": boot.note,
        },
    })
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct HistoryInput {
    #[serde(default)]
    sort: HistorySort,
    limit: Option<usize>,
}

#[derive(Deserialize, Default, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum HistorySort {
    #[default]
    CpuTime,
    Disk,
    Memory,
}

fn app_history_json(s: &Sample, input: &HistoryInput) -> Value {
    let mut history = rows::AppHistory::default();
    history.update(s);
    let mut items: Vec<_> = history.entries().cloned().collect();
    items.sort_by(|a, b| match input.sort {
        HistorySort::CpuTime => b.total_ticks().cmp(&a.total_ticks()),
        HistorySort::Disk => b.total_io().cmp(&a.total_io()),
        HistorySort::Memory => b.peak_memory.cmp(&a.peak_memory),
    });
    let apps: Vec<Value> = items
        .into_iter()
        .take(input.limit.unwrap_or(20).clamp(1, 100))
        .map(|e| {
            json!({
                "name": e.name,
                "cpu_time": rows::cpu_time(e.total_ticks()),
                "disk_io": size(e.total_io()),
                "memory": size(e.peak_memory),
                "processes": e.running_count,
            })
        })
        .collect();
    json!({"apps": apps})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct End {
    name: String,
    pid: Option<u32>,
    #[serde(default)]
    tree: bool,
    why: Option<String>,
}

fn end(call: &Call, so_far: SoFar) -> Result<Answer> {
    let input: End = call.read()?;
    let sample = sample(false)?;
    let tasks = chosen(&sample, &input)?;
    let info = &tasks[0].info;
    if !call.trusted {
        so_far(json!({"waiting_for": "the person's answer, in a window on their screen"}));
        let mut usage = Usage::default();
        tasks.iter().for_each(|t| usage.add(t.usage));
        let shown = tasks
            .iter()
            .find_map(|t| t.window.as_ref())
            .map_or(&info.name, |(_, title)| title);
        let title = if input.tree {
            format!("{} wants to end {} and its child processes", call.who(), info.name)
        } else {
            format!("{} wants to end {}", call.who(), info.name)
        };
        let question = ask::Question {
            title,
            why: input.why,
            items: vec![(shown.clone(), info.path.clone(), size(usage.memory))],
            note: "What it has not saved is lost.".into(),
            yes: format!("End {}", info.name),
        };
        match ask::ask(call.who(), question)? {
            ask::Reply::Yes => {}
            ask::Reply::No => {
                return Ok(
                    json!({"ended": false, "answer": "The person said no. Do not ask again."})
                        .into(),
                );
            }
            ask::Reply::Nobody => {
                return Ok(
                    json!({"ended": false, "answer": "The person did not answer."}).into(),
                );
            }
        }
    }
    if input.tree {
        action::end_tree(&tasks)?;
    } else {
        action::end(&tasks)?;
    }
    Ok(json!({"ended": info.name, "processes": tasks.len()}).into())
}

/// The person may end Explorer and other parts of Windows by hand; an agent may not.
fn stays(task: &Task) -> bool {
    task.info.protected || task.info.windows
}

fn chosen(sample: &Sample, input: &End) -> Result<Vec<Task>> {
    let name = input.name.trim().to_lowercase();
    let named = |t: &Task| {
        let own = t.info.name.to_lowercase();
        own == name || own.strip_suffix(".exe") == Some(&name)
    };
    let mut found: Vec<_> = groups(sample)
        .into_iter()
        .filter(|g| g.tasks.iter().any(|t| named(t)))
        .collect();
    if let Some(pid) = input.pid {
        found.iter_mut().for_each(|g| g.tasks.retain(|t| t.id.0 == pid));
        found.retain(|g| !g.tasks.is_empty());
    }
    let group = match found.as_slice() {
        [] => bail!(
            "{} is not running{}.",
            input.name,
            input
                .pid
                .map_or(String::new(), |p| format!(" as {p}"))
        ),
        [one] => one,
        more => {
            let pids: Vec<_> = more
                .iter()
                .map(|g| format!("{} ({})", g.tasks[0].id.0, g.tasks[0].info.path))
                .collect();
            bail!(
                "Several programs are called that. Say which by pid: {}.",
                pids.join(", ")
            );
        }
    };
    ensure!(
        !group.tasks.iter().any(|t| stays(t)),
        "{} belongs to Windows, Glaze or another person, and stays.",
        input.name
    );
    if input.tree {
        let mut all = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for t in &group.tasks {
            for desc in rows::descendants(sample, t.id) {
                if !stays(&desc) && seen.insert(desc.id) {
                    all.push(desc);
                }
            }
        }
        return Ok(all);
    }
    Ok(group.tasks.iter().map(|t| (*t).clone()).collect())
}

fn startup_row(item: &Startup) -> Value {
    let mut row = json!({"name": item.name, "on": item.enabled, "by": item.publisher, "for": rows::scope(item), "how": item.source});
    if let Some(image) = &item.image {
        row["program"] = json!(image);
    }
    row
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartupChange {
    name: String,
    on: bool,
}

fn startup_change(input: &StartupChange) -> Result<Answer> {
    let all = startup::list()?;
    let found: Vec<_> = all
        .iter()
        .filter(|s| s.name.eq_ignore_ascii_case(&input.name))
        .collect();
    let item = match found.as_slice() {
        [] => bail!(
            "Nothing called {:?} starts with Windows. See startup_programs.",
            input.name
        ),
        [one] => one,
        _ => bail!(
            "Several programs are registered as {:?}. The person can choose in Task Manager.",
            input.name
        ),
    };
    let now = item.enabled.context("Windows manages this one itself.")?;
    if now != input.on {
        item.toggle()?;
    }
    Ok(json!({"name": item.name, "on": input.on, "before": now}).into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample::{Id, Info};

    fn task(pid: u32, name: &str, cpu: f64, protected: bool) -> Task {
        Task {
            id: Id(pid, 1),
            info: Arc::new(Info {
                name: name.into(),
                name_lower: name.to_lowercase(),
                path: format!(r"C:\Apps\{name}"),
                path_lower: format!(r"c:\apps\{}", name.to_lowercase()),
                user: "me".into(),
                session: 1,
                protected,
                ..Default::default()
            }),
            usage: Usage {
                cpu: Some(cpu),
                memory: 1 << 20,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn programs_come_by_app_and_only_the_persons_own_can_end() {
        let mut explorer = task(12, "explorer.exe", 0., false);
        explorer.info = Arc::new(Info {
            windows: true,
            ..(*explorer.info).clone()
        });
        let sample = Sample {
            tasks: vec![
                task(10, "browser.exe", 3., false),
                task(11, "browser.exe", 4., false),
                task(4, "lsass.exe", 5., true),
                explorer,
            ],
            ..Default::default()
        };
        let value = programs(
            &sample,
            &Programs {
                sort: Sort::Cpu,
                limit: None,
            },
        );
        assert_eq!(value["programs"][0]["name"], "browser.exe");
        assert_eq!(value["programs"][0]["cpu"], "7.0%");
        assert_eq!(value["programs"][0]["processes"], 2);
        assert_eq!(value["programs"][1]["can_end"], false);

        let end = |name: &str, pid, tree| {
            chosen(
                &sample,
                &End {
                    name: name.into(),
                    pid,
                    tree,
                    why: None,
                },
            )
        };
        assert_eq!(end("Browser", None, false).unwrap().len(), 2);
        assert_eq!(end("browser.exe", Some(11), false).unwrap()[0].id.0, 11);
        assert!(end("browser.exe", Some(4), false).is_err());
        assert!(end("lsass.exe", None, false).is_err() && end("explorer.exe", None, false).is_err());
        assert!(end("nothing", None, false).is_err());
    }

    #[test]
    fn performance_slow_and_history_tools_report_fixture_data() {
        let s = crate::fixture::sample(50);
        let perf = performance_json(&s);
        assert_eq!(perf["cpu"]["cores"], 8);
        assert_eq!(perf["memory"]["type"], "DDR5");
        assert_eq!(perf["disks"].as_array().unwrap().len(), 2);
        assert_eq!(perf["gpus"][0]["temperature_c"], 51.0);

        let end = 1_800_000_000;
        let past = performance_json(&Sample { record: Some(crate::fixture::record(end)), ..s.clone() });
        let past = &past["since_sign_in"];
        assert!(past["CPU"]["average"].as_str().unwrap().ends_with('%'));
        assert!(past["Wi-Fi"]["peak"].as_str().unwrap().ends_with("/s") && past["send:Wi-Fi"]["peak_at"].is_string());
        assert_eq!(perf["since_sign_in"], Value::Null);

        let slow_out = slow_json(&s, &crate::fixture::boot_report(), &crate::fixture::kernel());
        assert!(slow_out["windows_and_drivers"]["leaks"][0]["detail"].as_str().unwrap().contains("Radeon"));
        assert!(slow_out["issues"].as_u64().unwrap() >= 2);
        assert_eq!(slow_out["unresponsive_windows"].as_array().unwrap().len(), 1);
        assert_eq!(slow_out["boot"]["last_bios_seconds"], 14.2);

        let hist = app_history_json(&s, &HistoryInput::default());
        assert!(!hist["apps"].as_array().unwrap().is_empty());
    }
}
