//! The few changes that belong to the whole PC. Settings itself never runs as administrator:
//! Windows asks the person, and one more copy of this program makes that one change and ends.
use crate::{
    pages::updates,
    reg::{self, Hive},
};
use anyhow::{Context, Result, bail, ensure};
use std::{net::IpAddr, os::windows::process::CommandExt, process::ExitCode};
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_CANCELLED, SYSTEMTIME},
        NetworkManagement::IpHelper::{
            DNS_INTERFACE_SETTINGS, DNS_INTERFACE_SETTINGS_VERSION1, DNS_SETTING_IPV6, DNS_SETTING_NAMESERVER,
            SetInterfaceDnsSettings,
        },
        System::{
            SystemInformation::{ComputerNamePhysicalDnsHostname, SetComputerNameExW, SetLocalTime},
            Threading::{CREATE_NO_WINDOW, GetExitCodeProcess, INFINITE, WaitForSingleObject},
        },
        UI::{
            Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
            WindowsAndMessaging::SW_HIDE,
        },
    },
    core::{GUID, HSTRING, PCWSTR, PWSTR, w},
};

pub const FLAG: &str = "--as-administrator";
/// The child's answer when a restart finishes the change.
const RESTART: u32 = 3010;

/// A switch of the whole PC: one number in the registry.
pub struct Machine {
    id: &'static str,
    key: &'static str,
    name: &'static str,
    on: u32,
    off: u32,
    unset: bool,
}
pub static FAST_STARTUP: Machine = Machine {
    id: "fast-startup",
    key: r"SYSTEM\CurrentControlSet\Control\Session Manager\Power",
    name: "HiberbootEnabled",
    on: 1,
    off: 0,
    unset: true,
};
pub static AUTO_TIME_ZONE: Machine = Machine {
    id: "auto-time-zone",
    key: r"SYSTEM\CurrentControlSet\Services\tzautoupdate",
    name: "Start",
    on: 3,
    off: 4,
    unset: false,
};
/// Related services share a process, as before 2017 and still on PCs with 3.5 GB of memory or less:
/// <https://learn.microsoft.com/en-us/windows/application-management/svchost-service-refactoring>.
/// That page doesn't name the value, which holds the KB of memory from which Windows splits them.
pub static SERVICE_GROUPS: Machine = Machine {
    id: "service-groups",
    key: r"SYSTEM\CurrentControlSet\Control",
    name: "SvcHostSplitThresholdInKB",
    on: 0x7fff_ffff,
    // 3.5 GB, as Windows comes.
    off: 0x38_0000,
    unset: false,
};
static MACHINE: [&Machine; 3] = [&FAST_STARTUP, &AUTO_TIME_ZONE, &SERVICE_GROUPS];

impl Machine {
    pub fn read(&self) -> bool {
        reg::number(Hive::Machine, self.key, self.name).map_or(self.unset, |value| value == self.on)
    }
    pub fn write(&self, on: bool) -> Result<()> {
        ask(&["set", self.id, if on { "on" } else { "off" }]).map(|_| ())
    }
}

/// Everything the administrator's copy will do, and nothing else.
#[derive(Debug, PartialEq)]
enum Change {
    Set(&'static str, bool),
    Clock(bool),
    SyncClock,
    /// Year, month, day, hour and minute on this PC's clock.
    ClockAt([u16; 5]),
    /// An adapter's own name servers; none is the network's.
    Dns(u128, Vec<IpAddr>),
    Rename(String),
    InstallUpdates,
    PauseUpdates(u32),
    ActiveHours(u32, u32),
}

fn parse(words: &[String]) -> Result<Change> {
    let words: Vec<_> = words.iter().map(String::as_str).collect();
    let on = |word: &str| match word {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => bail!("on or off"),
    };
    Ok(match words.as_slice() {
        ["set", id, value] => {
            Change::Set(MACHINE.iter().find(|own| own.id == *id).context("no such switch")?.id, on(value)?)
        }
        ["clock", "sync"] => Change::SyncClock,
        ["clock", "at", day, time] => {
            Change::ClockAt(clock_at(&[day, time]).context("a date and a time, like 2026-12-23 14:05")?)
        }
        ["clock", value] => Change::Clock(on(value)?),
        ["dns", adapter, servers @ ..] => {
            ensure!(servers.len() <= 4, "four servers at most");
            let servers: Vec<IpAddr> = servers.iter().map(|ip| ip.parse()).collect::<Result<_, _>>()?;
            Change::Dns(u128::from_str_radix(adapter, 16)?, servers)
        }
        ["rename", name] => {
            ensure!(allowed_name(name), "not a name for a PC");
            Change::Rename((*name).into())
        }
        ["updates", "install"] => Change::InstallUpdates,
        ["updates", "pause", days] => {
            let days = days.parse()?;
            ensure!(days <= 35, "35 days at most");
            Change::PauseUpdates(days)
        }
        ["updates", "hours", from, to] => {
            let (from, to) = (from.parse()?, to.parse()?);
            ensure!(from < 24 && to < 24 && from != to, "two hours of the day");
            Change::ActiveHours(from, to)
        }
        _ => bail!("not something Settings does"),
    })
}

/// The numbers in `2026-12-23` and `14:05`, when that moment can be.
pub fn clock_at(words: &[impl AsRef<str>]) -> Option<[u16; 5]> {
    let [day, time] = words else { return None };
    let numbers: Vec<u16> =
        day.as_ref().split('-').chain(time.as_ref().split(':')).map(|part| part.parse().ok()).collect::<Option<_>>()?;
    let at: [u16; 5] = numbers.try_into().ok()?;
    let possible = (2000..2100).contains(&at[0])
        && (1..=12).contains(&at[1])
        && (1..=31).contains(&at[2])
        && at[3] < 24
        && at[4] < 60;
    possible.then_some(at)
}

/// What Windows takes as a PC's name.
pub fn allowed_name(name: &str) -> bool {
    (1..=15).contains(&name.len())
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.bytes().all(|c| c.is_ascii_digit())
}

/// The administrator's copy: one change, and out.
pub fn run(words: impl Iterator<Item = String>) -> ExitCode {
    glaze_desktop::init_logging();
    crate::lane::com();
    let done = parse(&words.collect::<Vec<_>>()).and_then(|change| {
        log::info!("as administrator: {change:?}");
        apply(change)
    });
    match done {
        Ok(false) => ExitCode::SUCCESS,
        // Exit codes of a process hold more than `ExitCode` takes.
        Ok(true) => std::process::exit(RESTART as i32),
        Err(error) => {
            log::error!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

/// Whether a restart is needed.
fn apply(change: Change) -> Result<bool> {
    match change {
        Change::Set(id, on) => {
            let own = MACHINE.iter().find(|own| own.id == id).context("no such switch")?;
            reg::set_number(Hive::Machine, own.key, own.name, if on { own.on } else { own.off })?;
        }
        Change::Clock(on) => {
            let kind = if on { "NTP" } else { "NoSync" };
            reg::set_text(Hive::Machine, r"SYSTEM\CurrentControlSet\Services\W32Time\Parameters", "Type", kind)?;
            if on {
                sync()?;
            }
        }
        Change::SyncClock => sync()?,
        Change::ClockAt([year, month, day, hour, minute]) => {
            let at = SYSTEMTIME { wYear: year, wMonth: month, wDay: day, wHour: hour, wMinute: minute, ..Default::default() };
            // SAFETY: the time outlives the call. A day the month doesn't have is refused.
            unsafe { SetLocalTime(&at) }?;
        }
        Change::Dns(adapter, servers) => {
            for six in [false, true] {
                let list: Vec<_> = servers.iter().filter(|ip| ip.is_ipv6() == six).map(ToString::to_string).collect();
                let mut text: Vec<u16> = list.join(",").encode_utf16().chain([0]).collect();
                let settings = DNS_INTERFACE_SETTINGS {
                    Version: DNS_INTERFACE_SETTINGS_VERSION1,
                    Flags: u64::from(DNS_SETTING_NAMESERVER | if six { DNS_SETTING_IPV6 } else { 0 }),
                    NameServer: PWSTR(text.as_mut_ptr()),
                    ..Default::default()
                };
                // SAFETY: the settings and their text outlive the call.
                unsafe { SetInterfaceDnsSettings(GUID::from_u128(adapter), &settings) }.ok()?;
            }
        }
        Change::Rename(name) => {
            // SAFETY: a plain call; the text outlives it.
            unsafe { SetComputerNameExW(ComputerNamePhysicalDnsHostname, &HSTRING::from(name)) }?;
            return Ok(true);
        }
        Change::InstallUpdates => return updates::install(),
        Change::PauseUpdates(days) => updates::pause(days)?,
        Change::ActiveHours(from, to) => {
            reg::set_number(Hive::Machine, updates::SETTINGS, "ActiveHoursStart", from)?;
            reg::set_number(Hive::Machine, updates::SETTINGS, "ActiveHoursEnd", to)?;
            reg::set_number(Hive::Machine, updates::SETTINGS, "SmartActiveHoursState", 0)?;
        }
    }
    Ok(false)
}

/// Starts Windows' clock service and has it ask its server now.
fn sync() -> Result<()> {
    let system = std::env::var("SystemRoot").context("where Windows is")?;
    let run = |program: &str, words: &[&str]| {
        std::process::Command::new(format!(r"{system}\System32\{program}"))
            .args(words)
            .creation_flags(CREATE_NO_WINDOW.0)
            .status()
    };
    // It is often stopped, and starting one that runs only says so.
    run("sc.exe", &["start", "w32time"])?;
    std::thread::sleep(std::time::Duration::from_secs(1));
    ensure!(run("w32tm.exe", &["/resync", "/force"])?.success(), "the time server did not answer");
    Ok(())
}

/// Has Windows ask the person, then waits for the change. `true` when a restart finishes it.
pub fn ask(words: &[&str]) -> Result<bool> {
    // The same reading as in the copy, so a mistake shows before anyone is asked.
    parse(&words.iter().map(|word| (*word).to_owned()).collect::<Vec<_>>())?;
    let program = HSTRING::from(std::env::current_exe()?.as_os_str());
    let arguments = HSTRING::from(format!("{FLAG} {}", words.join(" ")));
    let mut start = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(program.as_ptr()),
        lpParameters: PCWSTR(arguments.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: our own program with words that were just read; its handle is closed here.
    let code = unsafe {
        if let Err(error) = ShellExecuteExW(&mut start) {
            ensure!(error.code() != ERROR_CANCELLED.to_hresult(), "Nothing changed: Windows did not get your permission.");
            return Err(error).context("Windows could not ask for your permission");
        }
        WaitForSingleObject(start.hProcess, INFINITE);
        let mut code = 1;
        let _ = GetExitCodeProcess(start.hProcess, &mut code);
        let _ = CloseHandle(start.hProcess);
        code
    };
    match code {
        0 => Ok(false),
        RESTART => Ok(true),
        _ => bail!("Windows did not make this change. Its log is in Glaze’s log file."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_administrator_does_only_what_is_on_the_list() {
        let read = |line: &str| parse(&line.split(' ').map(str::to_owned).collect::<Vec<_>>());
        assert_eq!(read("set fast-startup off").unwrap(), Change::Set("fast-startup", false));
        assert_eq!(read("rename DESK-7").unwrap(), Change::Rename("DESK-7".into()));
        assert_eq!(
            read("dns ff 1.1.1.1 2606:4700:4700::1111").unwrap(),
            Change::Dns(255, vec!["1.1.1.1".parse().unwrap(), "2606:4700:4700::1111".parse().unwrap()])
        );
        assert_eq!(read("dns ff").unwrap(), Change::Dns(255, vec![]));
        assert_eq!(read("clock at 2026-12-23 14:05").unwrap(), Change::ClockAt([2026, 12, 23, 14, 5]));
        for no in [
            "set anything on",
            "set fast-startup maybe",
            "rename bad&name",
            "rename 12345",
            "rename a-name-much-too-long-for-a-pc",
            "dns ff 1.1.1.1;calc",
            "clock at 2026-13-01 10:00",
            "clock at tomorrow 10:00",
            "updates pause 400",
            "updates hours 8 24",
            "run calc",
            "",
        ] {
            assert!(read(no).is_err(), "{no}");
        }
    }
}
