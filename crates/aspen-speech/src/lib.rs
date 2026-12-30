//! Speech to text, on this machine: `CohereLabs/cohere-transcribe-2.0-nano`
//! (Apache 2.0) from its own files, in Rust. One model reads 16 kHz mono
//! samples and writes text; [`live`] makes text appear while someone
//! speaks, which the model doesn't do by itself. docs/SPEECH.md.

mod decoder;
mod encoder;
mod layers;
pub mod live;
mod mel;
mod model;
mod tokenizer;

pub use model::{gpu, Clock, Decoded, Mode, Model, Where, LANGUAGES, MAX_SECONDS};

/// Samples a second, in one channel: what the model hears.
pub const RATE: usize = 16_000;
