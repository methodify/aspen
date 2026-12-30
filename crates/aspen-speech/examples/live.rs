//! `live <model folder> <cpu|gpu> <recording.wav>`: says a recording to the
//! model as fast as a person did, and prints the text each time it changes.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use aspen_speech::live::{How, Speech};
use aspen_speech::{Mode, Model, Where, RATE};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let [_, folder, at, wav] = args.as_slice() else {
        anyhow::bail!("live <model folder> <cpu|gpu> <recording.wav>");
    };
    let at = if at == "gpu" { Where::Gpu } else { Where::Cpu };
    let model = Model::load(Path::new(folder), at)?;
    let sound: Vec<f32> = hound::WavReader::open(wav)
        .context("reading the recording")?
        .samples::<i16>()
        .map(|v| v.map(|v| f32::from(v) / 32768.0))
        .collect::<Result<_, _>>()?;
    let how = How {
        live: true,
        language: Some("en".into()),
        mode: Mode::Clean,
    };
    // The first reading on a GPU is slow.
    model.run(&sound[..RATE], &[], Some("en"), Mode::Clean)?;
    let mut speech = Speech::new(how);
    let (start, mut said) = (Instant::now(), 0);
    while said < sound.len() {
        let now = (start.elapsed().as_secs_f64() * RATE as f64) as usize;
        let now = now.min(sound.len());
        speech.hear(&sound[said..now]);
        said = now;
        let t = Instant::now();
        match speech.step(&model)? {
            Some(x) => {
                let (at, took) = (start.elapsed().as_secs_f64(), t.elapsed().as_millis());
                println!("{at:5.1} s ({took} ms) {} |{}", x.settled, x.guess);
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    let t = Instant::now();
    let text = speech.end(&model)?;
    println!("the end, {} ms later: {text}", t.elapsed().as_millis());
    Ok(())
}
