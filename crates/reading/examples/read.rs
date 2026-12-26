//! `read <width> <height> <file of blue, green, red and alpha bytes>`: what the picture says,
//! and how long that took.
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [width, height, file] = &args[..] else { anyhow::bail!("read <width> <height> <file>") };
    let pixels = std::fs::read(file)?;
    let picture = glaze_reading::Picture { width: width.parse()?, height: height.parse()?, pixels: &pixels };
    glaze_reading::get(&mut |_| true)?;
    let start = Instant::now();
    let reader = glaze_reading::Reader::open()?;
    let opened = start.elapsed();
    let words = reader.read(&picture)?;
    let first = start.elapsed();
    for line in words.chunk_by(|a, b| a.line == b.line) {
        let [x, y, ..] = line[0].bounds;
        println!("{x:.0},{y:.0} {}", line.iter().map(|word| word.text.as_str()).collect::<Vec<_>>().join(" "));
    }
    reader.read(&picture)?;
    println!("open {opened:?}, read {:?}, again {:?}", first - opened, start.elapsed() - first);
    Ok(())
}
