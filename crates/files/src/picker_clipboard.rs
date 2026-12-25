use anyhow::{Context, Result, ensure};
use glaze_desktop::clipboard_file::{Clipboard, has_picture};
use windows::Win32::System::Ole::OleGetClipboard;

/// Which copy holds a picture now, if one does.
pub fn sequence() -> Option<u32> {
    has_picture().then(glaze_desktop::clipboard_file::sequence)
}

pub fn path() -> Result<String> {
    // SAFETY: this worker has initialized OLE. Only copy names from the data object.
    if let Ok(data) = unsafe { OleGetClipboard() }
        && let Ok(paths) = crate::transfer::files(&data)
        && let Some(path) = paths.into_iter().next()
    {
        return Ok(path);
    }
    let text = Clipboard::open()?.text(131072)?;
    let path = text.trim().trim_matches('"').to_owned();
    ensure!(
        std::path::Path::new(&path).is_absolute(),
        "Copy a file or its path first"
    );
    Ok(path)
}

fn image(expected: Option<u32>) -> Result<glaze_ui::Image> {
    let clipboard = Clipboard::open()?;
    ensure!(
        expected.is_some() && expected == sequence(),
        "The clipboard changed. Refresh and try again."
    );
    let bytes = clipboard.picture()?;
    drop(clipboard);
    glaze_app::picture::read(&bytes[..])
}

pub fn thumbnail(side: u32) -> Result<std::sync::Arc<glaze_ui::Image>> {
    let picture = image(sequence())?;
    Ok(std::sync::Arc::new(glaze_app::picture::fitted(
        picture, side, side,
    )))
}

pub fn save(expected: Option<u32>) -> Result<String> {
    use glaze_app::picture;
    use std::io::Write;
    let bytes = picture::encode(&image(expected)?, picture::Format::Png)?;
    let dir = std::env::temp_dir().join("Glaze");
    std::fs::create_dir_all(&dir)?;
    // SAFETY: COM returns a new identifier by value.
    let path = dir.join(format!("Copied picture {:?}.png", unsafe {
        windows::Win32::System::Com::CoCreateGuid()
    }?));
    std::fs::File::create_new(&path)?.write_all(&bytes)?;
    Ok(path.to_str().context("Invalid temporary folder")?.into())
}
