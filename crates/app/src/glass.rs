//! The frosted window: an alpha canvas over the blur Windows draws under it. The shared host
//! uses it, and so does Studio, which has a window loop of its own.
use crate::{backdrop, native};
use anyhow::Result;
use glaze_ui::{
    DisplayList, GlassMaterial, Op, Rect, Rgba, Surface, Ui, glass::Shape, layered_app::LayeredApp,
};
use std::time::{Duration, Instant};
use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::IsIconic};

pub struct Glass {
    canvas: LayeredApp,
    client: backdrop::Client,
    on: bool,
}

impl Glass {
    pub fn new(surface: &Surface) -> Result<Self> {
        Ok(Self {
            canvas: LayeredApp::new(surface)?,
            client: backdrop::Client::new(),
            on: false,
        })
    }

    /// Whether the window is an alpha canvas now, so frames go through [`Self::present`].
    pub fn on(&self) -> bool {
        self.on
    }

    /// Puts the frost under the window as it is now, or falls back to the opaque window.
    /// Returns whether content may let it through. Measure the client area after this.
    pub fn prepare(
        &mut self,
        surface: &mut Surface,
        material: Option<GlassMaterial>,
        underlay: Option<HWND>,
        keep_layered: bool,
    ) -> bool {
        let hwnd = surface.hwnd();
        // SAFETY: a query of our own window.
        let shown = surface.is_visible() && !unsafe { IsIconic(hwnd) }.as_bool();
        let Some(mut material) = material.filter(|_| self.client.available()) else {
            self.client.close(hwnd);
            self.set(surface, keep_layered && shown);
            return false;
        };
        // A minimized or hidden window keeps the canvas it has. Switching it moves the window,
        // which asks for a frame, which would switch it again, for as long as it is away.
        if !shown {
            self.client.close(hwnd);
            return false;
        }
        // The layered style changes the client area, so measure after it.
        self.set(surface, true);
        let (width, height) = surface.client_size();
        if width == 0 || height == 0 {
            self.client.close(hwnd);
            return false;
        }
        let (x, y) = native::origin(hwnd);
        let shape = Shape {
            x,
            y,
            width: width as i32,
            height: height as i32,
        };
        let scale = surface.scale();
        material.blur *= scale;
        let radius = glaze_ui::app_window::corner_radius(hwnd);
        self.client.sync_below(hwnd, underlay, shape, radius, scale, material)
    }

    pub(crate) fn set(&mut self, surface: &mut Surface, on: bool) {
        if self.on != on {
            self.on = on;
            self.canvas.set_enabled(on);
            if !on {
                surface.release();
            }
        }
    }

    /// On a pure move the window keeps its picture and only the frost follows. False when the
    /// window needs a new frame.
    pub fn follow_move(&mut self, surface: &Surface, underlay: Option<HWND>) -> bool {
        self.client
            .follow_move_below(surface.hwnd(), underlay, surface.client_size(), surface.scale())
    }

    /// Lets go of the window's pixels, on either canvas, while nothing in it moves.
    pub fn rest(&mut self, surface: &mut Surface) {
        if self.on {
            self.canvas.rest();
        } else {
            surface.rest();
        }
        native::trim();
    }

    /// Shows a frame of `size` on the alpha canvas, cut to the window's round corners.
    pub fn present(&mut self, surface: &mut Surface, ui: &mut Ui, mut list: DisplayList, size: (u32, u32)) -> Result<bool> {
        list.ops = vec![Op::RoundedClipped {
            rect: Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32),
            radius: glaze_ui::app_window::corner_radius(surface.hwnd()),
            ops: list.ops.into(),
        }];
        self.canvas.present(surface, ui, list)
    }
}

/// When a window's pixels can go: a while after its last frame, so that hovers and animations
/// in between never wait for a whole one.
#[derive(Default)]
pub struct Rest(Option<Instant>);
impl Rest {
    const AFTER: Duration = Duration::from_secs(4);

    pub fn drawn(&mut self) {
        self.0 = Some(Instant::now());
    }
    /// When to look again.
    pub fn at(&self) -> Option<Instant> {
        self.0.map(|drawn| drawn + Self::AFTER)
    }
    /// True once, when the time has come.
    pub fn due(&mut self) -> bool {
        self.0.take_if(|drawn| drawn.elapsed() >= Self::AFTER).is_some()
    }
}

/// Two owners each switched the canvas of a minimized window, one on and one off, which kept
/// a core half busy until it came back.
#[test]
fn a_window_that_is_away_keeps_its_canvas() -> Result<()> {
    let mut surface = Surface::new(glaze_ui::Kind::App { min: (100, 100) }, "Glass", glaze_ui::Role::Window)?;
    let mut glass = Glass::new(&surface)?;
    if !glass.client.available() {
        return Ok(()); // this Windows draws no blur, so nothing ever switches
    }
    let material = GlassMaterial { clarity: 0.5, blur: 20.0, refraction: 0.0, highlight: 0.0, tint: Rgba::TRANSPARENT };
    for on in [false, true] {
        glass.set(&mut surface, on);
        assert!(!glass.prepare(&mut surface, Some(material), None, false));
        assert_eq!(glass.on(), on);
    }
    Ok(())
}

/// The surface colour over the frost. A uniformly bright window stays bright even when fully
/// blurred, so enough of the surface stays behind text.
pub fn wash(dark: bool, tint: Rgba) -> Rgba {
    let base = if dark { 0.56 } else { 0.40 };
    crate::parts::ground(dark, tint).with_alpha(base + (1.0 - base) * 0.6 * tint.a)
}
