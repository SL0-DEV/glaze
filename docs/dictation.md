# Dictation

Speak, and the words appear where you type, in any program. The PC does it by itself: what you say
is never sent anywhere, and nothing of it is kept.

## Setting it up

Type *Dictate* in the launcher, or open **Studio › Settings › Capture › Dictation**, and press
*Download*. That gets the speech files once, 355 MB for the quick model, and turns on **Ctrl+Win**. A
stopped download goes on where it was. Two small helpers, 28 MB together, follow the first time you
speak.

## Using it

- Hold **Ctrl+Win**, speak, let go: the words are written where the cursor is.
- **Ctrl+Win+Space** listens without holding. It ends when nobody has spoken for five seconds: the ring
  around the check mark shows how much is left. Ctrl+Win, or a click on the check mark, ends it at once.
- **Escape** forgets it. So does another key pressed right after Ctrl+Win: those are shortcuts, and
  Windows' own (Ctrl+Win+D and the arrows for its desktops) stay what they are.
- Where nothing was said, nothing is written.
- After ten seconds the words so far show above the voice, a sentence behind.
- The bare desktop, a password field and a program run as administrator get nothing: the
  words are copied instead, and the pill says so.

A forgotten microphone ends after 15 minutes. A game in full screen keeps the keys for itself. If another
program listens to Ctrl+Win too (Wispr Flow does), change it there or switch one of them off.

| Choice | |
|---|---|
| Spoken language | *Heard each time* finds it by itself, and is right for two languages in one sentence. Say which one if you often speak only a word or two |
| Understanding | *Automatic* takes *Fewer mistakes* where Arabic is among the keyboard languages, on a PC with 8 GB and four cores, else *Quick*. *Quick*: Arabic, Chinese, Dutch, English, French, German, Greek, Italian, Japanese, Korean, Polish, Portuguese, Spanish and Vietnamese. *Fewer mistakes*: the same ones, for a fast PC. It understands how Arabic is spoken and not only how it is written, and makes half as many mistakes as the quick one where Arabic and English are mixed. *99 languages*: all others too, with more mistakes |
| Stops by itself | After how much silence, when you don't hold the keys. Or never |
| Write it as if typed | See below |
| Your words | Names and words as you write them, one on each line: `useState` is then written where "use state" is heard. `cloud code = Claude Code` writes the second for the first |

*Remove* deletes the speech files. They are in `%LOCALAPPDATA%\glaze\speech`.

## As if typed

What is said and what one would type are not the same. With *Write it as if typed*:

- "Um, let's meet on Monday, no wait, Tuesday" is *Let's meet on Tuesday*. "الأحد، لا قصدي الاثنين" is
  *الاثنين*.
- "New line" and "new paragraph" ("سطر جديد", "فقرة جديدة") begin one, but not in "a new line of shoes".
- "I need three things. First … second … third …" is a list with numbers. So are "number one … number
  two …", "one, … two, …", "the first thing is …", and in Arabic "أولا …", "رقم واحد …", "واحد …", "أول شي …"
  and "النقطة الأولى …". "Bullet point …" ("نقطة جديدة") makes one without numbers, and so do "my shopping
  list is milk, eggs and bread" and "three things: a, b and c" ("قائمة المشتريات حليب وبيض وخبز").
  Counting to four isn't a list, nor is "I have two cats, a dog and three birds".
- "john dot smith at example dot com", "source slash main dot rs" and "two hundred fifty dollars" are an
  address, a file and $250.
- Arabic has its own marks (، ؛ ؟), a question ends with one, and dialect stays dialect.

It never says something in other words. Names from *Your words*, a "not" and a number that isn't taken
back are never left out. Files written down (below) only get your spellings.

## Sound and video files

Once the speech files are there, the menu of a sound or video file in Glaze Files has **Write down what
is said**. The text is saved beside the file, with the time of each part, and opens. It runs behind
everything else you do. Agents have it as `speech_write_down`.

## How it works

`glaze-capture --dictate` runs only while you speak; before and after there is no process and no memory
in use. The shell starts it and tells it to finish through a named event. It hears the microphone Windows
uses, and starts to write at each pause while you still speak, so little is left to do at the end. A
small model (Silero VAD) hears whether anybody speaks at all: it ends the listening, and keeps the
large one from hearing words in mere noise. The words go in as typed text
(`crates/desktop/src/typing.rs`), as snippets do.

As if typed is `crates/wording`: fixed rules for all languages, and for English
[Hex's](https://github.com/anomalyco/hex) cleanup tagger, a model that says of each word whether it is
noise, taken back, or part of a number, an address or code. Fixed rules then decide what may change.
It takes 10 ms for a sentence and a fifth of a second to open, beside the last work of the speech model.

Measured with the quick model on a Ryzen 7 7800X3D, without its graphics card: 11 s of English take
0.6 s, the model opens in 0.1 s (0.6 s the first time after a restart). *Fewer mistakes* takes 1.0 s for 7 s
of Arabic. Of nine models tried on one recording of Levantine and Gulf Arabic, spoken fast, it alone wrote
every word down: Whisper large v3, Voxtral Mini 4B, Qwen3-ASR 1.7B and Cohere's own Arabic model did not.

The program that runs the models is [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp),
which [Handy](https://github.com/cjpais/Handy) uses too. Each file has a fixed version and is checked
against its hash before it is used; one that differs is deleted. They come from GitHub (the program and the cleaner),
the Python package index (Microsoft's C++ library, which a new Windows doesn't have) and Hugging Face
(the models). Code: `crates/capture/src/dictate.rs`, `speech.rs` and `transcript.rs`, settings in
`crates/config/src/dictation.rs` (`dictation` in `config.json`).
