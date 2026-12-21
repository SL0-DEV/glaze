//! Small HWND adapter for text selection, extra mouse buttons and shell-owned context menus.
use anyhow::{Result, ensure};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
};
use windows::{
    Win32::{
        Foundation::*,
        System::Com::*,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{HSTRING, Interface, PCSTR},
};

thread_local! {
    static INPUT: RefCell<VecDeque<Input>> = const { RefCell::new(VecDeque::new()) };
    static FIELD: Cell<bool> = const { Cell::new(false) };
    static CONTEXT: RefCell<Option<Context>> = const { RefCell::new(None) };
    static GEOMETRY_HOOK: RefCell<Option<GeometryHook>> = const { RefCell::new(None) };
}

pub enum GeometryChange {
    Window,
    DragOver(i32, i32),
}
type GeometryHook = Box<dyn FnMut(GeometryChange)>;

struct Context {
    three: Option<IContextMenu3>,
    two: Option<IContextMenu2>,
}

#[derive(Clone, Copy, Debug)]
pub struct Modifiers {
    pub control: bool,
    pub shift: bool,
    pub alt: bool,
}
impl Modifiers {
    pub fn read() -> Self {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        Self {
            // SAFETY: this reads the current UI thread key state without retaining pointers.
            control: unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0,
            // SAFETY: this reads the current UI thread key state without retaining pointers.
            shift: unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0,
            // SAFETY: this reads the current UI thread key state without retaining pointers.
            alt: unsafe { GetKeyState(VK_MENU.0 as i32) } < 0,
        }
    }
}
pub enum Input {
    Character(char),
    Back(bool),
    Key(u16, Modifiers),
}
pub fn next() -> Option<Input> {
    INPUT.with_borrow_mut(VecDeque::pop_front)
}
pub fn field(active: bool) {
    FIELD.set(active);
}
pub fn set_geometry_hook(hook: Option<GeometryHook>) {
    GEOMETRY_HOOK.with_borrow_mut(|slot| *slot = hook);
}

/// The window and OLE modal loops both run before the normal paint pump.
/// Take the hook while drawing to ignore nested geometry notifications.
pub fn geometry_changed(change: GeometryChange) {
    let hook = GEOMETRY_HOOK.with_borrow_mut(Option::take);
    if let Some(mut hook) = hook {
        hook(change);
        GEOMETRY_HOOK.with_borrow_mut(|slot| *slot = Some(hook));
    }
}

pub fn origin(hwnd: HWND) -> (i32, i32) {
    let mut point = POINT::default();
    // SAFETY: the live HWND is queried into a writable POINT local.
    let _ = unsafe { windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut point) };
    (point.x, point.y)
}

pub fn install(hwnd: HWND) -> Result<()> {
    ensure!(
        // SAFETY: this is our HWND and a static subclass procedure with no borrowed callback state.
        unsafe { SetWindowSubclass(hwnd, Some(subclass), 1, 0) }.as_bool(),
        "Installing Files input adapter"
    );
    Ok(())
}

unsafe extern "system" fn subclass(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    if matches!(
        msg,
        WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR
    ) {
        let result = CONTEXT.with_borrow(|menu| {
            menu.as_ref().map(|menu| {
                let mut result = LRESULT(0);
                // SAFETY: the original menu message is forwarded to its live COM handler with writable result storage.
                let handled = if let Some(menu) = &menu.three {
                    // SAFETY: forwards this menu's original message with valid result storage.
                    unsafe { menu.HandleMenuMsg2(msg, w, l, Some(&mut result)) }.is_ok()
                } else if let Some(menu) = &menu.two {
                    // SAFETY: forwards the original owner-draw/submenu message to its handler.
                    unsafe { menu.HandleMenuMsg(msg, w, l) }.is_ok()
                } else {
                    false
                };
                handled.then_some(result)
            })
        });
        if let Some(Some(result)) = result {
            return result;
        }
    }
    if msg == WM_CHAR && !FIELD.get() {
        let modifiers = Modifiers::read();
        if (!modifiers.control || modifiers.alt)
            && let Some(character) = char::from_u32(w.0 as u32).filter(|c| !c.is_control())
        {
            INPUT.with_borrow_mut(|input| input.push_back(Input::Character(character)));
        }
        return LRESULT(0);
    }
    // Snapshot modifiers while dispatching the key, before the queue drains its key-up. The
    // controller runs afterwards; GetKeyState there can already report a released Ctrl/Shift.
    if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
        let modifiers = Modifiers::read();
        let system = msg == WM_SYSKEYDOWN && matches!(w.0, 0x73 | 0x20);
        let app_shortcut = modifiers.control
            && matches!(
                w.0,
                0x31..=0x39 | 0x4c | 0x45 | 0x46 | 0x4e | 0x52 | 0x54 | 0x57 | 0x09
            )
            || matches!(w.0, 0x72..=0x74)
            || w.0 == 0x1b
            || matches!(w.0, 0x09 | 0x21 | 0x22 | 0x26 | 0x28);
        if !system && (!FIELD.get() || app_shortcut || modifiers.alt) {
            INPUT.with_borrow_mut(|input| input.push_back(Input::Key(w.0 as u16, modifiers)));
            return LRESULT(0);
        }
    }
    if msg == WM_XBUTTONUP {
        INPUT.with_borrow_mut(|input| input.push_back(Input::Back((w.0 >> 16) == 2)));
        return LRESULT(1);
    }
    // SAFETY: the original HWND message and parameters are forwarded unchanged to the next procedure.
    let result = unsafe { DefSubclassProc(hwnd, msg, w, l) };
    // Run after DefSubclassProc so corner preference and WM_SIZE/WM_MOVE settle once per change.
    if matches!(msg, WM_WINDOWPOSCHANGED | WM_SHOWWINDOW) {
        geometry_changed(GeometryChange::Window);
    }
    result
}

/// CF_UNICODETEXT, with ownership transferred only after SetClipboardData succeeds.
pub fn copy_text(owner: HWND, value: &str) -> Result<()> {
    use windows::Win32::System::{DataExchange::*, Memory::*};
    let text: Vec<u16> = value.encode_utf16().chain([0]).collect();
    // SAFETY: the clipboard is closed on every path; the movable allocation is unlocked before transfer.
    unsafe {
        OpenClipboard(Some(owner))?;
        let result = (|| -> Result<()> {
            let global = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2)?;
            let pointer = GlobalLock(global);
            if pointer.is_null() {
                let _ = GlobalFree(Some(global));
                anyhow::bail!("Allocating path clipboard");
            }
            std::ptr::copy_nonoverlapping(text.as_ptr(), pointer.cast(), text.len());
            let _ = GlobalUnlock(global);
            if let Err(error) = EmptyClipboard()
                .and_then(|()| SetClipboardData(13, Some(HANDLE(global.0))).map(|_| ()))
            {
                let _ = GlobalFree(Some(global));
                return Err(error.into());
            }
            Ok(())
        })();
        let _ = CloseClipboard();
        result
    }
}

struct Ids(Vec<*mut Common::ITEMIDLIST>);
impl Drop for Ids {
    fn drop(&mut self) {
        for id in &self.0 {
            // SAFETY: the shell task-allocated each PIDL. Release once after binding.
            unsafe { CoTaskMemFree(Some((*id).cast())) };
        }
    }
}
struct Popup(HMENU);
impl Drop for Popup {
    fn drop(&mut self) {
        // SAFETY: this popup menu is owned by this guard and destroyed once.
        let _ = unsafe { DestroyMenu(self.0) };
    }
}

/// Items from one directory can use its native extensions. For a search
/// spanning directories, absolute PIDLs are relative to the desktop.
pub fn selection_object<T: Interface>(owner: HWND, paths: &[String]) -> Result<T> {
    use anyhow::Context as _;
    ensure!(!paths.is_empty(), "No items selected");
    let mut ids = Ids(Vec::with_capacity(paths.len()));
    // SAFETY: all names, absolute PIDLs and their child pointers stay alive
    // through GetUIObjectOf. The returned COM interface owns its references.
    unsafe {
        for path in paths {
            let mut id = std::ptr::null_mut();
            SHParseDisplayName(&HSTRING::from(path), None, &mut id, 0, None)?;
            ids.0.push(id);
        }
        // Parentage in the shell namespace can differ from the path strings,
        // including on Home and in libraries.
        let mixed = if ids.0.len() == 1 {
            false
        } else {
            let root = ILClone(ids.0[0]);
            ensure!(
                !root.is_null(),
                "Couldn't copy the first item's shell identifier"
            );
            let mixed = !ILRemoveLastID(Some(root)).as_bool()
                || ids
                    .0
                    .iter()
                    .skip(1)
                    .any(|&id| !ILIsParent(root, id, true).as_bool());
            ILFree(Some(root));
            mixed
        };
        let parent: IShellFolder = if mixed {
            SHGetDesktopFolder()?
        } else {
            SHBindToParent(ids.0[0], None)?
        };
        let children: Vec<_> = if mixed {
            ids.0.iter().map(|&id| id.cast_const()).collect()
        } else {
            ids.0
                .iter()
                .map(|&id| ILFindLastID(id) as *const _)
                .collect()
        };
        parent
            .GetUIObjectOf(owner, &children, None)
            .context("Loading shell selection")
    }
}

/// The actual shell IContextMenu, including owner-drawn extensions and dynamic submenus.
pub fn context_menu(
    owner: HWND,
    paths: &[String],
    background: Option<&str>,
    at: (i32, i32),
) -> Result<()> {
    // SAFETY: this UI thread owns an initialized STA; PIDLs, menus and invoke strings outlive each shell call.
    unsafe {
        let menu: IContextMenu = if paths.is_empty() {
            let folder = crate::shell::item(background.unwrap_or("shell:Desktop"))?;
            let folder: IShellFolder = folder.BindToHandler(None, &BHID_SFObject)?;
            folder.CreateViewObject(owner)?
        } else {
            selection_object(owner, paths)?
        };
        let popup = Popup(CreatePopupMenu()?);
        menu.QueryContextMenu(popup.0, 0, 1, 0x7fff, CMF_NORMAL)
            .ok()?;
        CONTEXT.with_borrow_mut(|slot| {
            *slot = Some(Context {
                three: menu.cast().ok(),
                two: menu.cast().ok(),
            })
        });
        let command = TrackPopupMenuEx(
            popup.0,
            TPM_RETURNCMD.0 | TPM_RIGHTBUTTON.0,
            at.0,
            at.1,
            owner,
            None,
        )
        .0;
        CONTEXT.with_borrow_mut(|slot| *slot = None);
        if command > 0 {
            let info = CMINVOKECOMMANDINFO {
                cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
                hwnd: owner,
                lpVerb: PCSTR((command - 1) as usize as _),
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            menu.InvokeCommand(&info)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_selection_binds_a_menu_across_two_parent_folders() -> Result<()> {
        use anyhow::Context as _;
        let _sta = crate::shell::Apartment::new()?;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let paths =
            ["Cargo.toml", r"src\main.rs"].map(|p| root.join(p).to_string_lossy().into_owned());
        let _menu: IContextMenu = selection_object(HWND::default(), &paths).context("menu")?;
        let data = crate::transfer::data_object(&paths).context("data")?;
        let files = crate::transfer::files(&data).context("files")?;
        assert_eq!(files, paths);
        Ok(())
    }
}
