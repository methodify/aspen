//! `aspen-speech <model folder> [--cpu]`: reads speech for the node that
//! started it (docs/SPEECH.md). A program of its own, because the model's
//! code is bigger than all of Aspen: a machine gets it once speech to text
//! is on there. It gets sound and gives text, a line of JSON at a time, and stops when
//! the node that started it does.

use std::collections::HashMap;
use std::io::{BufRead as _, Write as _};
use std::path::Path;
use std::sync::mpsc;

use anyhow::{bail, Result};
use aspen_core::speech::{Ask, Tell};
use aspen_speech::live::{How, Speech};
use aspen_speech::{Mode, Model, Where, RATE};
use base64::Engine as _;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(folder), cpu) = (args.first(), args.iter().any(|a| a == "--cpu")) else {
        bail!("aspen-speech reads speech for Aspen, which starts it by itself");
    };
    let folder = Path::new(folder);
    // A panic anywhere, also on the thread that talks to the GPU, ends it:
    // the node starts another.
    std::panic::set_hook(Box::new(|p| {
        eprintln!("{}", p.to_string().replace('\n', " "));
        std::process::exit(3);
    }));
    let (to, asks) = mpsc::channel::<Ask>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            match serde_json::from_str(&line) {
                Ok(a) => drop(to.send(a)),
                Err(e) => eprintln!("a line that doesn't read: {e}"),
            }
        }
        std::process::exit(0);
    });
    let gpu = if cpu { None } else { aspen_speech::gpu() };
    let at = if gpu.is_some() {
        Where::Gpu
    } else {
        Where::Cpu
    };
    let model = Model::load(folder, at)?;
    // The first reading on a GPU builds its programs: do it before someone
    // waits for text.
    let hum: Vec<f32> = (0..RATE).map(|i| (i as f32 * 0.05).sin() * 0.01).collect();
    model.run(&hum, &[], Some("en"), Mode::Clean)?;
    tell(&Tell::Ready { gpu });

    let mut talks: HashMap<String, Speech> = HashMap::new();
    let mut ended: Vec<String> = Vec::new();
    loop {
        // Everything that came while the model read, and then read again.
        let mut next = if talks.is_empty() {
            asks.recv().ok()
        } else {
            asks.recv_timeout(std::time::Duration::from_millis(50)).ok()
        };
        while let Some(ask) = next {
            match ask {
                Ask::Drop { id } => drop(talks.remove(&id)),
                Ask::Say {
                    id,
                    how,
                    sound,
                    end,
                } => {
                    let bytes = base64::engine::general_purpose::STANDARD.decode(sound)?;
                    let sound: Vec<f32> = bytes
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
                        .collect();
                    let talk = talks.entry(id.clone()).or_insert_with(|| {
                        Speech::new(How {
                            live: how.live,
                            language: how.language,
                            mode: if how.verbatim {
                                Mode::Verbatim
                            } else {
                                Mode::Clean
                            },
                        })
                    });
                    talk.hear(&sound);
                    if end {
                        ended.push(id);
                    }
                }
            }
            next = asks.try_recv().ok();
        }
        for id in ended.drain(..) {
            let Some(talk) = talks.remove(&id) else {
                continue;
            };
            tell(&match talk.end(&model) {
                Ok(text) => Tell::Done { id, text },
                Err(e) => failed(id, &e),
            });
        }
        let mut broken = Vec::new();
        for (id, talk) in &mut talks {
            match talk.step(&model) {
                Ok(None) => {}
                Ok(Some(t)) => tell(&Tell::Text {
                    id: id.clone(),
                    settled: t.settled,
                    guess: t.guess,
                }),
                Err(e) => {
                    tell(&failed(id.clone(), &e));
                    broken.push(id.clone());
                }
            }
        }
        for id in broken {
            talks.remove(&id);
        }
    }
}

fn failed(id: String, e: &anyhow::Error) -> Tell {
    Tell::Failed {
        id,
        error: format!("{e:#}"),
    }
}

fn tell(t: &Tell) {
    let mut out = std::io::stdout().lock();
    let line = serde_json::to_string(t).unwrap_or_default();
    if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
        std::process::exit(0);
    }
}
