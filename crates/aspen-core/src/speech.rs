//! What a node and the program that reads speech for it, `aspen-speech`,
//! say to each other: a line of JSON each time (docs/SPEECH.md).

use serde::{Deserialize, Serialize};

/// To the program.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Ask {
    Say {
        id: String,
        how: How,
        /// 16-bit little-endian samples, 16,000 a second, in base64.
        sound: String,
        end: bool,
    },
    Drop {
        id: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct How {
    /// Text while the person speaks, and not only at the end.
    #[serde(default)]
    pub live: bool,
    /// Two letters, or none for the model to hear it.
    #[serde(default)]
    pub language: Option<String>,
    /// Keep every "uh" and repeated word.
    #[serde(default)]
    pub verbatim: bool,
}

/// From the program.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum Tell {
    /// It can read now. The GPU's name, unless it reads on the CPU.
    Ready {
        gpu: Option<String>,
    },
    /// Settled, and a guess at what follows.
    Text {
        id: String,
        settled: String,
        guess: String,
    },
    Done {
        id: String,
        text: String,
    },
    Failed {
        id: String,
        error: String,
    },
}
