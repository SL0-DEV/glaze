//! Drag local pictures to another program.
use anyhow::{Result, ensure};
use glaze_desktop::drag::{self, Picture};
use glaze_ui::Image;
use std::path::PathBuf;

/// Run on the OLE thread, outside the view callback. A cancelled drag is not a drop.
pub fn pictures(paths: &[PathBuf], thumbnail: Option<&Image>) -> Result<bool> {
    ensure!(!paths.is_empty(), "Select a picture first");
    let known = crate::files::known_file(false, 0, 0)?;
    drag::files(paths, thumbnail.map(|image| preview(image, paths.len())), drag::COPY, Some(&known))
}

fn preview(image: &Image, count: usize) -> Picture {
    let scale = (156.0 / image.width.max(image.height) as f32).min(1.0);
    let w = (image.width as f32 * scale).round().max(1.0) as u32;
    let h = (image.height as f32 * scale).round().max(1.0) as u32;
    let mut small = crate::picture::cover(image, w, h);
    if count > 1 {
        // Render the count into the actual drag image so it follows across process boundaries.
        let digits = count.to_string();
        let font = [
            0x7b6f, 0x2492, 0x73e7, 0x73cf, 0x5bc9, 0x79cf, 0x79ef, 0x7249, 0x7bef, 0x7bcf,
        ];
        let width = digits.len() as u32 * 8 + 6;
        for y in 0..16.min(h) {
            for x in 0..width.min(w) {
                let on = x >= 4
                    && (3..13).contains(&y)
                    && (x - 4) % 8 < 6
                    && digits.as_bytes().get(((x - 4) / 8) as usize).is_some_and(|d| {
                        font[(d - b'0') as usize] & (1 << (14 - ((y - 3) / 2 * 3 + (x - 4) % 8 / 2))) != 0
                    });
                let i = ((y * w + x) * 4) as usize;
                small.pixels[i..i + 4].copy_from_slice(if on { &[255; 4] } else { &[32, 32, 32, 255] });
            }
        }
    }
    Picture { width: w, height: h, pixels: small.pixels, grab: (w as i32 / 2, h as i32 / 2) }
}
