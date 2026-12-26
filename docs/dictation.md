# Dictation

Speak, and the words appear where you type, in any program. The PC does it by itself: what you say
is never sent anywhere, and nothing of it is kept.

## Setting it up

Type *Dictate* in the launcher, or open **Studio › Settings › Capture › Dictation**, and press
*Download*. That gets the speech files once, 355 MB for the quick model, and turns on **Win+H**, which
otherwise opens Windows' voice typing. A stopped download goes on where it was.

## Using it

- **Win+H**, speak, **Win+H** again: the words are written where the cursor is. Or hold Win+H while
  you speak and let go.
- **Escape** forgets it.
- After ten seconds the words so far show above the voice, a sentence behind.
- The bare desktop, a password field and a program run as administrator get nothing: the
  words are copied instead, and the pill says so.

A forgotten microphone ends after 15 minutes. A game in full screen keeps Win+H for itself.

| Choice | |
|---|---|
| Spoken language | *Heard each time* finds it by itself. Say which one when you mix two languages in one sentence, or speak one word at a time |
| Understanding | *Quick*: Arabic, Chinese, Dutch, English, French, German, Greek, Italian, Japanese, Korean, Polish, Portuguese, Spanish and Vietnamese. *Fewer mistakes*: the same ones, for a fast PC. *99 languages*: all others too, with more mistakes |
| Leave out "um" and repeats | Fillers, repeated words and false starts, with the two models that can |

*Remove* deletes the speech files. They are in `%LOCALAPPDATA%\glaze\speech`.

## Sound and video files

Once the speech files are there, the menu of a sound or video file in Glaze Files has **Write down what
is said**. The text is saved beside the file, with the time of each part, and opens. It runs behind
everything else you do. Agents have it as `speech_write_down`.

## How it works

`glaze-capture --dictate` runs only while you speak; before and after there is no process and no memory
in use. The shell starts it and tells it to finish through a named event. It hears the microphone Windows
uses, and starts to write at each pause while you still speak, so little is left to do at the end. The
words go in as typed text (`crates/desktop/src/typing.rs`), as snippets do.

Measured with the quick model on a Ryzen 7 7800X3D, without its graphics card: 11 s of English take
0.6 s, the model opens in 0.1 s (0.6 s the first time after a restart).

The program that runs the models is [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp),
which [Handy](https://github.com/cjpais/Handy) uses too. Each file has a fixed version and is checked
against its hash before it is used; one that differs is deleted. They come from GitHub (the program),
the Python package index (Microsoft's C++ library, which a new Windows doesn't have) and Hugging Face
(the models). Code: `crates/capture/src/dictate.rs`, `speech.rs` and `transcript.rs`, settings in
`crates/config/src/dictation.rs` (`dictation` in `config.json`).
