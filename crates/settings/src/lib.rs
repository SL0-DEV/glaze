//! Glaze Settings. The settings of Windows, in the place of its Settings app.
mod admin;
mod agent;
mod app;
mod find;
mod lane;
mod pages;
mod reg;
mod setting;
mod spi;
mod ui;

pub fn main() -> std::process::ExitCode {
    if std::env::args().nth(1).as_deref() == Some(glaze_tweaks::windows_apps::RESTORE_PACKAGES) {
        lane::com();
        return match pages::windows_apps::packages::restore_all() {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e:#}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    if let Some(code) = glaze_agent::serve(agent::answer) {
        return code;
    }
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some(admin::FLAG) {
        return admin::run(args);
    }
    let options = glaze_app::Options {
        single: Some("glaze.settings"),
        title: "Settings",
        size: (1040.0, 720.0),
        min: (560, 330),
    };
    glaze_app::main(glaze_app::Process::Settings, options, app::App::new)
}
