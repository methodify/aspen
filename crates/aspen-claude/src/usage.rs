//! Usage (docs/USAGE.md, PROPOSALS-B §4): what a session consumed and
//! cost, from its transcript. Tokens are folded from every assistant
//! message's `message.usage` per `message.model`, over the main transcript
//! and each subagent file. Money is the harness's own figure: the last
//! `cost-state` line carries `totalCostUSD` and per-model `costUSD`, so
//! no price table is needed for a session the harness has priced.
//!
//! A transcript only grows, so each file's fold is kept with the offset it
//! reached, and the next look reads what was added since (w-ada2: a long
//! session's file is hundreds of MB and changes with every message).

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelUsage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_create: u64,
    /// Assistant messages (API calls) on this model.
    pub calls: u64,
    /// The harness's priced figure for this model, when it wrote one.
    pub cost_usd: Option<f64>,
}

impl ModelUsage {
    fn add(&mut self, u: &LineUsage) {
        self.input += u.input_tokens.unwrap_or(0);
        self.output += u.output_tokens.unwrap_or(0);
        self.cache_read += u.cache_read_input_tokens.unwrap_or(0);
        self.cache_create += u.cache_creation_input_tokens.unwrap_or(0);
        self.calls += 1;
    }
    /// Take back what [`ModelUsage::add`] added for the same usage.
    fn take_back(&mut self, u: &LineUsage) {
        self.input -= u.input_tokens.unwrap_or(0);
        self.output -= u.output_tokens.unwrap_or(0);
        self.cache_read -= u.cache_read_input_tokens.unwrap_or(0);
        self.cache_create -= u.cache_creation_input_tokens.unwrap_or(0);
        self.calls -= 1;
    }
    fn tokens(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_create
    }
    fn fold(&mut self, o: &ModelUsage) {
        self.input += o.input;
        self.output += o.output;
        self.cache_read += o.cache_read;
        self.cache_create += o.cache_create;
        self.calls += o.calls;
        if let Some(c) = o.cost_usd {
            self.cost_usd = Some(self.cost_usd.unwrap_or(0.0) + c);
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SessionUsage {
    pub session_id: String,
    pub models: BTreeMap<String, ModelUsage>,
    pub total: ModelUsage,
    /// Operator (or bus) prompts in the main transcript.
    pub turns: u64,
    /// The harness's session total, from its last `cost-state` line.
    pub cost_usd: Option<f64>,
    /// How many subagent transcripts were folded in, and their tokens.
    pub subagents: u64,
    pub subagent_tokens: u64,
    pub first_ts: Option<String>,
    pub last_ts: Option<String>,
    /// Harness-reported lines added/removed, when it wrote them.
    pub lines_added: Option<u64>,
    pub lines_removed: Option<u64>,
}

/// The parts of a transcript line usage reads. The rest, which is most of
/// the file, is skipped without being built.
#[derive(Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: Option<String>,
    timestamp: Option<String>,
    #[serde(rename = "isSidechain")]
    sidechain: Option<bool>,
    #[serde(rename = "isMeta")]
    meta: Option<bool>,
    message: Option<Msg>,
    #[serde(rename = "totalCostUSD")]
    total_cost: Option<f64>,
    #[serde(rename = "totalLinesAdded")]
    lines_added: Option<u64>,
    #[serde(rename = "totalLinesRemoved")]
    lines_removed: Option<u64>,
    #[serde(rename = "modelUsage")]
    model_usage: Option<BTreeMap<String, ModelCost>>,
}

#[derive(Deserialize)]
struct ModelCost {
    #[serde(rename = "costUSD")]
    cost: Option<f64>,
}

#[derive(Deserialize)]
struct Msg {
    id: Option<String>,
    model: Option<String>,
    usage: Option<LineUsage>,
    #[serde(default)]
    content: Content,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct LineUsage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
}

/// Whether a message's content has text of its own: a string, or a text
/// block. A user line with only tool results isn't a prompt.
#[derive(Default)]
struct Content {
    text: bool,
}

impl<'de> Deserialize<'de> for Content {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Block {
            #[serde(rename = "type")]
            kind: Option<String>,
        }
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Content;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a string or a list of blocks")
            }
            fn visit_str<E>(self, _: &str) -> Result<Content, E> {
                Ok(Content { text: true })
            }
            fn visit_unit<E>(self) -> Result<Content, E> {
                Ok(Content::default())
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut a: A,
            ) -> Result<Content, A::Error> {
                let mut text = false;
                while let Some(b) = a.next_element::<Block>()? {
                    text |= b.kind.as_deref() == Some("text");
                }
                Ok(Content { text })
            }
        }
        d.deserialize_any(V)
    }
}

/// One file folded up to `offset`.
#[derive(Clone, Default, Serialize, Deserialize)]
struct FileFold {
    len: u64,
    mtime: f64,
    offset: u64,
    /// A hash of the bytes that end at `offset`: a file whose bytes there
    /// differ was written anew, and is folded from its start.
    tail: u64,
    models: BTreeMap<String, ModelUsage>,
    turns: u64,
    first_ts: Option<String>,
    last_ts: Option<String>,
    /// The last API message counted. Claude writes a line for each content
    /// block, and each repeats the message's usage: it counts once.
    last: Option<(String, String, LineUsage)>,
    cost_usd: Option<f64>,
    model_costs: BTreeMap<String, f64>,
    lines_added: Option<u64>,
    lines_removed: Option<u64>,
}

/// The hash of the (at most 256) bytes that end at `offset`.
fn tail_of(f: &mut std::fs::File, offset: u64) -> std::io::Result<u64> {
    use std::hash::{Hash, Hasher};
    let n = offset.min(256);
    let mut buf = vec![0; n as usize];
    f.seek(SeekFrom::Start(offset - n))?;
    f.read_exact(&mut buf)?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    buf.hash(&mut h);
    Ok(h.finish())
}

impl FileFold {
    fn tokens(&self) -> u64 {
        self.models.values().map(ModelUsage::tokens).sum()
    }

    /// Fold one line; false when it isn't whole JSON.
    fn line(&mut self, bytes: &[u8]) -> bool {
        let Ok(v) = serde_json::from_slice::<Line>(bytes) else {
            return false;
        };
        match v.kind.as_deref() {
            Some("assistant") => {
                let Some(msg) = v.message else { return true };
                if let Some(u) = msg.usage {
                    let model = msg.model.unwrap_or_else(|| "unknown".into());
                    if let Some((id, m, before)) = &self.last {
                        if msg.id.as_ref() == Some(id) {
                            if let Some(e) = self.models.get_mut(m) {
                                e.take_back(before);
                            }
                        }
                    }
                    self.models.entry(model.clone()).or_default().add(&u);
                    self.last = msg.id.map(|id| (id, model, u));
                }
                if let Some(ts) = v.timestamp {
                    if self.first_ts.is_none() {
                        self.first_ts = Some(ts.clone());
                    }
                    self.last_ts = Some(ts);
                }
            }
            // Count real prompts: string content or a text block, not tool
            // results.
            Some("user") => {
                let aside = v.sidechain == Some(true) || v.meta == Some(true);
                if !aside && v.message.is_some_and(|m| m.content.text) {
                    self.turns += 1;
                }
            }
            Some("cost-state") => {
                self.cost_usd = v.total_cost;
                self.lines_added = v.lines_added;
                self.lines_removed = v.lines_removed;
                self.model_costs = v
                    .model_usage
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|(m, c)| Some((m, c.cost?)))
                    .collect();
            }
            _ => {}
        }
        true
    }

    /// Bring the fold up to the file as it is now.
    fn catch_up(&mut self, path: &Path) -> std::io::Result<()> {
        let mut f = std::fs::File::open(path)?;
        let meta = f.metadata()?;
        let mtime = mtime_of(&meta);
        if self.len == meta.len() && self.mtime == mtime {
            return Ok(());
        }
        if self.offset > meta.len() || tail_of(&mut f, self.offset)? != self.tail {
            *self = Self::default();
        }
        f.seek(SeekFrom::Start(self.offset))?;
        let mut r = BufReader::with_capacity(1 << 20, f);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let n = r.read_until(b'\n', &mut buf)?;
            if n == 0 {
                break;
            }
            let whole = buf.last() == Some(&b'\n');
            // A last line with no newline yet is one being written, unless
            // it is whole already.
            if !self.line(&buf) && !whole {
                break;
            }
            self.offset += n as u64;
        }
        self.tail = tail_of(&mut r.into_inner(), self.offset)?;
        self.len = meta.len();
        self.mtime = mtime;
        Ok(())
    }
}

fn mtime_of(meta: &std::fs::Metadata) -> f64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Every subagent file of a session, and a workflow's agents one level down
/// (subagents/workflows/wf_<run>/agent-*.jsonl).
fn subagent_files(subagents: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![subagents.to_path_buf()];
    if let Ok(rd) = std::fs::read_dir(subagents.join("workflows")) {
        dirs.extend(rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
    }
    let mut out = Vec::new();
    for dir in dirs {
        if let Ok(rd) = std::fs::read_dir(&dir) {
            out.extend(
                rd.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("jsonl")),
            );
        }
    }
    out.sort();
    out
}

fn compute_files(
    folds: &mut Folds,
    session_id: &str,
    main: &Path,
    subagents: &Path,
) -> SessionUsage {
    let mut su = SessionUsage {
        session_id: session_id.to_owned(),
        ..Default::default()
    };
    let mut one = |path: &Path| -> FileFold {
        let f = folds.entry(path.to_path_buf()).or_default();
        if f.catch_up(path).is_err() {
            *f = FileFold::default();
        }
        f.clone()
    };
    let m = one(main);
    for p in subagent_files(subagents) {
        let f = one(&p);
        su.subagents += 1;
        su.subagent_tokens += f.tokens();
        for (model, u) in &f.models {
            su.models.entry(model.clone()).or_default().fold(u);
        }
    }
    for (model, u) in &m.models {
        su.models.entry(model.clone()).or_default().fold(u);
    }
    for (model, c) in m.model_costs {
        su.models.entry(model).or_default().cost_usd = Some(c);
    }
    su.turns = m.turns;
    su.first_ts = m.first_ts;
    su.last_ts = m.last_ts;
    su.cost_usd = m.cost_usd;
    su.lines_added = m.lines_added;
    su.lines_removed = m.lines_removed;
    let mut total = ModelUsage::default();
    for m in su.models.values() {
        total.fold(m);
    }
    su.total = total;
    su
}

type Folds = HashMap<PathBuf, FileFold>;

/// Held while folding, so two askers never read the same file twice.
fn folds() -> std::sync::MutexGuard<'static, Folds> {
    static FOLDS: OnceLock<Mutex<Folds>> = OnceLock::new();
    FOLDS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Fold the main transcript and every subagent file of a session, reading
/// what was added since the last look.
pub fn session_usage(project_path: &Path, session_id: &str) -> SessionUsage {
    let mut folds = folds();
    if folds.len() > 16384 {
        folds.clear();
    }
    compute_files(
        &mut folds,
        session_id,
        &crate::transcript::transcript_path(project_path, session_id),
        &crate::activity::subagents_dir(project_path, session_id),
    )
}

/// How far each file was read and what it held, to go on from after a
/// restart ([`restore`]).
pub fn save() -> Option<serde_json::Value> {
    let mut folds = folds();
    folds.retain(|p, f| f.offset > 0 && p.exists());
    serde_json::to_value(&*folds).ok()
}

/// Go on from what [`save`] gave. A file read since then keeps its own.
pub fn restore(saved: serde_json::Value) {
    if let Ok(saved) = serde_json::from_value::<Folds>(saved) {
        let mut folds = folds();
        for (p, f) in saved {
            folds.entry(p).or_insert(f);
        }
    }
}

/// What a session's usage depends on: each file's size and time. The same
/// stamp means the same usage.
pub fn usage_stamp(project_path: &Path, session_id: &str) -> Option<String> {
    let main = crate::transcript::transcript_path(project_path, session_id);
    let meta = std::fs::metadata(main).ok()?;
    let (mut n, mut len, mut newest) = (0u64, 0u64, 0f64);
    for p in subagent_files(&crate::activity::subagents_dir(project_path, session_id)) {
        if let Ok(m) = std::fs::metadata(&p) {
            n += 1;
            len += m.len();
            newest = newest.max(mtime_of(&m));
        }
    }
    Some(format!(
        "{}:{}:{n}:{len}:{newest}",
        meta.len(),
        mtime_of(&meta)
    ))
}

// ------------------------------------------------------------ saved totals

const COST_STATE: &[u8] = b"\"type\":\"cost-state\"";

fn has(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// The total in a `cost-state` line.
fn saved_total(line: &[u8]) -> Option<f64> {
    // The type is among a line's first keys; content that quotes one has
    // its quotes escaped, so it never matches.
    if !has(&line[..line.len().min(4096)], COST_STATE) {
        return None;
    }
    let v: Line = serde_json::from_slice(line).ok()?;
    (v.kind.as_deref() == Some("cost-state"))
        .then_some(v.total_cost)
        .flatten()
}

/// The total Claude saved last in a transcript: where a process that
/// resumes (or forks) the session starts counting. Read from the end.
pub fn last_saved_cost(path: &Path) -> Option<f64> {
    const CHUNK: u64 = 4 << 20;
    let mut f = std::fs::File::open(path).ok()?;
    let mut end = f.metadata().ok()?.len();
    // The start of a line whose beginning is in an earlier chunk.
    let mut rest: Vec<u8> = Vec::new();
    while end > 0 {
        let start = end.saturating_sub(CHUNK);
        let mut buf = vec![0; (end - start) as usize];
        f.seek(SeekFrom::Start(start)).ok()?;
        f.read_exact(&mut buf).ok()?;
        buf.append(&mut rest);
        let mut lines: Vec<&[u8]> = buf.split(|b| *b == b'\n').collect();
        let head = if start > 0 {
            Some(lines.remove(0))
        } else {
            None
        };
        if let Some(c) = lines.iter().rev().find_map(|l| saved_total(l)) {
            return Some(c);
        }
        rest = head.map(<[u8]>::to_vec).unwrap_or_default();
        end = start;
    }
    None
}

/// Every total Claude saved in a transcript, oldest first, with the time
/// of the line before it (a `cost-state` line has none of its own).
pub fn saved_costs(path: &Path) -> Option<Vec<(String, f64)>> {
    #[derive(Deserialize)]
    struct Stamp {
        timestamp: Option<String>,
    }
    let mut r = BufReader::with_capacity(1 << 20, std::fs::File::open(path).ok()?);
    let mut out: Vec<(String, f64)> = Vec::new();
    // Only the line before a saved total is parsed for its time.
    let mut before: Vec<Vec<u8>> = Vec::new();
    let mut ts = String::new();
    let mut buf = Vec::new();
    loop {
        buf.clear();
        if r.read_until(b'\n', &mut buf).ok()? == 0 {
            return Some(out);
        }
        if let Some(c) = saved_total(&buf) {
            let at = before.iter().rev().find_map(|l| {
                serde_json::from_slice::<Stamp>(l)
                    .ok()
                    .and_then(|s| s.timestamp)
            });
            if let Some(at) = at {
                ts = at;
            }
            before.clear();
            out.push((ts.clone(), c));
        } else {
            if before.len() == 24 {
                before.remove(0);
            }
            before.push(buf.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_usage_and_cost_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("abc.jsonl");
        let subs = dir.path().join("abc").join("subagents");
        std::fs::create_dir_all(&subs).unwrap();
        std::fs::write(
            subs.join("agent-x.jsonl"),
            r#"{"type":"assistant","message":{"model":"m2","usage":{"input_tokens":5,"output_tokens":7},"content":[]}}"#,
        )
        .unwrap();
        let lines = [
            r#"{"type":"user","message":{"role":"user","content":"hi"},"timestamp":"2026-09-07T00:00:00Z"}"#,
            r#"{"type":"assistant","timestamp":"2026-09-07T00:00:01Z","message":{"model":"m1","usage":{"input_tokens":10,"output_tokens":20,"cache_read_input_tokens":30,"cache_creation_input_tokens":40},"content":[{"type":"text","text":"x"}]}}"#,
            r#"{"type":"assistant","timestamp":"2026-09-07T00:00:02Z","message":{"model":"m1","usage":{"input_tokens":1,"output_tokens":2},"content":[]}}"#,
            r#"{"type":"cost-state","totalCostUSD":1.5,"totalLinesAdded":3,"modelUsage":{"m1":{"costUSD":1.5}}}"#,
        ];
        std::fs::write(&path, lines.join("\n")).unwrap();
        // A workflow agent, one level down, counts as a subagent too.
        let wf = subs.join("workflows").join("wf_1");
        std::fs::create_dir_all(&wf).unwrap();
        std::fs::write(
            wf.join("agent-y.jsonl"),
            r#"{"type":"assistant","message":{"model":"m2","usage":{"input_tokens":1,"output_tokens":2},"content":[]}}"#,
        )
        .unwrap();
        let mut folds = HashMap::new();
        let u = compute_files(&mut folds, "abc", &path, &subs);
        assert_eq!(u.turns, 1);
        assert_eq!(u.subagents, 2);
        assert_eq!(u.subagent_tokens, 15);
        assert_eq!(u.total.input, 17);
        assert_eq!(u.total.output, 31);
        assert_eq!(u.total.cache_read, 30);
        assert_eq!(u.total.calls, 4);
        assert_eq!(u.cost_usd, Some(1.5));
        assert_eq!(u.models["m1"].cost_usd, Some(1.5));
        assert_eq!(u.lines_added, Some(3));
        assert_eq!(u.first_ts.as_deref(), Some("2026-09-07T00:00:01Z"));
    }

    #[test]
    fn reads_only_what_was_added_and_counts_a_message_once() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.jsonl");
        let subs = dir.path().join("a").join("subagents");
        let call = |id: &str, out: u64| {
            format!(
                r#"{{"type":"assistant","timestamp":"2026-12-22T00:00:00Z","message":{{"id":"{id}","model":"m","usage":{{"input_tokens":1,"output_tokens":{out}}},"content":[]}}}}"#
            )
        };
        let mut folds = HashMap::new();
        // Two blocks of one message, the second with the final count.
        std::fs::write(&path, format!("{}\n{}\n", call("x", 5), call("x", 9))).unwrap();
        let u = compute_files(&mut folds, "a", &path, &subs);
        assert_eq!((u.total.calls, u.total.output), (1, 9));

        // Its third block, a new message, and a line still being written.
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        let next = call("z", 100);
        write!(f, "{}\n{}\n{}", call("x", 9), call("y", 2), &next[..40]).unwrap();
        let u = compute_files(&mut folds, "a", &path, &subs);
        assert_eq!((u.total.calls, u.total.output), (2, 11));
        writeln!(f, "{}", &next[40..]).unwrap();
        let u = compute_files(&mut folds, "a", &path, &subs);
        assert_eq!((u.total.calls, u.total.output), (3, 111));
        // Kept over a restart, it goes on from where it was.
        let kept = serde_json::to_string(&folds).unwrap();
        let mut folds: Folds = serde_json::from_str(&kept).unwrap();
        let at = folds[&path].offset;
        assert_eq!(at, std::fs::metadata(&path).unwrap().len());
        writeln!(f, "{}", call("z", 111)).unwrap();
        let u = compute_files(&mut folds, "a", &path, &subs);
        assert_eq!((u.total.calls, u.total.output), (3, 122));
        let fresh = compute_files(&mut HashMap::new(), "a", &path, &subs);
        assert_eq!(fresh.total.output, u.total.output);

        // Written anew, and longer than before: folded from its start.
        let anew: String = (0..9).map(|i| call(&format!("n{i}"), 1) + "\n").collect();
        std::fs::write(&path, anew).unwrap();
        let u = compute_files(&mut folds, "a", &path, &subs);
        assert_eq!((u.total.calls, u.total.output), (9, 9));
    }

    #[test]
    fn finds_the_totals_a_transcript_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.jsonl");
        let said = |t: &str, pad: usize| {
            format!(
                r#"{{"type":"user","message":{{"content":"{}\"type\":\"cost-state\""}},"timestamp":"{t}"}}"#,
                "p".repeat(pad)
            )
        };
        let cost = |c: f64| format!(r#"{{"type":"cost-state","totalCostUSD":{c}}}"#);
        // The last total is more than one read from the end.
        let text = [
            said("t1", 10),
            cost(1.5),
            cost(1.5),
            said("t2", 10),
            r#"{"type":"mode"}"#.to_owned(),
            cost(4.0),
            said("t3", 5 << 20),
            said("t4", 10),
        ]
        .join("\n");
        std::fs::write(&path, text).unwrap();
        assert_eq!(last_saved_cost(&path), Some(4.0));
        let t = |s: &str| s.to_owned();
        assert_eq!(
            saved_costs(&path),
            Some(vec![(t("t1"), 1.5), (t("t1"), 1.5), (t("t2"), 4.0)])
        );
        std::fs::write(&path, said("t1", 10)).unwrap();
        assert_eq!(last_saved_cost(&path), None);
        assert_eq!(saved_costs(&path), Some(vec![]));
        assert_eq!(saved_costs(&dir.path().join("none")), None);
    }
}
