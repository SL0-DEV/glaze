//! One worker per picker. All calls that wait for the other application, including
//! reading the name and the filters, stay on this worker.
use crate::app::picker::{Answer, Filter, Mode, RECENT, Request};
use anyhow::{Context, Result, ensure};
use glaze_desktop::file_dialogs as lease;
use std::{
    path::Path,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{Com::*, Variant::VARIANT},
        UI::{Accessibility::*, Input::KeyboardAndMouse::{GetFocus, SetFocus}, WindowsAndMessaging::*},
    },
    core::{BOOL, HSTRING},
};

struct Dialog {
    window: HWND,
    edit: HWND,
    ok: HWND,
    types: Option<HWND>,
    current: usize,
    mode: Mode,
    list: HWND,
    extras: Vec<HWND>,
}

pub struct Start {
    pub request: Request,
    pub path: String,
    pub list: usize,
}

pub fn connect(window: usize) -> Result<mpsc::Receiver<Start>> {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("picker".into())
        .spawn(move || {
            let h = HWND(window as _);
            let _ = serve(h, tx);
            lease::release(h);
        })?;
    Ok(rx)
}

fn serve(h: HWND, tx: mpsc::Sender<Start>) -> Result<()> {
    let _com = crate::shell::Apartment::new()?;
    let started = Instant::now();
    while !lease::claimed(h) && started.elapsed() < Duration::from_millis(400) {
        thread::sleep(Duration::from_millis(5));
    }
    ensure!(lease::claimed(h), "Not our dialog");
    let (answers, rx) = mpsc::channel();
    let mut announced = false;
    loop {
        ensure!(
            lease::claimed(h) && started.elapsed() < Duration::from_secs(3),
            "Dialog unavailable"
        );
        // SAFETY: only testing visibility of an externally owned window.
        if unsafe { IsWindowVisible(h) }.as_bool() {
            break;
        }
        if !announced && let Some(header) = header(h, answers.clone()) {
            tx.send(header)
                .map_err(|_| anyhow::anyhow!("Picker closed"))?;
            announced = true;
        }
        thread::sleep(Duration::from_millis(5));
    }
    let (dialog, start) = Dialog::read(h, answers)?;
    tx.send(start)
        .map_err(|_| anyhow::anyhow!("Picker closed"))?;
    let Ok(answer) = rx.recv() else { return Ok(()) };
    ensure!(lease::claimed(h), "Dialog closed");
    match answer {
        Answer::Windows => return Ok(()),
        // What the button does is the program's own. If the dialog stays open, Windows shows it.
        Answer::Extra(i) => {
            let button = dialog.extras.get(i).copied().context("No such button")?;
            // SAFETY: a pointer-free click on a child of the claimed dialog.
            unsafe { PostMessageW(Some(button), BM_CLICK, WPARAM(0), LPARAM(0))? }
        }
        Answer::Cancel => {
            // SAFETY: a pointer-free cancellation request to the claimed dialog.
            unsafe { PostMessageW(Some(h), WM_COMMAND, WPARAM(2), LPARAM(0))? }
        }
        Answer::Choose {
            paths,
            filter,
            replace,
        } => dialog.submit(&paths, filter, replace)?,
    }
    wait_for_close(h, None)
}

// Show the actual title and action while Windows resolves the starting folder.
// No selection can be made until the complete controls have been validated.
fn header(h: HWND, answers: mpsc::Sender<Answer>) -> Option<Start> {
    let mut mode = None;
    let mut ok = None;
    let mut view = false;
    for c in children(h) {
        // SAFETY: queries on child handles of this candidate only.
        let (id, style) = unsafe { (GetDlgCtrlID(c), GetWindowLongW(c, GWL_STYLE) as u32) };
        if style & WS_VISIBLE.0 == 0 {
            continue;
        }
        match (class(c).as_str(), id) {
            ("DirectUIHWND" | "DUIViewWndClassName", _) => view = true,
            ("Edit", 1148) => mode = Some(Mode::Open),
            ("Edit", 1152) => mode = Some(Mode::Folder),
            ("Edit", 1001) | ("Button", 1028) => mode = Some(Mode::Save),
            ("Button", 1) => ok = Some(c),
            _ => {}
        }
    }
    if !view {
        return None;
    }
    // Standard captions are readable while the dialog thread is busy loading.
    let caption = |window| {
        let mut buf = [0; 512];
        // SAFETY: GetWindowTextW receives the length of this local buffer.
        let n = unsafe { GetWindowTextW(window, &mut buf) };
        String::from_utf16_lossy(&buf[..n as usize])
    };
    let title = caption(h);
    let button = caption(ok?).replace('&', "");
    if title.is_empty() || button.is_empty() {
        return None;
    }
    Some(Start {
        path: String::new(),
        list: 0,
        request: Request {
            mode: mode?,
            title,
            button,
            name: String::new(),
            filters: vec![],
            current: 0,
            extras: vec![],
            answers,
        },
    })
}

fn children(h: HWND) -> Vec<HWND> {
    unsafe extern "system" fn collect(h: HWND, data: LPARAM) -> BOOL {
        // SAFETY: EnumChildWindows calls synchronously with our borrowed vector.
        unsafe { &mut *(data.0 as *mut Vec<HWND>) }.push(h);
        true.into()
    }
    let mut items = Vec::new();
    // SAFETY: items outlives every callback.
    let _ = unsafe { EnumChildWindows(Some(h), Some(collect), LPARAM((&raw mut items) as isize)) };
    items
}

fn class(h: HWND) -> String {
    let mut buf = [0; 80];
    // SAFETY: GetClassNameW receives the length of this buffer.
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n as usize])
}

fn send(h: HWND, msg: u32, w: usize, l: isize) -> Result<usize> {
    let mut result = 0;
    // SAFETY: only system-marshalled messages. Text buffers live until the
    // synchronous call returns; the receiving application is another process.
    let ok = unsafe {
        SendMessageTimeoutW(
            h,
            msg,
            WPARAM(w),
            LPARAM(l),
            SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
            400,
            Some(&mut result),
        )
    };
    ensure!(ok.0 != 0, "Dialog did not respond");
    Ok(result)
}

/// A plain button, not a check box or a choice.
fn pushes(h: HWND) -> bool {
    // SAFETY: a query on a child handle.
    matches!(unsafe { GetWindowLongW(h, GWL_STYLE) } & BS_TYPEMASK, BS_PUSHBUTTON | BS_DEFPUSHBUTTON)
}

fn text(h: HWND, item: Option<usize>) -> Result<String> {
    let mut buf = vec![0u16; 32768];
    let ptr = buf.as_mut_ptr() as isize;
    let n = if let Some(index) = item {
        ensure!(
            send(h, CB_GETLBTEXTLEN, index, 0)? < buf.len() - 1,
            "Invalid file type"
        );
        send(h, CB_GETLBTEXT, index, ptr)?
    } else {
        send(h, WM_GETTEXT, buf.len(), ptr)?
    };
    ensure!(n < buf.len() - 1, "Invalid text");
    Ok(String::from_utf16(&buf[..n])?)
}

impl Dialog {
    fn read(h: HWND, answers: mpsc::Sender<Answer>) -> Result<(Self, Start)> {
        let mut edit = None;
        let mut ok = None;
        let mut cancel = false;
        let mut types = None;
        let mut combos = Vec::new();
        let mut address = None;
        let mut list = None;
        let mut view = false;
        let mut extras = Vec::new();
        for c in children(h) {
            // SAFETY: these are queries on enumerated child handles.
            let id = unsafe { GetDlgCtrlID(c) };
            if !unsafe { IsWindowVisible(c) }.as_bool() {
                continue;
            }
            match (class(c).as_str(), id) {
                ("Edit", 1148 | 1001 | 1152) if edit.is_none() => {
                    edit = Some((
                        c,
                        match id {
                            1148 => Mode::Open,
                            1001 => Mode::Save,
                            _ => Mode::Folder,
                        },
                    ))
                }
                ("Button", 1) => ok = Some(c),
                ("Button", 2) => cancel = true,
                ("ComboBox", 1136) => types = Some(c),
                ("ComboBox", 0) => combos.push(c),
                ("ComboBox" | "ComboBoxEx32", 1148) => {}
                ("ToolbarWindow32", 1001) => address = Some(c),
                ("DUIViewWndClassName", _) => view = true,
                ("SHELLDLL_DefView", 1121) => list = Some(c),
                ("Static", 1089 | 1090) => {}
                // A button of the program's own, as "Upload from mobile" in Edge, holds no choice
                // that could get lost: it goes to the menu. An empty label stands beside it.
                ("Button", _) if pushes(c) => extras.push(c),
                ("Static", _) if text(c, None)?.trim().is_empty() => {}
                (
                    "Edit" | "Button" | "ComboBox" | "ComboBoxEx32" | "Static" | "ListBox"
                    | "SysLink" | "SysDateTimePick32",
                    _,
                ) => anyhow::bail!("Custom controls"),
                _ => {}
            }
        }
        let (edit, mode) = edit.context("No file name")?;
        let ok = ok.context("No action")?;
        let list = list.context("No file list")?;
        ensure!(view && cancel && lease::claimed(h), "Not a common dialog");
        if mode == Mode::Save {
            ensure!(
                types.is_none() && matches!(combos.len(), 1 | 2),
                "Custom file type"
            );
            types = combos.get(1).copied();
        } else {
            ensure!(combos.is_empty(), "Custom control")
        }
        let place = text(address.context("Missing address")?, None)?;
        ensure!(!place.is_empty(), "Address not ready");
        let mut filters = vec![];
        let mut current = 0;
        if let Some(combo) = types {
            let count = send(combo, CB_GETCOUNT, 0, 0)?;
            ensure!(count <= 128, "Too many types");
            if count > 0 {
                current = send(combo, CB_GETCURSEL, 0, 0)?;
                ensure!(current < count, "Unknown type");
                for i in 0..count {
                    filters.push(Filter::parse(text(combo, Some(i))?).context("Unknown pattern")?);
                }
            }
        }
        let title = text(h, None)?;
        let button = text(ok, None)?.replace('&', "");
        let name = text(edit, None)?;
        let labels = extras.iter().map(|&b| Ok(text(b, None)?.replace('&', "").trim().to_owned())).collect::<Result<Vec<_>>>()?;
        ensure!(labels.iter().all(|label| !label.is_empty()), "A button without a name");
        let path = located(&place)
            .map(str::to_owned)
            .or_else(|| known(&place))
            .or_else(|| (mode == Mode::Open).then(|| RECENT.into()))
            .context("Unknown save folder")?;
        ensure!(!title.is_empty() && !button.is_empty(), "Incomplete dialog");
        let request = Request {
            mode,
            title,
            button,
            name,
            filters,
            current,
            extras: labels,
            answers,
        };
        Ok((
            Self {
                window: h,
                edit,
                ok,
                types,
                current,
                mode,
                list,
                extras,
            },
            Start {
                request,
                path,
                list: list.0 as usize,
            },
        ))
    }

    fn submit(&self, paths: &[String], filter: usize, replace: bool) -> Result<()> {
        let h = self.window;
        // SAFETY: check that every target still belongs to the marked window.
        ensure!(
            lease::claimed(h)
                && unsafe {
                    IsChild(h, self.edit).as_bool()
                        && IsChild(h, self.ok).as_bool()
                        && IsChild(h, self.list).as_bool()
                },
            "Dialog changed"
        );
        if filter != self.current
            && let Some(combo) = self.types
        {
            // SAFETY: this is the combo's own parent and control id.
            let (parent, id) = unsafe { (GetParent(combo)?, GetDlgCtrlID(combo)) };
            ensure!(
                send(combo, CB_SETCURSEL, filter, 0)? == filter,
                "Type unavailable"
            );
            send(
                parent,
                WM_COMMAND,
                id as usize | ((CBN_SELCHANGE as usize) << 16),
                combo.0 as isize,
            )?;
        }
        ensure!(
            !paths.is_empty()
                && paths
                    .iter()
                    .all(|s| Path::new(s).is_absolute() && !s.contains('"')),
            "Invalid path"
        );
        let value = if paths.len() == 1 {
            paths[0].clone()
        } else {
            format!("\"{}\"", paths.join("\" \""))
        };
        let wide = HSTRING::from(&value);
        ensure!(
            send(self.edit, WM_SETTEXT, 0, wide.as_ptr() as isize)? != 0
                && text(self.edit, None)? == value
                && lease::claimed(h),
            "Name not accepted"
        );
        // SAFETY: pointer-free, posted because Windows may now ask a question.
        unsafe { PostMessageW(Some(self.ok), BM_CLICK, WPARAM(0), LPARAM(0))? }
        if replace && self.mode == Mode::Save {
            wait_for_close(h, Some(&value))?
        }
        Ok(())
    }
}

fn wait_for_close(h: HWND, mut replace: Option<&str>) -> Result<()> {
    let start = Instant::now();
    while lease::claimed(h) && start.elapsed() < Duration::from_secs(2) {
        if let Some(popup) = asked(h) {
            let Some(path) = replace.take() else { break };
            confirm(h, popup, path)?;
        }
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// A visible question of the dialog's own thread over it. Files belongs to the dialog too.
fn asked(dialog: HWND) -> Option<HWND> {
    unsafe extern "system" fn look(h: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the pair below, alive during the enumeration; the rest are queries.
        unsafe {
            let (dialog, popup) = &mut *(found.0 as *mut (HWND, Option<HWND>));
            let style = WINDOW_STYLE(GetWindowLongPtrW(h, GWL_STYLE) as u32);
            if GetWindow(h, GW_OWNER).is_ok_and(|o| o == *dialog)
                && style.contains(WS_VISIBLE)
                && !style.contains(WS_DISABLED)
            {
                *popup = Some(h);
            }
            popup.is_none().into()
        }
    }
    let mut found = (dialog, None);
    // SAFETY: a synchronous enumeration with a pointer to a local.
    unsafe {
        let thread = GetWindowThreadProcessId(dialog, None);
        let _ = EnumThreadWindows(thread, Some(look), LPARAM(&raw mut found as isize));
    }
    found.1
}

/// The folder in "Address: Documents": the person's own ones are shown by the name they have in
/// the language of Windows.
fn known(address: &str) -> Option<String> {
    use windows::Win32::UI::Shell::*;
    [
        FOLDERID_Desktop,
        FOLDERID_Documents,
        FOLDERID_Downloads,
        FOLDERID_Pictures,
        FOLDERID_Videos,
        FOLDERID_Music,
    ]
    .iter()
    .filter_map(crate::shell::known_folder)
    .find(|path| {
        crate::shell::item(path).and_then(|i| crate::shell::display(&i, SIGDN_NORMALDISPLAY)).is_ok_and(|name| {
            !name.is_empty()
                && address.trim_end().strip_suffix(&*name).is_some_and(|before| {
                    before.trim_end().is_empty() || before.trim_end().ends_with([':', '：'])
                })
        })
    })
}

/// The path in "Address: C:\\Users", whatever the word before it is.
fn located(address: &str) -> Option<&str> {
    let drive = address.find(":\\").and_then(|i| i.checked_sub(1));
    let path = address.get(drive.or_else(|| address.find("\\\\"))?..)?.trim_end();
    Path::new(path).is_absolute().then_some(path)
}

/// One of the dialogs' own sentences, in the language Windows shows them in.
fn said(id: u32) -> Result<String> {
    use windows::{Win32::System::LibraryLoader::*, core::w};
    let mut buf = [0; 512];
    // SAFETY: the library is only read for its text, and the buffer outlives the call.
    let n = unsafe {
        let library = LoadLibraryExW(w!("comdlg32.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
        let n = LoadStringW(
            Some(library.into()),
            id,
            windows::core::PWSTR(buf.as_mut_ptr()),
            buf.len() as i32,
        );
        let _ = FreeLibrary(library);
        n
    };
    ensure!(n > 0, "Unknown sentence");
    Ok(String::from_utf16_lossy(&buf[..n as usize]).replace("\r\n", "\n"))
}
const REPLACE_TITLE: u32 = 435;
const REPLACE_QUESTION: u32 = 257;

fn automation() -> Result<IUIAutomation> {
    // SAFETY: the calling worker has initialized COM.
    Ok(unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }?)
}

pub fn several(list: usize) -> Result<bool> {
    let ui = automation()?;
    // SAFETY: only query the list inside this dialog's shell view.
    unsafe {
        let root = ui.ElementFromHandle(HWND(list as _))?;
        let condition = ui.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &VARIANT::from(UIA_ListControlTypeId.0),
        )?;
        let items = root.FindFirst(TreeScope_Descendants, &condition)?;
        let selection: IUIAutomationSelectionPattern =
            items.GetCurrentPatternAs(UIA_SelectionPatternId)?;
        Ok(selection.CurrentCanSelectMultiple()?.as_bool())
    }
}

fn confirm(dialog: HWND, popup: HWND, path: &str) -> Result<()> {
    let name = Path::new(path)
        .file_name()
        .context("Missing name")?
        .to_string_lossy();
    let expected = said(REPLACE_QUESTION)?.replace("%1", &name);
    let title = said(REPLACE_TITLE)?;
    let ui = automation()?;
    // SAFETY: never send a generic Yes. Match the owner, thread, question and
    // both task-dialog buttons, then invoke that particular automation element.
    unsafe {
        ensure!(
            GetWindow(popup, GW_OWNER)? == dialog
                && GetWindowThreadProcessId(dialog, None) == GetWindowThreadProcessId(popup, None)
                && class(popup) == "#32770"
                && text(popup, None)? == title,
            "Other prompt"
        );
        let root = ui.ElementFromHandle(popup)?;
        let items = root.FindAll(TreeScope_Descendants, &ui.ControlViewCondition()?)?;
        let mut yes = None;
        let mut no = false;
        let mut question = false;
        for i in 0..items.Length()? {
            let item = items.GetElement(i)?;
            match item.CurrentAutomationId()?.to_string().as_str() {
                "ContentText" => {
                    question = item.CurrentName()?.to_string().replace("\r\n", "\n") == expected
                }
                // Named after what they answer, IDYES and IDNO, in every language.
                "CommandButton_6" => yes = Some(item),
                "CommandButton_7" => no = true,
                "MainIcon" | "TitleBar" => {}
                "" if item.CurrentControlType()? == UIA_TitleBarControlTypeId => {}
                _ => anyhow::bail!("Unexpected control"),
            }
        }
        ensure!(
            no && question
                && lease::claimed(dialog)
                && asked(dialog) == Some(popup),
            "Other question"
        );
        let invoke: IUIAutomationInvokePattern = yes
            .context("Missing Yes")?
            .GetCurrentPatternAs(UIA_InvokePatternId)?;
        invoke.Invoke()?;
    }
    Ok(())
}

/// Puts Files, still hidden, in the middle of the dialog's screen and makes it the dialog's own
/// window: it stands in front of the program that asked, comes back with it, and goes with it.
pub fn place(window: HWND, dialog: HWND, scale: f32) -> Result<()> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: place our own still-hidden window on the original dialog's monitor.
    unsafe {
        GetMonitorInfoW(
            MonitorFromWindow(dialog, MONITOR_DEFAULTTONEAREST),
            &mut info,
        )
        .ok()?;
        let r = info.rcWork;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let (width, height) = ((960. * scale) as i32, (640. * scale) as i32);
        SetWindowLongPtrW(window, GWLP_HWNDPARENT, dialog.0 as isize);
        let style = GetWindowLongW(window, GWL_EXSTYLE) as u32;
        SetWindowLongW(
            window,
            GWL_EXSTYLE,
            ((style | WS_EX_TOOLWINDOW.0) & !WS_EX_APPWINDOW.0) as i32,
        );
        SetWindowPos(
            window,
            None,
            r.left + (w - width).max(0) / 2,
            r.top + (h - height).max(0) / 2,
            width.min(w),
            height.min(h),
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_FRAMECHANGED,
        )?;
    }
    Ok(())
}

/// Gives Files the keyboard whenever the unseen dialog gets it: at first, and when the person
/// clicks the program that waits for it.
pub struct Focus {
    window: HWND,
    dialog: HWND,
    waits: bool,
    /// Wakes this thread when a window of the program comes to the front.
    hook: HWINEVENTHOOK,
}

impl Focus {
    pub fn new(window: HWND, dialog: HWND) -> Self {
        unsafe extern "system" fn woke(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {}
        // SAFETY: a callback without state, taken back in `drop`, for one process only.
        let hook = unsafe {
            SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(woke), process(dialog), 0, WINEVENT_OUTOFCONTEXT)
        };
        Self { window, dialog, waits: true, hook }
    }

    /// Looks who has the keyboard, and says whether to look again soon. While the dialog is busy
    /// it isn't asked: their threads share their input now, so this one would wait with it.
    pub fn follow(&mut self) -> bool {
        // SAFETY: queries, an empty message with a limit, and a request for our own window.
        unsafe {
            let front = GetForegroundWindow();
            if front == self.window {
                // The dialog can have let go of the keyboard after this window came to the front:
                // then nobody has it.
                if GetFocus() != self.window {
                    let _ = SetFocus(Some(self.window));
                }
                self.waits = false;
            } else if front == self.dialog || (self.waits && process(front) == process(self.dialog)) {
                self.waits = true;
                let ready = IsWindowVisible(self.dialog).as_bool()
                    && SendMessageTimeoutW(self.dialog, WM_NULL, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 20, None).0 != 0;
                if ready {
                    let _ = SetForegroundWindow(self.window);
                }
            }
        }
        self.waits
    }
}

impl Drop for Focus {
    fn drop(&mut self) {
        // SAFETY: our hook, on the thread that set it.
        let _ = unsafe { UnhookWinEvent(self.hook) };
    }
}

fn process(window: HWND) -> u32 {
    let mut id = 0;
    // SAFETY: a query into a local.
    unsafe { GetWindowThreadProcessId(window, Some(&mut id)) };
    id
}

#[test]
fn the_address_and_the_question_are_read_in_any_language() {
    assert_eq!(located("Address: C:\\Users"), Some("C:\\Users"));
    assert_eq!(located("Adresse\u{a0}: D:\\"), Some("D:\\"));
    assert_eq!(located("العنوان: \\\\nas\\a"), Some("\\\\nas\\a"));
    assert_eq!(located("Address: Documents"), None);
    // Windows still has both sentences where they were.
    assert!(said(REPLACE_QUESTION).unwrap().contains("%1"));
    assert!(!said(REPLACE_TITLE).unwrap().is_empty());
}
