//! Glaze Clock. Task Scheduler is the only thing waiting for a closed window.
mod agent;
mod app;
mod state;
mod tasks;
mod time;
mod view;

use std::process::ExitCode;

/// What the bar's buttons ask for: `stop`, `toggle`, or minutes to add. Without a window.
fn change_timer(id: &str, change: &str) -> anyhow::Result<()> {
    let (id, now) = (id.parse()?, time::now());
    state::change(|clock| match change {
        "stop" => clock.item(id)?.stop(),
        "toggle" => clock.item(id)?.toggle(now),
        minutes => clock.item(id)?.add(minutes.parse()?),
    })
    .map(drop)
}

pub fn main() -> ExitCode {
    if let Some(code) = glaze_agent::serve(agent::answer) {
        return code;
    }
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [timer, id, change] = &args[..]
        && timer == "--timer"
    {
        return match change_timer(id, change) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        };
    }
    let fixture = args
        .iter()
        .any(|s| matches!(s.as_str(), "--snap" | "--tree" | "--script" | "--fixture"));
    let ring = args.iter().any(|s| s == "--ring");
    if ring && !fixture && !args.iter().any(|s| s == "--inactive") {
        return ExitCode::FAILURE;
    }
    let options = glaze_app::Options {
        single: None,
        title: "Clock",
        size: if ring { (390., 245.) } else { (880., 620.) },
        min: (380, 240),
    };
    glaze_app::main(glaze_app::Process::Clock, options, move |args, h| {
        app::App::new(args, h, fixture)
    })
}
