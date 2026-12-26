mod agent;
mod app;
mod archive;
mod backend;
mod batch_rename;
mod columns;
mod copy;
mod document;
mod listed;
mod model;
mod native;
mod order;
mod palette;
mod places;
mod pane;
mod preview;
mod progress;
mod recycle;
mod rows;
mod search;
mod shell;
mod storage;
mod tab_drag;
mod tabs;
mod transfer;
mod trash;
mod undo;
mod view;
mod words;

use app::picker::dialog;

pub fn main() -> std::process::ExitCode {
    if let Some(code) = glaze_agent::serve(agent::answer) {
        return code;
    }
    if !std::env::args_os().skip(1).take_while(|arg| arg != "--").any(|arg| arg == "--pick" || arg == "--snap") {
        glaze_desktop::init_logging();
        glaze_telemetry::init(glaze_telemetry::Process::Files);
        glaze_desktop::health::watch();
    }
    // Glaze's window names, as the shell and Studio set them.
    let _ = glaze_ui::set_identity(glaze_ui::Identity {
        prefix: "glaze.ui",
        desktop_classes: &["glaze.wallpaper.glass"],
    });
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            log::error!("Files: {error:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> anyhow::Result<()> {
    use glaze_app::look;
    use glaze_ui::{FileWatch, Scheme, next_event};
    use windows::Win32::{
        Foundation::*,
        System::Ole::*,
        UI::{HiDpi::*, WindowsAndMessaging::*},
    };
    // SAFETY: before creating windows; OLE is paired with uninitialization after they close.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        OleInitialize(None)?;
    }
    let mut args = std::env::args().skip(1);
    let mut path = String::new();
    let mut scheme = None;
    let mut no_activate = false;
    let mut snap = None;
    let mut size = (1100, 720);
    let mut scale = 1.0_f32;
    let mut carried = None;
    let mut picking = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--pick" => {
                let window = args
                    .next()
                    .and_then(|n| n.parse::<usize>().ok())
                    .filter(|n| *n != 0)
                    .ok_or_else(|| anyhow::anyhow!("Missing dialog"))?;
                picking = Some((HWND(window as _), dialog::connect(window)?));
                break;
            }
            "--snap" => snap = Some(args.next().ok_or_else(|| anyhow::anyhow!("Missing PNG path"))?),
            "--size" => {
                let value = args.next().unwrap_or_default();
                let (w, h) = value.split_once('x').ok_or_else(|| anyhow::anyhow!("Use WIDTHxHEIGHT"))?;
                size = (w.parse::<u32>()?, h.parse::<u32>()?);
            }
            "--scale" => scale = args.next().unwrap_or_default().parse()?,
            "--light" => scheme = Some(Scheme::Light),
            "--dark" => scheme = Some(Scheme::Dark),
            "--no-activate" | "--inactive" => no_activate = true,
            // Started for a tab that is being dragged out: loads out of sight until it is dropped.
            "--carried" => {
                carried = args
                    .next()
                    .and_then(|value| value.parse::<usize>().ok())
                    .map(|value| HWND(value as _));
            }
            "--restore-routing" => {
                let mut config = glaze_config::Config::load()?;
                config.experimental.files_default = false;
                config.save()?;
                glaze_tweaks::folder_routing::FolderRouting::new()?
                    .set(false, &std::env::current_exe()?)?;
                // SAFETY: this balances the successful OleInitialize before the early CLI return.
                unsafe {
                    OleUninitialize();
                }
                return Ok(());
            }
            "--" => {
                if let Some(value) = args.next() {
                    path = value;
                }
                break;
            }
            _ => path = arg,
        }
    }
    let mut ui = glaze_ui::Ui::new()?;
    ui.text.grow_to(640);
    let dialog = picking.as_ref().map(|p| p.0);
    let mut details = None;
    let mut selection_list = None;
    let mut app = if let Some((target, rx)) = picking {
        let app = app::App::create(scheme, (640, 420), || {
            let start = rx.recv_timeout(std::time::Duration::from_secs(4))?;
            if start.path.is_empty() {
                details = Some(rx);
            } else if start.request.mode == app::picker::Mode::Open {
                selection_list = Some(start.list);
            }
            Ok((start.path, Some(start.request)))
        })?;
        glaze_desktop::file_dialogs::stand_in(app.surface.hwnd(), target);
        dialog::place(app.surface.hwnd(), target, app.surface.scale())?;
        app
    } else {
        app::App::new(path, scheme)?
    };
    if let Some(output) = snap {
        anyhow::ensure!((0.5..=4.0).contains(&scale) && (320..=8192).contains(&size.0)
            && (240..=8192).contains(&size.1) && size.0 * size.1 <= 24_000_000, "Invalid picture size");
        app.headless = true;
        let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while app.loading && std::time::Instant::now() < until {
            app.replies()?;
            if app.loading {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        let list = view::compose_scaled(&mut app, &mut ui, size, 12.0 * scale, false, scale);
        let image = glaze_ui::render(&mut ui, &list, size.0, size.1)?;
        std::fs::write(output, glaze_ui::el::png(&image))?;
        drop(app);
        drop(ui);
        // SAFETY: the hidden surface and its OLE registrations have been released.
        unsafe { OleUninitialize() };
        return Ok(());
    }
    glaze_app::native::set_icon(app.surface.hwnd(), app.surface.scale());
    let hwnd = app.surface.hwnd().0 as usize;
    let reload = WM_APP + 172;
    let mut watches = Vec::new();
    for path in look::files() {
        watches.push(FileWatch::new(&path, move || {
            // SAFETY: the callback posts no borrowed pointers; a closed window rejects the wake.
            let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), reload, WPARAM(0), LPARAM(0)) };
        })?);
    }
    app.no_activate = no_activate;
    app.carried_from = carried;
    if dialog.is_none() {
        tab_drag::accept_tabs(app.surface.hwnd());
    }
    view::draw(&mut app, &mut ui)?;
    if let Some(target) = dialog
        && !glaze_desktop::file_dialogs::claimed(target)
    {
        return Ok(());
    }
    let mut focus = dialog.map(|target| dialog::Focus::new(app.surface.hwnd(), target));
    if focus.is_some() {
        // On screen at once. The keyboard follows when the dialog is ready to let go of it.
        app.surface.show();
    } else if carried.is_none() {
        app.show(no_activate);
    }
    if let Some(list) = selection_list {
        app.read_selection_mode(list);
    } else if let Some(rx) = details {
        app.backend.ask_shell(move |_| {
            Ok(rx
                .recv()
                .ok()
                .map(|start| backend::Reply::Picker(app::picker::Update::Ready(start))))
        });
    }
    // The first, opaque frame is drawn while hidden. Only request the compositor
    // plate once Windows can actually show it, even on a quiet, empty folder.
    if app.glass_active {
        view::draw(&mut app, &mut ui)?;
    }
    let state = std::rc::Rc::new(std::cell::RefCell::new((app, ui)));
    let weak = std::rc::Rc::downgrade(&state);
    native::set_geometry_hook(Some(Box::new(move |change| {
        if let Some(state) = weak.upgrade()
            && let Ok(mut state) = state.try_borrow_mut()
        {
            let (app, ui) = &mut *state;
            match change {
                native::GeometryChange::Window => {
                    if !app.handle_window_geometry() {
                        return;
                    }
                }
                native::GeometryChange::DragOver(x, y, accepts) => {
                    let (left, top) = native::origin(app.surface.hwnd());
                    let point = glaze_ui::Point::new((x - left) as f32, (y - top) as f32);
                    match app.drag_over(point, accepts, std::time::Instant::now()) {
                        Ok(true) => {}
                        Ok(false) => return,
                        Err(error) => app.fail(format!("{error:#}")),
                    }
                }
                native::GeometryChange::DragEnd => {
                    if !app.drag_end() {
                        return;
                    }
                }
                native::GeometryChange::Tab(message) => match app.tab_message(message) {
                    Ok((taken, changed)) => {
                        native::answer(taken);
                        if !changed {
                            return;
                        }
                    }
                    Err(error) => app.fail(format!("{error:#}")),
                },
            }
            if let Err(error) = view::draw(app, ui) {
                log::warn!("Files resize: {error:#}");
            }
        }
    })));
    let mut announced = carried.is_none();
    // Only as the person's own file manager: otherwise "show in folder" stays Explorer's.
    let mut listed = (dialog.is_none() && glaze_config::Config::load().is_ok_and(|c| c.experimental.files_default))
        .then(|| listed::Listed::new(HWND(hwnd as _), state.borrow().0.backend.shows()))
        .and_then(|listed| listed.map_err(|error| log::warn!("the list of shell windows: {error:#}")).ok());
    let mut frames = glaze_ui::Ticker::new()?;
    let mut message = MSG::default();
    while !state.borrow().0.closing {
        let mut redraw = false;
        let mut reload_look = false;
        // SAFETY: message storage is live and each retrieved message is dispatched on its owning UI thread.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                if message.message == WM_QUIT {
                    state.borrow_mut().0.closing = true;
                    break;
                }
                if message.message == reload {
                    reload_look = true;
                    continue;
                }
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        if reload_look && !state.borrow().0.closing {
            state.borrow_mut().0.reload_look()?;
            redraw = true;
        }
        while let Some((id, event)) = next_event() {
            let mut borrowed = state.borrow_mut();
            let (app, ui) = &mut *borrowed;
            match app.event(ui, id, event) {
                Ok(changed) => redraw |= changed,
                Err(error) => {
                    app.fail(format!("{error:#}"));
                    redraw = true;
                }
            }
            if let Some(items) = app.pending_drag.take() {
                // OLE may call our own drop target synchronously. Release the
                // app first so the target can scroll and update its hit map.
                let window = app.surface.hwnd();
                app.carrying = true;
                let picture = app.drag_picture(ui, items.len());
                if let Err(error) = view::draw(app, ui) {
                    log::warn!("Files drag: {error:#}");
                }
                drop(borrowed);
                let result = transfer::drag(window, &items, picture);
                let mut state = state.borrow_mut();
                state.0.carrying = false;
                match result {
                    Ok(true) => {
                        if let Err(error) = state.0.refresh() {
                            state.0.fail(format!("{error:#}"));
                        }
                    }
                    Ok(false) => {}
                    Err(error) => state.0.fail(format!("{error:#}")),
                }
                redraw = true;
            }
        }
        let mut borrowed = state.borrow_mut();
        let (app, ui) = &mut *borrowed;
        while let Some(input) = native::next() {
            let result = match input {
                native::Input::Character(character) => {
                    app.type_select(character);
                    Ok(())
                }
                native::Input::Back(forward) => app.travel(forward),
                native::Input::Key(key, modifiers) => app.key(ui, key, modifiers),
                native::Input::Carried(window) => {
                    app.spare_ready(window);
                    Ok(())
                }
            };
            if let Err(error) = result {
                app.fail(format!("{error:#}"));
            }
            redraw = true;
        }
        redraw |= app.replies()?;
        if let Some(listed) = &mut listed
            && let Some(location) = app.location.as_ref().filter(|_| app.carried_from.is_none())
        {
            listed.follow(&location.path);
        }
        let (moving, mut next) = app.tick();
        redraw |= moving;
        // What moves is drawn once for each refresh of the display.
        frames.schedule(moving);
        if moving {
            next = None;
        }
        if let Some(target) = dialog {
            if !glaze_desktop::file_dialogs::claimed(target) {
                break;
            }
            let wait = std::time::Duration::from_millis(
                if app.picker.as_ref().is_some_and(|p| p.pending) {
                    40
                } else {
                    400
                },
            );
            next = Some(next.map_or(wait, |d| d.min(wait)));
            if focus.as_mut().is_some_and(dialog::Focus::follow) {
                next = Some(std::time::Duration::from_millis(40));
            }
        }
        if let Some(source) = app.carried_from.filter(|_| carried.is_some()) {
            // Ready once the folder is in. Gone with the window the tab came from.
            if !announced && !app.loading {
                announced = tab_drag::announce(source, app.surface.hwnd());
            }
            // SAFETY: a query on a window that may have closed.
            if !unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(source)) }.as_bool()
            {
                break;
            }
            next = Some(next.unwrap_or(std::time::Duration::from_secs(1)));
        }
        if redraw && !app.closing {
            view::draw(app, ui)?;
        }
        if app.closing {
            break;
        }
        if app.rest.due() {
            app.let_go();
        }
        if let Some(at) = app.rest.at() {
            let left = at.saturating_duration_since(std::time::Instant::now());
            next = Some(next.map_or(left, |d| d.min(left)));
        }
        // No timer or periodic wake while idle: only the one rest after a frame.
        let timeout = next.map_or(u32::MAX, |d| {
            d.as_millis().clamp(1, u32::MAX as u128) as u32
        });
        drop(borrowed);
        // SAFETY: the thread waits on its own message queue with no borrowed kernel-handle array.
        glaze_desktop::health::wait(|| unsafe {
            MsgWaitForMultipleObjectsEx(Some(&[frames.handle()]), timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        });
    }
    transfer::flush();
    native::set_geometry_hook(None);
    drop(watches);
    drop(listed);
    drop(state);
    // SAFETY: all OLE windows and data objects have been released before balancing initialization.
    unsafe {
        OleUninitialize();
    }
    Ok(())
}
