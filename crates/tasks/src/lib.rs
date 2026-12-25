//! Glaze Task Manager. --performance opens the resource graphs; --small opens graphs-only mode.
mod about;
mod action;
mod agent;
mod app;
mod counters;
mod fixture;
mod glaze;
mod hardware;
mod indexing;
mod kernel;
mod lookup;
mod performance;
mod rows;
mod sample;
mod services;
mod slow;
mod startup;
mod view;

pub fn main() -> std::process::ExitCode {
    use std::process::ExitCode;
    if let Some(code) = glaze_agent::serve(agent::answer) {
        return code;
    }
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.first().is_some_and(|s| s == "--service") {
        return match services::parse(&args)
            .and_then(|(verb, name)| Ok(services::execute(verb, name)?))
        {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        };
    }
    let options = glaze_app::Options {
        single: Some("glaze.tasks"),
        title: "Task Manager",
        size: if args.iter().any(|a| a == "--small") {
            (360., 440.)
        } else {
            (1120., 740.)
        },
        min: (300, 260),
    };
    glaze_app::main(glaze_app::Process::Tasks, options, app::App::new)
}
