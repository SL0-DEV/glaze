//! Leaves "um", repeated words, false starts and what was taken back out of English text, and writes
//! numbers, addresses and code as they are written. A small model says what each word is; fixed rules
//! decide what may be changed and never lose a name, a number or a "not".
//!
//! The model and the rules are Hex's third cleanup tagger (`src/dictation/cleanup/v2` in
//! https://github.com/anomalyco/hex at bac78fb1; MIT, © 2026 Christopher Langton; the model
//! Apache-2.0). What differs: another program runs the model, and the text's writer is one that sets
//! marks itself.
mod atoms;
mod bpe;
mod clock;
mod crf;
mod numbers;
mod onnx;
mod render;
mod safety;

use std::{collections::HashSet, path::Path, sync::Arc};

use anyhow::{Context, Result, anyhow, ensure};
use rten::{Model, ModelOptions, NodeId, OpRegistry, RunOptions, ThreadPool, Value};
use rten_tensor::{NdTensor, prelude::*};
use serde::Deserialize;

use atoms::Atoms;
use bpe::Bpe;
use crf::Crf;

/// The files of the model.
pub const FILES: [&str; 3] = ["cleanup_tagger_v3.int8.onnx", "runtime.json", "tokenizer.json"];

/// What happens to a word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Action {
    Keep,
    DeleteFiller,
    DeleteOpener,
    DeleteRestart,
    DeleteCorrection,
}

impl Action {
    fn of(state: usize) -> Self {
        match state {
            0 => Self::Keep,
            1 | 2 => Self::DeleteOpener,
            3..=6 => Self::DeleteFiller,
            7..=10 => Self::DeleteRestart,
            _ => Self::DeleteCorrection,
        }
    }
    fn is_delete(self) -> bool {
        self != Self::Keep
    }
}

/// Words that are never left out as noise: the person's own.
#[derive(Clone, Debug, Default)]
pub struct Known(HashSet<String>);

impl Known {
    pub fn new<'a>(words: impl IntoIterator<Item = &'a str>) -> Self {
        let words = words.into_iter().flat_map(str::split_whitespace).map(Self::bare);
        Self(words.filter(|word| word.chars().count() >= 2).collect())
    }
    fn contains(&self, word: &str) -> bool {
        self.0.contains(&Self::bare(word))
    }
    fn bare(word: &str) -> String {
        let own = |ch: char| ch.is_alphanumeric() || ch == '_';
        let word = word.to_lowercase();
        word.trim_start_matches(|ch| !(own(ch) || ch == '$' || ch == '#')).trim_end_matches(|ch| !(own(ch) || ch == '%')).to_owned()
    }
}

/// How sure the model must be.
#[derive(Clone, Copy, Debug, Deserialize)]
struct Decode {
    keep_bias: f64,
    min_span_prob: f64,
    min_punct_edit_prob: f64,
    min_nonseam_punct_edit_prob: f32,
    min_case_edit_prob: f64,
    delete_openers: bool,
    use_itn: bool,
}

/// Reads the mark between two words: nine marks from 64 numbers of the word before, 64 of the word
/// after, and whether something was left out between them, whether a comma or a dash was there, and
/// whether a sentence ended in what was left out.
#[derive(Clone, Debug, Deserialize)]
struct PairReadout {
    weight: Vec<Vec<f32>>,
    bias: Vec<f32>,
}

#[derive(Clone, Debug, Deserialize)]
struct Config {
    schema_version: u32,
    expected_folded_matmuls: usize,
    action_crf: Crf<15>,
    punct_pair: PairReadout,
    decode: Decode,
}

/// What the model says about a word.
#[derive(Clone, Debug, Default)]
struct Logits {
    action: [f32; 15],
    left: Vec<f32>,
    right: Vec<f32>,
    case: [f32; 4],
    span: [f32; 11],
}

const OUTPUTS: [(&str, usize); 5] =
    [("action_logits", 15), ("left_punct_proj", 64), ("right_punct_proj", 64), ("case_logits", 4), ("span_logits", 11)];

pub struct Cleaner {
    letters: Bpe,
    config: Config,
    model: Model,
    inputs: [NodeId; 2],
    outputs: [NodeId; 5],
    /// The model is told who heard the words and how they are written.
    prefix: [i32; 2],
    options: RunOptions,
}

impl Cleaner {
    /// With the model's [`FILES`] in `dir`.
    pub fn open(dir: &Path) -> Result<Self> {
        let read = |name: &str| std::fs::read(dir.join(name)).with_context(|| name.to_owned());
        let config: Config = serde_json::from_slice(&read(FILES[1])?)?;
        ensure!(config.schema_version == 3, "a cleaner of another kind");
        config.action_crf.validate().map_err(|e| anyhow!(e))?;
        ensure!(
            config.punct_pair.bias.len() == 9 && config.punct_pair.weight.len() == 9
                && config.punct_pair.weight.iter().all(|row| row.len() == 131),
            "the cleaner's numbers are incomplete"
        );
        let letters = Bpe::from_json(std::str::from_utf8(&read(FILES[2])?)?).map_err(|e| anyhow!(e))?;
        let prefix = |name| letters.prefix_id(name).map_err(|e| anyhow!(e));
        let prefix = [prefix("<asr:qwen3>")?, prefix("<style:prose>")?];
        let (model, exact) = onnx::exact(&read(FILES[0])?)?;
        ensure!(exact == config.expected_folded_matmuls, "{exact} multiplications instead of {}", config.expected_folded_matmuls);
        let model = ModelOptions::with_ops(OpRegistry::with_all_ops()).load(model)?;
        let id = |name: &str| model.node_id(name);
        let mut outputs = [id(OUTPUTS[0].0)?; 5];
        for (slot, (name, _)) in outputs.iter_mut().zip(OUTPUTS) {
            *slot = id(name)?;
        }
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get() / 2).clamp(1, 4);
        Ok(Self {
            inputs: [id("input_ids")?, id("attention_mask")?],
            outputs,
            letters,
            config,
            prefix,
            options: RunOptions::default().with_thread_pool(Some(Arc::new(ThreadPool::with_num_threads(threads)))),
            model,
        })
    }

    /// The same text, cleaner.
    pub fn clean(&self, text: &str, known: &Known) -> Result<String> {
        let atoms = Atoms::new(text);
        if atoms.items.is_empty() {
            return Ok(text.to_owned());
        }
        Ok(decode(&atoms, &self.said(&atoms.model_words())?, &self.config, known))
    }

    /// What the model says about each word; a long text in overlapping pieces, each word from the
    /// piece with most around it.
    fn said(&self, words: &[String]) -> Result<Vec<Logits>> {
        const MOST: usize = 256;
        const OVERLAP: usize = 16;
        let mut said = vec![Logits::default(); words.len()];
        let mut around = vec![0; words.len()];
        for window in self.letters.overlapping(words, MOST, &self.prefix, OVERLAP) {
            let heads = self.run(&window.input_ids)?;
            for (n, &at) in window.first.iter().enumerate() {
                let word = window.words.start + n;
                let margin = n.min(window.first.len() - 1 - n) + 1;
                if margin > around[word] {
                    around[word] = margin;
                    let row = |head: usize| &heads[head][at * OUTPUTS[head].1..][..OUTPUTS[head].1];
                    said[word] = Logits {
                        action: row(0).try_into()?,
                        left: row(1).to_vec(),
                        right: row(2).to_vec(),
                        case: row(3).try_into()?,
                        span: row(4).try_into()?,
                    };
                }
            }
        }
        ensure!(!around.contains(&0), "a word without an answer");
        Ok(said)
    }

    fn run(&self, ids: &[i32]) -> Result<Vec<Vec<f32>>> {
        let ids = NdTensor::from_data([1, ids.len()], ids.to_vec());
        let all = NdTensor::<i32, 2>::full(ids.shape(), 1);
        let inputs = vec![(self.inputs[0], ids.view().into()), (self.inputs[1], all.view().into())];
        let answers = self.model.run(inputs, &self.outputs, Some(self.options.clone()))?;
        let list = |(answer, (name, wide)): (Value, (&str, usize))| {
            let answer: NdTensor<f32, 3> = answer.try_into()?;
            ensure!(answer.shape() == [1, ids.size(1), wide] && answer.iter().all(|v| v.is_finite()), "{name} is not what it should be");
            Ok(answer.to_vec())
        };
        answers.into_iter().zip(OUTPUTS).map(list).collect()
    }
}

fn decode(atoms: &Atoms, said: &[Logits], config: &Config, known: &Known) -> String {
    let settings = config.decode;
    let mut actions: Vec<_> = said.iter().map(|word| word.action).collect();
    if !settings.delete_openers {
        for row in &mut actions {
            row[1..3].fill(f32::NEG_INFINITY);
        }
    }
    let states = crf::action_crf(&config.action_crf, settings.keep_bias).gated(&actions, settings.min_span_prob);
    let spans = crf::span_crf().gated_bio(&said.iter().map(|word| word.span).collect::<Vec<_>>(), settings.min_span_prob);
    let mut actions: Vec<_> = states.iter().map(|&state| Action::of(state)).collect();
    let paired: Vec<_> = states.iter().map(|state| *state >= 11).collect();
    let words: Vec<_> = atoms.items.iter().map(|atom| atom.core).collect();
    safety::enforce(&words, &mut actions, &paired, known);
    render::render(atoms, said, &actions, &spans, &config.punct_pair, settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers and code as they are written, without a model.
    #[test]
    fn what_is_spoken_in_words_is_written_as_usual() {
        use numbers::Kind;
        let written = |kind, words: &str| numbers::format_with_context(kind, &words.split(' ').collect::<Vec<_>>(), None, None);
        for (kind, spoken, expected) in [
            (Kind::Number, "two hundred fifty dollars", "$250"),
            (Kind::Number, "twenty five percent", "25%"),
            (Kind::Email, "alex dot smith at example dot com", "alex.smith@example.com"),
            (Kind::Url, "example dot com slash docs", "example.com/docs"),
            (Kind::Code, "source slash main dot rs", "source/main.rs"),
        ] {
            assert_eq!(written(kind, spoken).as_deref(), Some(expected), "{spoken}");
        }
        assert_eq!(written(Kind::Code, "extra slash icon"), None);
    }

    /// A word the model is sure to leave out goes, with what the marks and capitals need; the
    /// person's own words and a "not" stay.
    #[test]
    fn only_noise_is_left_out() {
        let rows = |sure: &[usize], atoms: &Atoms| -> Vec<Logits> {
            let row = |n| {
                let mut row = Logits { left: vec![0.; 64], right: vec![0.; 64], ..Logits::default() };
                // 3 is a filler of one word, 0 leaves the word as it is.
                row.action[if sure.contains(&n) { 3 } else { 0 }] = 30.;
                row.span[0] = 30.;
                row.case[0] = 30.;
                row
            };
            (0..atoms.items.len()).map(row).collect()
        };
        let mut config = Config {
            schema_version: 3,
            expected_folded_matmuls: 0,
            action_crf: Crf::zeros(),
            punct_pair: PairReadout { weight: vec![vec![0.; 131]; 9], bias: vec![0.; 9] },
            decode: Decode {
                keep_bias: 0.2,
                min_span_prob: 0.7,
                min_punct_edit_prob: 0.48,
                min_nonseam_punct_edit_prob: 0.94,
                min_case_edit_prob: 0.88,
                delete_openers: false,
                use_itn: true,
            },
        };
        config.punct_pair.bias[0] = 30.;
        let clean = |text: &str, sure: &[usize], known: &[&str]| {
            let atoms = Atoms::new(text);
            decode(&atoms, &rows(sure, &atoms), &config, &Known::new(known.iter().copied()))
        };
        assert_eq!(clean("Um, we can ship.", &[0], &[]), "We can ship.");
        assert_eq!(clean("We um can ship.", &[1], &["Um"]), "We um can ship.");
        assert_eq!(clean("We do not ship.", &[2], &[]), "We do not ship.");
    }

    #[test]
    #[ignore = "needs GLAZE_CLEANER, the folder with the model"]
    fn the_model_cleans() {
        let since = std::time::Instant::now();
        let cleaner = Cleaner::open(Path::new(&std::env::var("GLAZE_CLEANER").unwrap())).unwrap();
        eprintln!("open {:?}", since.elapsed());
        for (text, expected) in [
            ("We can, uh, ship today.", "We can ship today."),
            ("Keep useState and --no-verify unchanged.", "Keep useState and --no-verify unchanged."),
            ("Send the report on Tuesday, no wait, Wednesday.", "Send the report on Wednesday."),
            ("I, I think we we should go.", "I think we should go."),
            ("It is not a, um, bad idea, I think.", "It is not a bad idea, I think."),
        ] {
            let since = std::time::Instant::now();
            let cleaned = crate::tidy(text, Some(&cleaner), &[crate::Spelling { heard: None, written: "useState" }]);
            eprintln!("{:?} {text:?} -> {cleaned:?}", since.elapsed());
            assert_eq!(cleaned, expected);
        }
        if let Ok(file) = std::env::var("GLAZE_CLEANER_TEXT") {
            for text in std::fs::read_to_string(file).unwrap().lines() {
                eprintln!("{text}\n -> {}", crate::tidy(text, Some(&cleaner), &[]).replace('\n', "\n    "));
            }
        }
    }
}
