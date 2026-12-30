//! Tokens to text and back, from the model's `tokenizer.json`.

use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::HashMap;

/// Marks the start of a word.
const WORD: char = '\u{2581}';

pub struct Tokenizer {
    pieces: Vec<String>,
    ids: HashMap<String, u32>,
    special: Vec<bool>,
}

#[derive(Deserialize)]
struct File {
    added_tokens: Vec<Added>,
    model: Pieces,
}
#[derive(Deserialize)]
struct Added {
    id: u32,
    content: String,
    #[serde(default)]
    special: bool,
}
#[derive(Deserialize)]
struct Pieces {
    vocab: HashMap<String, u32>,
}

impl Tokenizer {
    pub fn read(json: &str) -> Result<Self> {
        let f: File = serde_json::from_str(json).context("the model's tokenizer.json")?;
        let mut ids = f.model.vocab;
        let added: Vec<Added> = f.added_tokens;
        ids.extend(added.iter().map(|a| (a.content.clone(), a.id)));
        let n = ids.values().max().map_or(0, |m| *m as usize + 1);
        let mut pieces = vec![String::new(); n];
        for (p, id) in &ids {
            pieces[*id as usize] = p.clone();
        }
        let mut special = vec![false; n];
        for a in added.iter().filter(|a| a.special) {
            special[a.id as usize] = true;
        }
        Ok(Self {
            pieces,
            ids,
            special,
        })
    }

    pub fn id(&self, piece: &str) -> Result<u32> {
        self.ids
            .get(piece)
            .copied()
            .with_context(|| format!("the model has no token {piece}"))
    }

    pub fn is_special(&self, id: u32) -> bool {
        self.special.get(id as usize).copied().unwrap_or(true)
    }

    pub fn starts_word(&self, id: u32) -> bool {
        self.pieces
            .get(id as usize)
            .is_some_and(|p| p.starts_with(WORD))
    }

    /// The text of `ids`, with the space in front of its first word.
    pub fn text(&self, ids: &[u32]) -> String {
        let mut out: Vec<u8> = Vec::new();
        for id in ids.iter().filter(|i| !self.is_special(**i)) {
            let p = &self.pieces[*id as usize];
            // A character with no piece of its own comes as its bytes.
            let byte = p
                .strip_prefix("<0x")
                .and_then(|p| p.strip_suffix('>'))
                .and_then(|h| u8::from_str_radix(h, 16).ok());
            match byte {
                Some(b) => out.push(b),
                None => out.extend(p.replace(WORD, " ").bytes()),
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }
}
