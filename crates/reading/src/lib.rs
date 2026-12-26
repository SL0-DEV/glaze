//! Reads the text in a picture on this PC (docs/reading.md): PP-OCRv6 finds the lines and reads
//! them, one more model reads the script of the person's language where the first one can't. The
//! models take 40 ms to load and up to 200 MB while they are used: they are kept for no longer
//! than a picture.
mod find;
mod files;
mod order;
mod words;

use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use anyhow::{Context, Result, ensure};
use find::Line;
use rten::{Model, ModelOptions, OpRegistry, RunOptions, ThreadPool};
use rten_tensor::{NdTensor, prelude::*};
use words::{Letters, Said};

pub use files::{Script, folder, get, left, ready};

/// A picture as Windows has them: blue, green, red and one more byte for each pixel.
#[derive(Clone, Copy)]
pub struct Picture<'a> {
    pub width: u32,
    pub height: u32,
    pub pixels: &'a [u8],
}

impl Picture<'_> {
    fn at(&self, x: isize, y: isize) -> [f32; 3] {
        let x = x.clamp(0, self.width as isize - 1) as usize;
        let y = y.clamp(0, self.height as isize - 1) as usize;
        let at = (y * self.width as usize + x) * 4;
        [self.pixels[at], self.pixels[at + 1], self.pixels[at + 2]].map(f32::from)
    }
    /// The colour at a place between pixels, of an area `size` pixels wide.
    fn around(&self, x: f32, y: f32, size: f32) -> [f32; 3] {
        // One look is right up to twice the size; a smaller result needs several.
        let looks = (size / 2.0).ceil().clamp(1.0, 8.0) as usize;
        let mut sum = [0.0; 3];
        for i in 0..looks * looks {
            let part = |n: usize| ((n as f32 + 0.5) / looks as f32 - 0.5) * size * f32::from(u8::from(looks > 1));
            let (x, y) = (x + part(i % looks) - 0.5, y + part(i / looks) - 0.5);
            let (fx, fy) = (x.floor(), y.floor());
            let (kx, ky) = (x - fx, y - fy);
            let (ix, iy) = (fx as isize, fy as isize);
            let (a, b, c, d) = (self.at(ix, iy), self.at(ix + 1, iy), self.at(ix, iy + 1), self.at(ix + 1, iy + 1));
            for n in 0..3 {
                sum[n] += (a[n] * (1.0 - kx) + b[n] * kx) * (1.0 - ky) + (c[n] * (1.0 - kx) + d[n] * kx) * ky;
            }
        }
        sum.map(|v| v / (looks * looks) as f32)
    }
}

/// A word, the line it is in, and its place on the picture: left, top, right, bottom.
#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub line: usize,
    pub text: String,
    pub bounds: [f32; 4],
}

/// A model that reads lines, with the letters it knows.
struct Eyes {
    model: Model,
    letters: Letters,
}

impl Eyes {
    fn open(dir: &Path, name: &str) -> Result<Self> {
        let model = load(&dir.join(format!("{name}.onnx")))?;
        let letters = Letters::of(&std::fs::read_to_string(dir.join(format!("{name}.yml")))?);
        Ok(Self { model, letters })
    }
    fn read(&self, picture: &Picture, line: &Line, options: &RunOptions) -> Result<Said> {
        const HIGH: usize = 48;
        let wide = (line.w / line.h * HIGH as f32).round().clamp(16.0, 6400.0) as usize;
        let input = NdTensor::from_data([1, 3, HIGH, wide], find::cut(picture, line, wide, HIGH));
        let output = self.model.run_one(input.view().into(), Some(options.clone()))?;
        let output: NdTensor<f32, 3> = output.try_into()?;
        ensure!(output.size(2) == self.letters.len(), "the model and its letters don't belong together");
        Ok(words::said(&output.to_vec(), &self.letters))
    }
}

fn load(file: &Path) -> Result<Model> {
    let data = std::fs::read(file).with_context(|| file.display().to_string())?;
    Ok(ModelOptions::with_ops(OpRegistry::with_all_ops()).load(data)?)
}

pub struct Reader {
    lines: Model,
    /// The first reads Latin letters, Chinese and Japanese; the others one script each.
    eyes: Vec<Eyes>,
    /// Each reads lines with one thread of its own.
    hands: Vec<Arc<ThreadPool>>,
}

impl Reader {
    /// With the models in [`folder`]; see [`ready`].
    pub fn open() -> Result<Self> {
        Self::with(&folder()?, &Script::wanted())
    }

    fn with(dir: &Path, scripts: &[&Script]) -> Result<Self> {
        let eyes = std::iter::once("words").chain(scripts.iter().map(|script| script.name)).map(|name| Eyes::open(dir, name));
        let hands = std::thread::available_parallelism().map_or(2, |n| n.get() / 2).clamp(1, 8);
        Ok(Self {
            lines: load(&dir.join("lines.onnx"))?,
            eyes: eyes.collect::<Result<_>>()?,
            hands: (0..hands).map(|_| Arc::new(ThreadPool::with_num_threads(1))).collect(),
        })
    }

    pub fn read(&self, picture: &Picture) -> Result<Vec<Word>> {
        ensure!(picture.pixels.len() >= picture.width as usize * picture.height as usize * 4, "not a whole picture");
        if picture.width < 4 || picture.height < 4 {
            return Ok(Vec::new());
        }
        let lines = self.lines(picture)?;
        let read = self.said(picture, &lines)?;
        Ok(order::words(lines.into_iter().zip(read).collect()))
    }

    fn lines(&self, picture: &Picture) -> Result<Vec<Line>> {
        /// Text is found up to this size; more only takes longer.
        const MOST: f32 = 2200.0;
        let (w, h) = (picture.width as f32, picture.height as f32);
        let k = (MOST / w.max(h)).min(1.0);
        // The model halves its picture five times.
        let round = |side: f32| ((side * k / 32.0).round() as usize).max(1) * 32;
        let (wide, high) = (round(w), round(h));
        let input = NdTensor::from_data([1, 3, high, wide], find::input(picture, wide, high));
        let map: NdTensor<f32, 4> = self.lines.run_one(input.view().into(), None)?.try_into()?;
        ensure!(map.shape() == [1, 1, high, wide], "the model answered in another size");
        Ok(find::lines(&map.to_vec(), wide, high, (w / wide as f32, h / high as f32)))
    }

    fn said(&self, picture: &Picture, lines: &[Line]) -> Result<Vec<Said>> {
        let next = AtomicUsize::new(0);
        let work = |hand: &Arc<ThreadPool>| -> Result<Vec<(usize, Said)>> {
            let options = RunOptions::default().with_thread_pool(Some(hand.clone()));
            let mut done = Vec::new();
            loop {
                let at = next.fetch_add(1, Ordering::Relaxed);
                let Some(line) = lines.get(at) else { return Ok(done) };
                done.push((at, self.one(picture, line, &options)?));
            }
        };
        let mut read = vec![Said::default(); lines.len()];
        let work = &work;
        std::thread::scope(|scope| -> Result<()> {
            let hands: Vec<_> = self.hands.iter().take(lines.len()).map(|hand| scope.spawn(move || work(hand))).collect();
            for hand in hands {
                for (at, said) in hand.join().map_err(|_| anyhow::anyhow!("reading a line failed"))?? {
                    read[at] = said;
                }
            }
            Ok(())
        })?;
        Ok(read)
    }

    /// A line, by those that know its script: the first is never sure of words in others'.
    fn one(&self, picture: &Picture, line: &Line, options: &RunOptions) -> Result<Said> {
        const SURE: f32 = 0.85;
        let mut best = self.eyes[0].read(picture, line, options)?;
        for eyes in &self.eyes[1..] {
            // It may also have seen nothing at all.
            if !best.parts.is_empty() && best.parts.iter().all(|part| part.sure >= SURE) {
                break;
            }
            best = words::both(best, eyes.read(picture, line, options)?);
        }
        words::from_the_right(&mut best);
        Ok(best)
    }
}
