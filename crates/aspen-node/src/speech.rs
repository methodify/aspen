//! Speech to text for the console's message box (docs/SPEECH.md).
//!
//! The console sends sound in small pieces and gets the text so far. The
//! model reads it in a program of its own, `aspen-speech`, the worker: a
//! graphics driver that crashes takes only that down, and its memory is
//! free again once nobody has spoken for a while. The program and the model
//! are downloaded once speech to text is on. The sound is kept until
//! its text is done, in memory only, so a new worker can start over.

use std::collections::HashMap;
use std::io::{BufRead as _, Read as _, Seek as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use aspen_core::speech::{Ask, How, Tell};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Digest as _;

use crate::node::NodeInner;

const MODEL: &str = "CohereLabs/cohere-transcribe-2.0-nano";
/// The exact version, so its files are the ones named below.
const REVISION: &str = "d99838e261282b5198596c33d7a106ca66230ff0";
/// Name, size, and SHA-256.
const FILES: [(&str, u64, &str); 2] = [
    (
        "tokenizer.json",
        1_816_684,
        "e1d0e811976d86979b8d4320d26b52c626b45588b1d9bb39846613bdb054fee5",
    ),
    (
        "model.safetensors",
        912_147_414,
        "4b59b6cec716eb988ac7e2e519293d42c5ddd6c615f58914849508f6d2bedc14",
    ),
];
/// What the model hears: 16-bit samples, 16,000 a second, one channel.
const BYTES_A_SECOND: usize = 32_000;
/// The longest one may speak at a time.
const LONGEST: usize = 15 * 60 * BYTES_A_SECOND;
/// A worker with nothing to do stops after this.
const IDLE: Duration = Duration::from_secs(20 * 60);
/// Loading takes some 10 seconds. A driver that hangs is given up on.
const STARTING: Duration = Duration::from_secs(90);
/// Speech that no console asks about any more.
const LEFT: Duration = Duration::from_secs(120);
/// One answer waits at most this long for the text. The console asks again.
const WAIT: Duration = Duration::from_secs(8);

/// `speech` in the node's settings.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpeechSettings {
    /// Read speech on this machine. Off until someone turns it on: the
    /// model is a download of 914 MB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<bool>,
    /// Consoles attached here have another machine read their speech.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// Never use the GPU.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<bool>,
}

#[derive(Default)]
pub struct Speech {
    state: Mutex<State>,
    news: tokio::sync::Notify,
    /// What this node was built for: names the program to download.
    target: std::sync::OnceLock<&'static str>,
}

#[derive(Default)]
struct State {
    /// Bytes that are here, and all of them, while it downloads.
    getting: Option<(u64, u64)>,
    /// Why the download stopped.
    not_got: Option<String>,
    worker: Option<Worker>,
    /// Workers so far, to tell a late word of an old one.
    started: u64,
    /// The GPU's worker stopped by itself: use the CPU from here on.
    no_gpu: bool,
    /// Where that one was reading, or trying to.
    gpu_failed: bool,
    /// Why there is no text.
    failed: Option<String>,
    talks: HashMap<String, Talk>,
}

struct Worker {
    n: u64,
    child: Child,
    stdin: ChildStdin,
    /// Set once it can read: the GPU's name, or none for the CPU.
    ready: Option<Option<String>>,
    tries_gpu: bool,
    since: Instant,
    used: Instant,
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// What one person says, from the key's press to its release.
struct Talk {
    how: How,
    sound: Vec<u8>,
    end: bool,
    settled: String,
    guess: String,
    /// The text, or why there is none.
    done: Option<Result<String, String>>,
    asked: Instant,
}

impl Talk {
    fn new(how: How) -> Self {
        Self {
            how,
            sound: Vec::new(),
            end: false,
            settled: String::new(),
            guess: String::new(),
            done: None,
            asked: Instant::now(),
        }
    }

    /// Take sound that starts at byte `at`. A console that didn't hear the
    /// answer sends the same piece again: only what is new is kept.
    fn hear(&mut self, at: usize, sound: &[u8]) -> Result<Vec<u8>> {
        // What is done needs no sound, and has let go of its own.
        if self.end || self.done.is_some() {
            return Ok(Vec::new());
        }
        let have = self.sound.len();
        if at > have {
            bail!("some of the sound is missing. Say it again");
        }
        let new = sound.get(have - at..).unwrap_or_default();
        if have + new.len() > LONGEST {
            bail!(
                "that is more than {} minutes",
                LONGEST / BYTES_A_SECOND / 60
            );
        }
        self.sound.extend_from_slice(new);
        Ok(new.to_vec())
    }
}

/// One call of the console's.
#[derive(Debug, Deserialize)]
struct Say {
    /// Made up by the console, for each time someone speaks.
    id: String,
    #[serde(default)]
    how: How,
    /// Where `sound` starts, in bytes from the first one.
    #[serde(default)]
    at: usize,
    #[serde(default)]
    sound: String,
    /// The person is done, or changed their mind.
    #[serde(default)]
    end: bool,
    #[serde(default)]
    cancel: bool,
}

pub fn folder(data_dir: &Path) -> PathBuf {
    data_dir.join("speech").join(&REVISION[..12])
}

fn size() -> u64 {
    FILES.iter().map(|f| f.1).sum()
}

/// Whether the model is here.
fn has_model(data_dir: &Path) -> bool {
    let dir = folder(data_dir);
    // The name is there only once the file is whole and checked.
    FILES.iter().all(|(name, size, _)| {
        std::fs::metadata(dir.join(name)).is_ok_and(|m| m.is_file() && m.len() == *size)
    })
}

/// The program that reads speech: beside this one, where someone built or
/// put it there, or else the downloaded one of the same version.
fn program(data_dir: &Path) -> Option<PathBuf> {
    let name = format!("aspen-speech{}", std::env::consts::EXE_SUFFIX);
    let beside = std::env::current_exe().ok().map(|e| e.with_file_name(name));
    let got = downloaded(data_dir);
    beside
        .filter(|p| p.is_file())
        .or_else(|| got.is_file().then_some(got))
}

fn downloaded(data_dir: &Path) -> PathBuf {
    data_dir.join("speech").join(format!(
        "aspen-speech-{}{}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::EXE_SUFFIX
    ))
}

fn is_here(data_dir: &Path) -> bool {
    has_model(data_dir) && program(data_dir).is_some()
}

fn data_dir(inner: &NodeInner) -> Result<&Path> {
    inner.data_dir.as_deref().context("node has no data dir")
}

fn settings(inner: &NodeInner) -> SpeechSettings {
    let dir = inner.data_dir.as_deref();
    dir.map(|d| crate::settings::load(d).speech)
        .unwrap_or_default()
}

/// This machine, as the console names it.
fn me(inner: &NodeInner) -> String {
    match inner.mesh() {
        Some(_) => inner.node_name(),
        None => crate::federation::hostname().unwrap_or_else(|| inner.node_name()),
    }
}

/// The machine that reads speech for consoles attached here, when it is
/// another one.
pub fn elsewhere(inner: &NodeInner) -> Option<String> {
    let node = settings(inner).node.filter(|n| !n.trim().is_empty())?;
    (node != inner.node_name()).then_some(node)
}

pub async fn serve(inner: &Arc<NodeInner>, op: &str, body: Value) -> Result<Value> {
    match op {
        "speech" => status(inner),
        "speech_say" => say(inner, serde_json::from_value(body)?).await,
        "speech_drop" => {
            drop_model(inner)?;
            status(inner)
        }
        _ => bail!("no such call"),
    }
}

fn status(inner: &Arc<NodeInner>) -> Result<Value> {
    let dir = data_dir(inner)?;
    let set = settings(inner);
    let here = is_here(dir);
    let s = inner.speech.lock();
    let on = set.on == Some(true);
    let state = match (on, here) {
        (false, _) => "off",
        (true, true) => "ready",
        (true, false) if s.getting.is_some() => "getting",
        (true, false) => "failed",
    };
    let w = s.worker.as_ref();
    let gpu = w.and_then(|w| w.ready.clone());
    Ok(json!({
        "machine": me(inner),
        "state": state,
        // The model's files, whether speech is on or not.
        "here": has_model(dir),
        "got": s.getting.map(|g| g.0),
        "size": s.getting.map_or_else(size, |g| g.1),
        "error": s.not_got.clone().or_else(|| s.failed.clone()),
        "running": w.is_some(),
        // Known once it has started: where it reads.
        "on_gpu": gpu.as_ref().map(|g| g.is_some()),
        "gpu": gpu.flatten(),
        "gpu_failed": s.gpu_failed,
    }))
}

fn drop_model(inner: &Arc<NodeInner>) -> Result<()> {
    if settings(inner).on == Some(true) {
        bail!("turn speech to text off first");
    }
    let dir = data_dir(inner)?.join("speech");
    let old = inner.speech.lock().worker.take();
    drop(old);
    match std::fs::remove_dir_all(&dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(e).with_context(|| format!("deleting {}", dir.display()))
        }
        _ => Ok(()),
    }
}

/// Do as the settings say: at the start, and when they change.
pub fn follow(inner: &Arc<NodeInner>) {
    let Ok(dir) = data_dir(inner) else { return };
    let set = settings(inner);
    let old = {
        let mut s = inner.speech.lock();
        s.no_gpu = false;
        s.gpu_failed = false;
        s.failed = None;
        // The next words start one that does as the settings say now.
        let wrong = s
            .worker
            .as_ref()
            .is_some_and(|w| set.on != Some(true) || w.tries_gpu == (set.cpu == Some(true)));
        let old = if wrong { s.worker.take() } else { None };
        if set.on != Some(true) {
            s.not_got = None;
            s.talks.clear();
        } else if s.getting.is_none() && !is_here(dir) {
            s.getting = Some((0, size()));
            s.not_got = None;
            let (i, d) = (inner.clone(), dir.to_owned());
            std::thread::spawn(move || {
                let r = get(&i, &d);
                let mut s = i.speech.lock();
                s.getting = None;
                match r {
                    Ok(()) => tracing::info!("the speech model is here"),
                    Err(e) => {
                        tracing::warn!("downloading the speech model: {e:#}");
                        s.not_got = Some(format!("{e:#}"));
                    }
                }
            });
        }
        old
    };
    drop(old);
}

/// Download what isn't here yet. A download that was cut off goes on where
/// it stopped.
fn get(inner: &Arc<NodeInner>, data_dir: &Path) -> Result<()> {
    let dir = folder(data_dir);
    std::fs::create_dir_all(&dir)?;
    let http = crate::place::http(None)?;
    if program(data_dir).is_none() {
        get_program(inner, &http, data_dir)?;
    }
    let mut before = 0;
    for (name, size, sha) in FILES {
        let to = dir.join(name);
        if std::fs::metadata(&to).is_ok_and(|m| m.len() == size) {
            before += size;
            continue;
        }
        let part = dir.join(format!("{name}.part"));
        let url = format!("https://huggingface.co/{MODEL}/resolve/{REVISION}/{name}");
        get_checked(inner, &http, &url, &part, size, sha, before)?;
        std::fs::rename(&part, &to).with_context(|| format!("saving {}", to.display()))?;
        before += size;
    }
    Ok(())
}

/// `aspen-speech` from the release that this node is from, and away with
/// the ones of other versions.
fn get_program(inner: &Arc<NodeInner>, http: &ureq::Agent, data_dir: &Path) -> Result<()> {
    let target = inner.speech.target.get().copied().unwrap_or("unknown");
    let asset = format!("aspen-speech-{target}{}", std::env::consts::EXE_SUFFIX);
    let version = env!("CARGO_PKG_VERSION");
    let info = crate::release::named(&crate::release::channel(), version, &asset);
    let find = |n: &str| {
        let u = info.asset_urls.iter().find(|(name, _)| name == n);
        u.map(|(_, u)| u.clone()).context("no address")
    };
    let sums = match http.get(&find("SHA256SUMS")?).call() {
        Ok(r) => r.into_string()?,
        Err(ureq::Error::Status(404, _)) => {
            bail!("there is no release {version} with the program that reads speech")
        }
        Err(e) => return Err(crate::release::describe(e)),
    };
    let sha = sums
        .lines()
        .filter_map(|l| l.split_once("  "))
        .find(|(_, name)| name.trim() == asset)
        .map(|(sha, _)| sha.trim())
        .with_context(|| format!("release {version} has no {asset}"))?;
    let to = downloaded(data_dir);
    let part = to.with_extension("part");
    // One of another version may have been left half done.
    let _ = std::fs::remove_file(&part);
    get_checked(inner, http, &find(&asset)?, &part, 0, sha, 0)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::rename(&part, &to).with_context(|| format!("saving {}", to.display()))?;
    for f in std::fs::read_dir(data_dir.join("speech"))?.flatten() {
        let old = f.file_name().to_string_lossy().starts_with("aspen-speech-");
        if old && f.path() != to {
            let _ = std::fs::remove_file(f.path());
        }
    }
    Ok(())
}

/// One file, tried a few times, and checked. `size` is 0 when only the
/// server knows it; `before` is how much came before this file.
fn get_checked(
    inner: &Arc<NodeInner>,
    http: &ureq::Agent,
    url: &str,
    part: &Path,
    size: u64,
    sha: &str,
    before: u64,
) -> Result<()> {
    let mut tries = 0;
    while let Err(e) = get_file(http, url, part, size, &mut |got, of| {
        // The program's own bar is short, and the model's follows it.
        let all = if size == 0 { of } else { self::size() };
        inner.speech.lock().getting = Some((before + got, all));
        // Turned off meanwhile: what came so far stays.
        settings(inner).on == Some(true)
    }) {
        if tries == 4 || settings(inner).on != Some(true) {
            return Err(e);
        }
        tracing::info!("the download for speech to text stopped, and goes on: {e:#}");
        tries += 1;
        std::thread::sleep(Duration::from_secs(2 << tries));
    }
    let mut sum = sha2::Sha256::new();
    std::io::copy(&mut std::fs::File::open(part)?, &mut sum)?;
    if hex(&sum.finalize()) != sha {
        let _ = std::fs::remove_file(part);
        bail!("a file arrived damaged. Try again");
    }
    Ok(())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// `go(bytes, of)` hears how far it is about each second, and says whether
/// to go on.
fn get_file(
    http: &ureq::Agent,
    url: &str,
    part: &Path,
    size: u64,
    go: &mut dyn FnMut(u64, u64) -> bool,
) -> Result<()> {
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(part)
        .with_context(|| format!("saving {}", part.display()))?;
    let mut got = f.seek(std::io::SeekFrom::End(0))?;
    if size == 0 || got > size {
        f.set_len(0)?;
        got = f.seek(std::io::SeekFrom::Start(0))?;
    }
    if size > 0 && got == size {
        return Ok(());
    }
    let mut req = http.get(url);
    if got > 0 {
        req = req.set("Range", &format!("bytes={got}-"));
    }
    let host = url.split('/').nth(2).unwrap_or(url);
    let r = match req.call() {
        Ok(r) => r,
        Err(ureq::Error::Status(code, _)) => bail!("{host} answered with the error {code}"),
        Err(ureq::Error::Transport(e)) => {
            bail!("{host} didn't answer: {}", crate::place::why(&e))
        }
    };
    if got > 0 && r.status() != 206 {
        // It sends all of it again.
        f.set_len(0)?;
        got = f.seek(std::io::SeekFrom::Start(0))?;
    }
    let size = match size {
        0 => r
            .header("Content-Length")
            .and_then(|l| l.parse().ok())
            .context("the server didn't say how long the file is")?,
        known => known,
    };
    let mut from = r.into_reader().take(size - got + 1);
    let mut buf = vec![0u8; 256 * 1024];
    let mut told = Instant::now();
    if !go(got, size) {
        bail!("speech to text was turned off");
    }
    loop {
        let n = from.read(&mut buf).context("the download was cut off")?;
        if n == 0 {
            break;
        }
        f.write_all(&buf[..n])
            .with_context(|| format!("saving {}", part.display()))?;
        got += n as u64;
        if told.elapsed() > Duration::from_millis(700) {
            told = Instant::now();
            if !go(got, size) {
                bail!("speech to text was turned off");
            }
        }
    }
    if got < size {
        bail!("the download was cut off");
    }
    if got > size {
        f.set_len(0)?;
        bail!("the file is longer than it should be");
    }
    Ok(())
}

async fn say(inner: &Arc<NodeInner>, b: Say) -> Result<Value> {
    let me = me(inner);
    if b.id.is_empty() || b.id.len() > 64 {
        bail!("bad id");
    }
    let speech = &inner.speech;
    if b.cancel {
        let mut s = speech.lock();
        if s.talks.remove(&b.id).is_some_and(|t| t.done.is_none()) {
            s.send(&Ask::Drop { id: b.id });
        }
        return Ok(json!({}));
    }
    if settings(inner).on != Some(true) {
        bail!("speech to text is off on {me}");
    }
    if !is_here(data_dir(inner)?) {
        bail!("{me} doesn't have the speech model yet");
    }
    let sound = base64::engine::general_purpose::STANDARD
        .decode(&b.sound)
        .context("bad sound")?;
    let text = {
        let mut s = speech.lock();
        if b.at > 0 && !s.talks.contains_key(&b.id) {
            bail!("{me} no longer has the start of that. Say it again");
        }
        let t = s
            .talks
            .entry(b.id.clone())
            .or_insert_with(|| Talk::new(b.how.clone()));
        t.asked = Instant::now();
        let new = t.hear(b.at, &sound)?;
        let ends = b.end && !t.end;
        t.end |= b.end;
        let (how, done) = (t.how.clone(), t.done.is_some());
        if done {
            // Its console didn't hear the answer.
        } else if s.worker.is_none() {
            // It gets all of the sound there is, this piece too.
            start(inner, &mut s)?;
        } else if ends || !new.is_empty() {
            s.send(&Ask::Say {
                id: b.id.clone(),
                how,
                sound: base64::engine::general_purpose::STANDARD.encode(new),
                end: ends,
            });
        }
        s.answer(&b.id)?
    };
    if !b.end {
        return Ok(text);
    }
    let until = Instant::now() + WAIT;
    loop {
        let news = speech.news.notified();
        tokio::pin!(news);
        news.as_mut().enable();
        let text = {
            let mut s = speech.lock();
            if let Some(t) = s.talks.get_mut(&b.id) {
                t.asked = Instant::now();
            }
            s.answer(&b.id)?
        };
        let left = until.saturating_duration_since(Instant::now());
        // Not done yet: the console asks again with the same id.
        if text.get("text").is_some() || left.is_zero() {
            return Ok(text);
        }
        let _ = tokio::time::timeout(left, news).await;
    }
}

impl State {
    fn send(&mut self, ask: &Ask) {
        let Some(w) = &mut self.worker else { return };
        w.used = Instant::now();
        // One that has stopped is noticed where it is listened to.
        if let Ok(mut line) = serde_json::to_vec(ask) {
            line.push(b'\n');
            let _ = w.stdin.write_all(&line).and_then(|()| w.stdin.flush());
        }
    }

    fn answer(&self, id: &str) -> Result<Value> {
        let t = self.talks.get(id).ok_or_else(|| anyhow!("canceled"))?;
        Ok(match &t.done {
            Some(Ok(text)) => json!({ "text": text }),
            Some(Err(e)) => bail!("{e}"),
            None => json!({
                "settled": t.settled,
                "guess": t.guess,
                // The model is loading, which takes a while the first time.
                "starting": self.worker.as_ref().is_none_or(|w| w.ready.is_none()),
            }),
        })
    }
}

impl Speech {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Start a worker, and give it everything that isn't text yet.
fn start(inner: &Arc<NodeInner>, s: &mut State) -> Result<()> {
    let dir = data_dir(inner)?;
    let gpu = !s.no_gpu && settings(inner).cpu != Some(true);
    let log = std::fs::File::create(dir.join("speech.log"))?;
    let exe = program(dir).context("the program that reads speech isn't here")?;
    let mut cmd = aspen_core::process::quiet_command(exe);
    cmd.arg(folder(dir));
    if !gpu {
        cmd.arg("--cpu");
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(log)
        .spawn()
        .context("starting the speech model")?;
    let stdin = child.stdin.take().context("no stdin")?;
    let stdout = child.stdout.take().context("no stdout")?;
    s.started += 1;
    let n = s.started;
    s.failed = None;
    s.worker = Some(Worker {
        n,
        child,
        stdin,
        ready: None,
        tries_gpu: gpu,
        since: Instant::now(),
        used: Instant::now(),
    });
    let i = inner.clone();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            match serde_json::from_str::<Tell>(&line) {
                Ok(t) => i.speech.told(n, t),
                Err(e) => tracing::debug!("speech: {e}: {line}"),
            }
        }
        stopped(&i, n);
    });
    let waiting: Vec<Ask> = s
        .talks
        .iter()
        .filter(|(_, t)| t.done.is_none())
        .map(|(id, t)| Ask::Say {
            id: id.clone(),
            how: t.how.clone(),
            sound: base64::engine::general_purpose::STANDARD.encode(&t.sound),
            end: t.end,
        })
        .collect();
    for ask in &waiting {
        s.send(ask);
    }
    Ok(())
}

impl Speech {
    fn told(&self, n: u64, t: Tell) {
        let mut s = self.lock();
        let Some(w) = s.worker.as_mut().filter(|w| w.n == n) else {
            return;
        };
        w.used = Instant::now();
        match t {
            Tell::Ready { gpu } => {
                let took = w.since.elapsed().as_secs_f64();
                let on = gpu.as_deref().unwrap_or("the CPU");
                tracing::info!("speech to text reads on {on}, after {took:.1} s");
                w.ready = Some(gpu);
            }
            Tell::Text { id, settled, guess } => {
                if let Some(t) = s.talks.get_mut(&id) {
                    (t.settled, t.guess) = (settled, guess);
                }
            }
            Tell::Done { id, text } => s.done(&id, Ok(text)),
            Tell::Failed { id, error } => s.done(&id, Err(error)),
        }
        drop(s);
        self.news.notify_waiters();
    }
}

impl State {
    fn done(&mut self, id: &str, r: Result<String, String>) {
        if let Some(t) = self.talks.get_mut(id) {
            t.done = Some(r);
            // Its sound isn't needed any more.
            t.sound = Vec::new();
        }
    }
}

/// A worker's output ended. One that nobody stopped is started again on the
/// CPU, with the sound that had no text yet.
fn stopped(inner: &Arc<NodeInner>, n: u64) {
    let mut s = inner.speech.lock();
    if s.worker.as_ref().is_none_or(|w| w.n != n) {
        return;
    }
    let Some(w) = s.worker.take() else { return };
    let gpu = w.tries_gpu;
    // Without a GPU it read on the CPU from the start.
    let on_cpu = matches!(w.ready, Some(None));
    drop(w);
    let log = data_dir(inner).map(|d| std::fs::read_to_string(d.join("speech.log")));
    let log = log.ok().and_then(|r| r.ok()).unwrap_or_default();
    let last = log.lines().rfind(|l| !l.trim().is_empty());
    let why = last.unwrap_or("it gave no reason").trim().to_owned();
    tracing::warn!(gpu, "the speech model stopped: {why}");
    if gpu {
        s.no_gpu = true;
        s.gpu_failed = !on_cpu;
    }
    let waits = s.talks.values().any(|t| t.done.is_none());
    let again = if gpu && waits {
        start(inner, &mut s).err().map(|e| format!("{e:#}"))
    } else {
        (!gpu).then_some(why)
    };
    if let Some(why) = again {
        let why = format!("the speech model stopped: {why}");
        for t in s.talks.values_mut().filter(|t| t.done.is_none()) {
            t.done = Some(Err(why.clone()));
            t.sound = Vec::new();
        }
        s.failed = Some(why);
    }
    drop(s);
    inner.speech.news.notify_waiters();
}

/// `target`: what this node was built for.
pub fn spawn_loop(inner: Arc<NodeInner>, target: &'static str) {
    let _ = inner.speech.target.set(target);
    follow(&inner);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(15)).await;
            let old = {
                let mut s = inner.speech.lock();
                s.talks.retain(|_, t| t.asked.elapsed() < LEFT);
                let busy = s.talks.values().any(|t| t.done.is_none());
                match &mut s.worker {
                    // Its end is noticed like a crash's.
                    Some(w) if w.ready.is_none() && w.since.elapsed() > STARTING => {
                        let _ = w.child.kill();
                        None
                    }
                    Some(w) if !busy && w.used.elapsed() > IDLE => s.worker.take(),
                    _ => None,
                }
            };
            drop(old);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_piece_sent_again_is_heard_once() {
        let mut t = Talk::new(How::default());
        assert_eq!(t.hear(0, &[1, 2]).unwrap(), [1, 2]);
        assert_eq!(t.hear(0, &[1, 2]).unwrap(), [0u8; 0]);
        // Sent again, with what was said since.
        assert_eq!(t.hear(0, &[1, 2, 3, 4]).unwrap(), [3, 4]);
        assert_eq!(t.hear(4, &[5, 6]).unwrap(), [5, 6]);
        assert_eq!(t.sound, [1, 2, 3, 4, 5, 6]);
        assert!(t.hear(8, &[9, 9]).is_err(), "a gap");
        t.end = true;
        assert_eq!(t.hear(6, &[7, 8]).unwrap(), [0u8; 0], "it ended");
        // Its last answer got lost, and the console asks again.
        t.done = Some(Ok("text".into()));
        t.sound = Vec::new();
        assert_eq!(t.hear(4, &[5, 6]).unwrap(), [0u8; 0]);
    }

    #[test]
    fn the_longest_speech_has_an_end() {
        let mut t = Talk::new(How::default());
        t.hear(0, &vec![0; LONGEST]).unwrap();
        let e = t.hear(LONGEST, &[0, 0]).unwrap_err();
        assert_eq!(e.to_string(), "that is more than 15 minutes");
    }

    /// A server that sends `body` from the byte asked for, `cut` bytes at
    /// most each time.
    fn server(body: Vec<u8>, cut: usize) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for c in l.incoming() {
                let mut c = c.unwrap();
                let mut head = String::new();
                let mut r = std::io::BufReader::new(c.try_clone().unwrap());
                while !head.ends_with("\r\n\r\n") {
                    if r.read_line(&mut head).unwrap() == 0 {
                        break;
                    }
                }
                let from = head
                    .lines()
                    .find_map(|l| {
                        l.to_lowercase()
                            .strip_prefix("range: bytes=")
                            .map(str::to_owned)
                    })
                    .map_or(0, |r| r.trim_end_matches('-').parse::<usize>().unwrap());
                let status = if from > 0 { "206 Partial" } else { "200 OK" };
                let rest = &body[from..];
                let _ = write!(
                    c,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    rest.len()
                );
                let _ = c.write_all(&rest[..rest.len().min(cut)]);
            }
        });
        url
    }

    #[test]
    fn a_download_goes_on_where_it_was_cut_off() {
        let t = tempfile::tempdir().unwrap();
        let part = t.path().join("m.part");
        let body: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        let url = server(body.clone(), 60_000);
        let http = crate::place::http(None).unwrap();
        let one = |size| get_file(&http, &url, &part, size, &mut |_, _| true);
        assert!(one(100_000).is_err(), "cut off");
        assert_eq!(std::fs::metadata(&part).unwrap().len(), 60_000);
        one(100_000).unwrap();
        assert_eq!(std::fs::read(&part).unwrap(), body);
        // Turned off: it stops, and keeps what it has.
        std::fs::remove_file(&part).unwrap();
        let e = get_file(&http, &url, &part, 100_000, &mut |_, _| false).unwrap_err();
        assert_eq!(e.to_string(), "speech to text was turned off");
    }
}
