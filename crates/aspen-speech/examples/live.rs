//! `live <model folder> <cpu|gpu> <wav> [realtime]`: say a recording to it
//! 250 ms at a time, and print the text each time it changes.
use aspen_speech::{live::*, Mode, Model, Where, RATE};
use std::time::{Duration, Instant};

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let at = if a[2] == "gpu" { Where::Gpu } else { Where::Cpu };
    let m = Model::load(std::path::Path::new(&a[1]), at)?;
    let pcm: Vec<f32> = hound::WavReader::open(&a[3])?.samples::<i16>().map(|v| v.unwrap() as f32 / 32768.0).collect();
    let how = How { live: true, language: Some("en".into()), mode: Mode::Clean };
    m.run(&pcm[..RATE.min(pcm.len())], &[], Some("en"), Mode::Clean)?; // warm
    let mut s = Speech::new(how);
    let start = Instant::now();
    let mut fed = 0;
    while fed < pcm.len() {
        // What has been said by now.
        let now = ((start.elapsed().as_secs_f64() * RATE as f64) as usize).min(pcm.len());
        s.hear(&pcm[fed..now]);
        fed = now;
        let t = Instant::now();
        match s.step(&m)? {
            Some(x) => println!("{:5.1} s ({:4} ms) {}|{}", start.elapsed().as_secs_f64(), t.elapsed().as_millis(), x.settled, x.guess),
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    let t = Instant::now();
    println!("END after {} ms: {}", { let e = s.end(&m)?; println!("{e}"); t.elapsed().as_millis() }, "");
    Ok(())
}
