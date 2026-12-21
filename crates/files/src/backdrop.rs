//! Files keeps one native host backdrop on its own UI thread. A folder window
//! can straddle displays or move in a Windows modal loop without waiting for
//! the wallpaper engine to capture a frame or reposition per-display overlays.
use glaze_ui::{
    glass::{Backdrop, GlassMaterial, Shape},
    platform::windows::{glass, system_backdrop::SystemBackdrop},
};
use std::rc::Rc;
use windows::Win32::{
    Foundation::{HWND, RECT},
    UI::WindowsAndMessaging::{GW_HWNDNEXT, GetWindow, GetWindowRect, IsIconic, IsWindowVisible},
};

#[derive(Clone, Copy)]
struct State {
    shape: Shape,
    radius: f32,
    scale: f32,
    material: GlassMaterial,
}

pub struct Client {
    system: Rc<SystemBackdrop>,
    current: Option<State>,
}

impl Client {
    pub fn new() -> Self {
        Self {
            system: glass::system(),
            current: None,
        }
    }

    pub fn available(&self) -> bool {
        self.system.available()
    }

    pub fn close(&mut self, hwnd: HWND) {
        if self.current.take().is_some() {
            self.system.close(hwnd);
        }
    }

    /// Windows already moves the layered bitmap. On a pure move, keep that
    /// bitmap and reposition only the frost, even inside the modal drag loop.
    pub fn follow_move(&mut self, hwnd: HWND, size: (u32, u32), scale: f32) -> bool {
        let Some(mut state) = self.current else {
            return false;
        };
        // SAFETY: the client belongs to this UI thread. These calls only read its state.
        if size != (state.shape.width as u32, state.shape.height as u32)
            || state.scale != scale
            || unsafe { IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() }
            || state.radius != glaze_ui::app_window::corner_radius(hwnd)
        {
            return false;
        }
        (state.shape.x, state.shape.y) = crate::native::origin(hwnd);
        self.sync(hwnd, state.shape, state.radius, state.scale, state.material)
    }

    /// The first frame, failed composition and an interrupted move all use
    /// the opaque face. Never reveal an uncovered area of the desktop.
    pub fn sync(
        &mut self,
        hwnd: HWND,
        shape: Shape,
        radius: f32,
        scale: f32,
        material: GlassMaterial,
    ) -> bool {
        if let Some(prior) = self.current {
            if prior.shape != shape || prior.radius != radius {
                self.system.place(hwnd, shape, radius);
            }
            if prior.material != material {
                self.system.material(hwnd, &material);
            }
        } else if !self.system.open(hwnd, shape, radius, &material) {
            return false;
        } else if !self.system.visibility(hwnd, true) {
            self.system.close(hwnd);
            return false;
        }
        self.current = Some(State {
            shape,
            radius,
            scale,
            material,
        });
        self.system.follow(hwnd);
        if self
            .system
            .window(hwnd)
            .is_some_and(|frost| covers(hwnd, frost, shape))
        {
            return true;
        }
        self.close(hwnd);
        false
    }
}

fn covers(client: HWND, frost: HWND, shape: Shape) -> bool {
    let mut bounds = RECT::default();
    // SAFETY: a read-only query of our own frost with a writable local rectangle.
    unsafe {
        IsWindowVisible(frost).as_bool()
            && GetWindow(client, GW_HWNDNEXT).is_ok_and(|next| next == frost)
            && GetWindowRect(frost, &mut bounds).is_ok()
            && bounds.left == shape.x
            && bounds.top == shape.y
            && bounds.right == shape.x + shape.width
            && bounds.bottom == shape.y + shape.height
    }
}
