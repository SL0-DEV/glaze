//! Run on a private, never switched-to desktop so focus stays off the user's desktop.
use super::*;

#[link(name = "user32")]
unsafe extern "system" {
    fn CreateDesktopW(name: PCWSTR, device: usize, mode: usize, flags: u32, access: u32, security: usize) -> isize;
    fn SetThreadDesktop(desktop: isize) -> i32;
    fn CloseDesktop(desktop: isize) -> i32;
}

#[test]
fn visible_typing() -> Result<()> {
    let _one = alone();
    let name = HSTRING::from(format!("NotesTest{}", std::process::id()));
    // SAFETY: an independent desktop, only bound to the new thread until it exits.
    unsafe {
        let desk = CreateDesktopW(PCWSTR(name.as_ptr()), 0, 0, 0, 0x1ff, 0);
        ensure!(desk != 0, "could not create test desktop");
        let result = std::thread::spawn(move || -> Result<()> {
            ensure!(SetThreadDesktop(desk) != 0, "could not enter test desktop");
            windows::Win32::System::Ole::OleInitialize(None)?;
            LoadLibraryW(w!("Msftedit.dll"))?;
            let parent = CreateWindowExW(WS_EX_TOOLWINDOW, w!("STATIC"), w!(""), WS_POPUP | WS_CLIPCHILDREN,
                0, 0, 460, 300, None, None, None, None)?;
            let _ = ShowWindow(parent, SW_SHOWNOACTIVATE);
            let _ = SetWindowSubclass(parent, Some(hook), 0, 0);
            let dc = GetDC(Some(parent));
            let src = CreateCompatibleDC(Some(dc));
            let bitmap = CreateCompatibleBitmap(dc, 460, 300);
            let old = SelectObject(src, bitmap.into());
            let _ = PatBlt(src, 0, 0, 460, 300, WHITENESS);
            ReleaseDC(Some(parent), dc);
            let present = || UpdateLayeredWindow(
                parent, None, None, Some(&SIZE { cx: 460, cy: 300 }), Some(src),
                Some(&POINT::default()), COLORREF(0), None, ULW_OPAQUE,
            );
            for glass in [false, true] {
                if glass {
                    SetWindowLongPtrW(parent, GWL_EXSTYLE, (WS_EX_LAYERED | WS_EX_TOOLWINDOW).0 as isize);
                    present()?;
                }
                let code = glaze_writing::code::rules("rs").context("Rust rules")?;
                for dress in [None, Some(Dress::Markdown), Some(Dress::Code(code))] {
                    let e = Editor::new(parent, "", dress).context("creating editor")?;
                    for zoom in [100, 150] {
                        for scheme in [glaze_app::glaze_ui::Scheme::Dark, glaze_app::glaze_ui::Scheme::Light] {
                            eprintln!("glass={glass}, zoom={zoom}, scheme={scheme:?}, dressed={}", dress.is_some());
                            let theme = Theme::new(glaze_app::glaze_ui::Style::Liquid, scheme, glaze_app::glaze_ui::Rgba::new(0., 0.5, 1., 1.));
                            let place = || e.place(Rect::new(0., 0., 450., 260.), &theme, "", 16, zoom, true);
                            place();
                            let _ = SetFocus(Some(e.hwnd));
                            if e.len() != 0 {
                                check(&e, &theme, true)?;
                            }
                            e.all();
                            e.replace("");
                            check(&e, &theme, false)?;
                            for _ in 0..5 {
                                e.type_unit(b'M' as u16);
                            }
                            assert_eq!(e.text()?, "MMMMM");
                            if glass {
                                present()?;
                            }
                            check(&e, &theme, true)?;
                            let _ = SetFocus(Some(parent));
                            e.hide();
                            place();
                            let _ = SetFocus(Some(e.hwnd));
                            check(&e, &theme, true)?;
                        }
                    }
                }
            }
            SelectObject(src, old);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(src);
            DestroyWindow(parent)?;
            windows::Win32::System::Ole::OleUninitialize();
            Ok(())
        }).join();
        CloseDesktop(desk);
        result.expect("desktop test thread")
    }
}

fn check(e: &Editor, theme: &Theme, typed: bool) -> Result<()> {
    // SAFETY: read back this thread's editor, only on the private desktop.
    unsafe {
        let _ = UpdateWindow(e.hwnd);
        let mut state = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        GetGUIThreadInfo(GetWindowThreadProcessId(e.hwnd, None), &mut state)?;
        let mut caret = POINT::default();
        GetCaretPos(&mut caret)?;
        assert_eq!(state.hwndFocus, e.hwnd);
        assert_eq!(state.hwndCaret, e.hwnd);
        assert_eq!(caret.x, state.rcCaret.left);
        let dc = GetDC(Some(e.hwnd));
        let bg = GetPixel(dc, 5, 5).0;
        let mut ink = 0;
        if typed {
            for y in (caret.y..state.rcCaret.bottom).step_by(4) {
                for x in (caret.x - 35..caret.x).step_by(2) {
                    let pixel = GetPixel(dc, x, y).0;
                    if pixel != u32::MAX && (pixel & 255).abs_diff(bg & 255) > 80 {
                        ink += 1;
                    }
                }
            }
        }
        // Start a fresh blink cycle so sampling never depends on the timer's phase.
        HideCaret(Some(e.hwnd))?;
        let hidden = GetPixel(dc, caret.x, caret.y + 3);
        ShowCaret(Some(e.hwnd))?;
        let visible = GetPixel(dc, caret.x, caret.y + 3);
        ReleaseDC(Some(e.hwnd), dc);
        assert_eq!(bg, color(glaze_app::parts::paper(theme.dark(), theme.color.surface)).0);
        assert!(!typed || ink > 3, "missing typed text in {:?}", state.rcCaret);
        assert!((visible.0 & 255).abs_diff(hidden.0 & 255) > 80, "caret {:?} {visible:?} {hidden:?} typed={typed} flags={:?}", state.rcCaret, state.flags);
        Ok(())
    }
}
