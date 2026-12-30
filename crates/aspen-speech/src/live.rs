//! One piece of speech while it is said. The model reads a whole recording
//! and then writes, so text that appears while someone speaks is made by
//! reading the last seconds again and again. A word that two readings in a
//! row agree on is settled, and the next reading begins with it (local
//! agreement, Machacek et al. 2023).
//!
//! Speech longer than one reading is cut where it is quiet. What comes
//! before the cut is read once more by itself, and is done.

use anyhow::Result;

use crate::{Mode, Model, RATE};

/// Cut once a reading would be longer than this, in seconds.
const LONG: usize = 24;
/// Where a cut may fall: this far from both ends.
const EDGE: usize = 6;
/// New sound, in samples, before it is worth reading again.
const STEP: usize = RATE / 2;
/// 20 ms: what counts as one moment, for loudness.
const MOMENT: usize = RATE / 50;
/// Softer than this, no moment is speech. A quiet microphone's speech can
/// be as soft as 0.002.
const SILENCE: f32 = 0.0004;
/// As loud as this, it's worth reading, whatever is around it.
const LOUD: f32 = 0.01;

/// What reads the sound: the model, or a stand-in in a test.
pub trait Reader {
    /// The tokens after `said`, which the text is known to begin with.
    fn read(&self, samples: &[f32], said: &[u32], how: &How) -> Result<Vec<u32>>;
    fn text(&self, ids: &[u32]) -> String;
    fn starts_word(&self, id: u32) -> bool;
}

#[derive(Debug, Clone)]
pub struct How {
    /// Read while the person speaks, and not only at the end.
    pub live: bool,
    /// One of [`crate::LANGUAGES`], or none to hear it.
    pub language: Option<String>,
    pub mode: Mode,
}

impl Reader for Model {
    fn read(&self, samples: &[f32], said: &[u32], how: &How) -> Result<Vec<u32>> {
        let d = self.run(samples, said, how.language.as_deref(), how.mode)?;
        // Lengths and times only: never what was said.
        eprintln!(
            "read {:.1} s of sound: {:.0} + {:.0} + {:.0} ms, {} known tokens and {} new",
            samples.len() as f64 / RATE as f64,
            d.clock.mel,
            d.clock.encode,
            d.clock.decode,
            said.len(),
            d.ids.len()
        );
        Ok(d.ids)
    }
    fn text(&self, ids: &[u32]) -> String {
        self.tokenizer.text(ids)
    }
    fn starts_word(&self, id: u32) -> bool {
        self.tokenizer.starts_word(id)
    }
}

/// The text so far.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Text {
    /// Won't change until the end.
    pub settled: String,
    /// A guess at what follows it.
    pub guess: String,
}

pub struct Speech {
    how: How,
    /// What was said before the last cut.
    before: String,
    /// The sound since then.
    sound: Vec<f32>,
    /// Its settled tokens, and what the last reading had after them.
    said: Vec<u32>,
    last: Vec<u32>,
    /// How much of `sound` the last reading heard.
    heard: usize,
}

impl Speech {
    pub fn new(how: How) -> Self {
        Self {
            how,
            before: String::new(),
            sound: Vec::new(),
            said: Vec::new(),
            last: Vec::new(),
            heard: 0,
        }
    }

    pub fn hear(&mut self, samples: &[f32]) {
        self.sound.extend_from_slice(samples);
    }

    /// Read again if there is something to read. The text, if it changed.
    pub fn step(&mut self, reader: &impl Reader) -> Result<Option<Text>> {
        if self.sound.len() > LONG * RATE {
            self.cut(reader)?;
            return Ok(Some(self.text(reader)));
        }
        if !self.how.live || self.sound.len() < self.heard + STEP {
            return Ok(None);
        }
        // Nothing but quiet since the last reading: it would say the same.
        let new = &self.sound[self.heard..];
        let quiet = loudest(new) < SILENCE.max(loudest(&self.sound) * 0.1);
        self.heard = self.sound.len();
        if quiet || !speaks(&self.sound) {
            return Ok(None);
        }
        let had = self.text(reader);
        let now = reader.read(&self.sound, &self.said, &self.how)?;
        let agreed = agreed(reader, &self.last, &now);
        self.said.extend(&now[..agreed]);
        self.last = now[agreed..].to_vec();
        let text = self.text(reader);
        Ok((text != had).then_some(text))
    }

    /// The person is done: all of it, read once more from the last cut on.
    pub fn end(mut self, reader: &impl Reader) -> Result<String> {
        while self.sound.len() > LONG * RATE {
            self.cut(reader)?;
        }
        let rest = self.whole(reader, &self.sound)?;
        join(&mut self.before, &rest);
        Ok(self.before.trim().to_owned())
    }

    fn whole(&self, reader: &impl Reader, sound: &[f32]) -> Result<String> {
        if !speaks(sound) {
            return Ok(String::new());
        }
        Ok(reader.text(&reader.read(sound, &[], &self.how)?))
    }

    fn cut(&mut self, reader: &impl Reader) -> Result<()> {
        let at = quietest(&self.sound[..LONG * RATE]);
        let done = self.whole(reader, &self.sound[..at])?;
        join(&mut self.before, &done);
        self.sound.drain(..at);
        self.said.clear();
        self.last.clear();
        self.heard = 0;
        // The rest was heard already: show it again at once.
        if self.how.live && speaks(&self.sound) {
            self.last = reader.read(&self.sound, &[], &self.how)?;
            self.heard = self.sound.len();
        }
        Ok(())
    }

    fn text(&self, reader: &impl Reader) -> Text {
        let mut settled = self.before.clone();
        join(&mut settled, &reader.text(&self.said));
        let settled = settled.trim_start().to_owned();
        // The model ends each reading with a period, and the person goes on.
        let guess = reader.text(&self.last);
        let mut guess = guess.trim_end_matches(['.', '\u{3002}']).to_owned();
        if settled.is_empty() {
            guess = guess.trim_start().to_owned();
        } else if self.said.is_empty() && !guess.is_empty() && !guess.starts_with(' ') {
            guess.insert(0, ' ');
        }
        Text { settled, guess }
    }
}

/// How many of `now`'s tokens to settle: those that the last reading had
/// too, up to the last word that both went on from. The final word can
/// still grow, and the period after it is a guess that the sentence ended.
fn agreed(reader: &impl Reader, last: &[u32], now: &[u32]) -> usize {
    let same = last.iter().zip(now).take_while(|(a, b)| a == b).count();
    let words = now.iter().filter(|i| reader.starts_word(**i)).count();
    // Chinese and Japanese don't mark words: leave the last few tokens.
    if words * 8 < now.len() {
        return same.min(now.len().saturating_sub(4));
    }
    // A word is done where both readings start another.
    (1..same)
        .rev()
        .find(|i| reader.starts_word(now[*i]))
        .unwrap_or(0)
}

fn join(all: &mut String, more: &str) {
    let more = more.trim();
    let wide = |c: char| matches!(c as u32, 0x3000..=0x30ff | 0x4e00..=0x9fff | 0xff00..=0xffef);
    if !more.is_empty() {
        let tight = all.chars().next_back().is_none_or(|c| c == ' ' || wide(c));
        if !tight {
            all.push(' ');
        }
        all.push_str(more);
    }
}

fn loudness(moment: &[f32]) -> f32 {
    (moment.iter().map(|s| s * s).sum::<f32>() / moment.len().max(1) as f32).sqrt()
}

fn loudest(sound: &[f32]) -> f32 {
    sound.chunks(MOMENT).map(loudness).fold(0.0, f32::max)
}

/// Whether someone speaks in it. Speech goes up and down; the noise of a
/// room or a microphone stays about the same, and the model would find
/// words in it.
fn speaks(sound: &[f32]) -> bool {
    let mut loud: Vec<f32> = sound.chunks(MOMENT).map(loudness).collect();
    loud.sort_by(f32::total_cmp);
    // A click is loud for a moment only.
    let Some(high) = loud.len().checked_sub(3).map(|i| loud[i]) else {
        return false;
    };
    high > LOUD || (high > SILENCE && high > 3.0 * loud[loud.len() / 10])
}

/// The middle of the quietest 300 ms, away from both ends.
fn quietest(sound: &[f32]) -> usize {
    const WIDE: usize = 15;
    let loud: Vec<f32> = sound
        .as_chunks::<MOMENT>()
        .0
        .iter()
        .map(|m| loudness(m))
        .collect();
    let edge = EDGE * RATE / MOMENT;
    // Of two that are as quiet, the later one: longer pieces read better.
    let at = (edge..loud.len().saturating_sub(edge + WIDE))
        .map(|i| (i, loud[i..i + WIDE].iter().sum::<f32>()))
        .reduce(|a, b| if b.1 <= a.1 { b } else { a })
        .map_or(loud.len() / 2, |(i, _)| i + WIDE / 2);
    at * MOMENT
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Reads one token for each second that is loud: the sample's value
    /// tells which. A negative one goes on with the word before it.
    struct Fake(RefCell<Vec<(usize, usize)>>);

    impl Reader for Fake {
        fn read(&self, s: &[f32], said: &[u32], _: &How) -> Result<Vec<u32>> {
            self.0.borrow_mut().push((s.len() / RATE, said.len()));
            let ids = s.chunks(RATE).map(|c| (c[c.len() / 2] * 1000.0).round());
            Ok(ids
                .filter(|v| *v != 0.0)
                .map(|v| v as i32 as u32)
                .skip(said.len())
                .collect())
        }
        fn text(&self, ids: &[u32]) -> String {
            let word = |i: &u32| match *i as i32 {
                n if n < 0 => format!("-{}", -n),
                n => format!(" {n}"),
            };
            ids.iter().map(word).collect()
        }
        fn starts_word(&self, id: u32) -> bool {
            id as i32 > 0
        }
    }

    fn second(id: i32) -> Vec<f32> {
        vec![id as f32 / 1000.0; RATE]
    }

    fn how(live: bool) -> How {
        How {
            live,
            language: None,
            mode: Mode::Clean,
        }
    }

    #[test]
    fn a_word_settles_when_two_readings_agree_and_another_follows() {
        let r = Fake(RefCell::default());
        let mut s = Speech::new(how(true));
        let mut say = |id: i32| {
            s.hear(&second(id));
            let t = s.step(&r).unwrap();
            t.map(|t| (t.settled, t.guess))
        };
        let t = |a: &str, b: &str| Some((a.to_owned(), b.to_owned()));
        assert_eq!(say(11), t("", "11"));
        assert_eq!(say(12), t("", "11 12"));
        // 11 is done: both readings went on with 12.
        assert_eq!(say(-13), t("11", " 12-13"));
        // 12 has grown since, so 12-13 isn't settled yet.
        assert_eq!(say(14), t("11", " 12-13 14"));
        assert_eq!(say(15), t("11 12-13", " 14 15"));
        assert_eq!(say(0), None, "quiet says nothing new");
        assert_eq!(s.end(&r).unwrap(), "11 12-13 14 15");
        let calls = r.0.borrow();
        assert_eq!(calls.last(), Some(&(6, 0)), "the end reads all of it");
        assert_eq!(calls.len(), 6, "and quiet isn't read");
    }

    #[test]
    fn long_speech_is_cut_where_it_is_quiet_and_loses_nothing() {
        for live in [true, false] {
            let r = Fake(RefCell::default());
            let mut s = Speech::new(how(live));
            let mut want = Vec::new();
            for i in 1..=60 {
                let id = if i % 9 == 0 { 0 } else { 10 + i };
                if id != 0 {
                    want.push(id.to_string());
                }
                s.hear(&second(id));
                s.step(&r).unwrap();
            }
            assert!(s.sound.len() <= LONG * RATE);
            assert_eq!(s.end(&r).unwrap(), want.join(" "));
            let most = r.0.borrow().iter().map(|c| c.0).max();
            assert!(most <= Some(LONG), "{most:?}");
        }
    }

    #[test]
    fn it_reads_only_at_the_end_when_not_live_and_never_reads_silence() {
        let r = Fake(RefCell::default());
        let mut s = Speech::new(how(false));
        s.hear(&second(15));
        assert_eq!(s.step(&r).unwrap(), None);
        assert_eq!(s.end(&r).unwrap(), "15");
        let mut s = Speech::new(how(true));
        s.hear(&vec![0.005; RATE * 3]);
        assert_eq!(s.step(&r).unwrap(), None);
        assert_eq!(s.end(&r).unwrap(), "");
        assert_eq!(r.0.borrow().len(), 1);
    }

    #[test]
    fn a_quiet_microphone_is_heard_and_a_noisy_one_isnt_when_nobody_speaks() {
        // As loud as the quietest recording that the model reads well.
        let mut quiet = vec![0.0001; RATE];
        quiet.extend(vec![0.002; RATE / 2]);
        assert!(speaks(&quiet));
        assert!(!speaks(&vec![0.004; RATE * 5]), "a fan");
        assert!(speaks(&vec![0.05; RATE / 3]), "a short word, no pause");
        let mut click = vec![0.0001; RATE];
        click[..MOMENT].fill(0.5);
        assert!(!speaks(&click));
        assert!(!speaks(&[]));
    }

    #[test]
    fn pieces_join_with_a_space_except_in_chinese() {
        let mut a = "One.".to_owned();
        join(&mut a, " Two.");
        assert_eq!(a, "One. Two.");
        let mut a = "很多人".to_owned();
        join(&mut a, "认为");
        assert_eq!(a, "很多人认为");
    }
}
