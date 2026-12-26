# Words in pictures

**Text** in Capture, *Read text* in Photos and the search in a scanned PDF in Notes read the words in a
picture. The PC does it by itself: no picture and no word leaves it.

## Two readers

**Glaze's own reader** reads small text, handwriting-like fonts, slanted lines and photos of a screen,
and knows a button from a letter. Its files are fetched once, when words in a picture are first wanted:
31 MB, and 8 to 13 MB more for a keyboard language with a script of its own (Arabic, Cyrillic, Greek,
Korean, Thai, Devanagari, Tamil, Telugu). Latin letters, Chinese and Japanese are in the first part. An
Arabic line with English words in it, or the other way round, is read by both, word by word.

**Windows' reader** is used until those files are here, when
**Studio › Settings › Capture › Read words in pictures better** is off, and where hundreds of pictures
are read in a row (the search for words in Files and in Photos' history): it is less exact and
several times quicker.

The files are in `%LOCALAPPDATA%\glaze\reading`. Delete the folder to be rid of them; with the switch
off they don't come back.

## How it works

`crates/reading` runs the models of [PP-OCRv6](https://github.com/PaddlePaddle/PaddleOCR) in this
process with [rten](https://github.com/robertknight/rten), on the processor alone. One model marks where
lines are, on the picture at up to 2200 pixels; the lines are cut out, laid level and read, each by one
thread. Then what is no text is dropped (lines that are hardly sure, single letters with nothing beside
them, signs before a label), pieces of a line are joined, and lines are ordered by the texts
they stand in.

The models take 40 ms to load and are let go of after each picture, so nothing stays in memory.
On an 8-core desktop a full screen takes one to one and a half seconds, a dragged part much less.

`glaze_app::ocr` is what apps call: `recognize`, `read_for` for somebody who waits (Windows' words at
once, the better ones after the download), and `quick` for many pictures.
