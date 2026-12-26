use anyhow::{Result, bail, ensure};
use glaze_agent::{Answer, Call, SoFar};
use glaze_app::{ocr, picture};
use serde::Deserialize;
use serde_json::json;
use std::path::PathBuf;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    path: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteDown {
    path: PathBuf,
    #[serde(default)]
    language: Option<String>,
}

pub fn answer(call: &Call, so_far: SoFar) -> Result<Answer> {
    match call.tool.as_str() {
        "capture_read" => read(call),
        "speech_write_down" => write_down(call, so_far),
        _ => bail!("Unknown Capture tool."),
    }
}

fn write_down(call: &Call, so_far: SoFar) -> Result<Answer> {
    let WriteDown { path, language } = call.read()?;
    ensure!(path.is_absolute() && path.is_file(), "Give the full path to a sound or video file.");
    let mut config = glaze_config::Config::load()?.dictation;
    ensure!(
        config.model().is_here(),
        "The speech files aren’t on this PC yet ({}). Ask the person to open Dictate in Glaze’s launcher and download them.",
        glaze_theme::media::size_label(config.model().missing()),
    );
    config.language = language.or(config.language);
    let parts = crate::transcript::write_down(&path, &config, &mut |done, of| {
        so_far(json!({"seconds": done, "of": of}));
        true
    })?;
    Ok(json!({"parts": parts}).into())
}

fn read(call: &Call) -> Result<Answer> {
    let Read { path } = call.read()?;
    ensure!(path.is_absolute() && path.is_file(), "Give the full path to a picture.");
    let image = picture::open(&path)?.image;
    let codes = crate::codes::read(&image);
    let mut result = json!({"codes": codes});
    match ocr::recognize(&image) {
        Ok(words) => result["text"] = ocr::text(&words).into(),
        Err(error) => result["text_error"] = error.to_string().into(),
    }
    Ok(result.into())
}
