//! `check <model folder> <cpu|gpu> [times]`: the model's own test
//! recordings against the text it is known to give, and how long each took.
use aspen_speech::{Mode, Model, Where};
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let folder = std::path::Path::new(&a[1]);
    let at = if a[2] == "gpu" {
        Where::Gpu
    } else {
        Where::Cpu
    };
    let t = Instant::now();
    let m = Model::load(folder, at)?;
    println!(
        "loaded in {:.1} s, {}",
        t.elapsed().as_secs_f64(),
        m.precision()
    );
    let tests: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(folder.join("tests/samples.json"))?)?;
    let only = a.get(3).map(String::as_str).unwrap_or("");
    let (mut same, mut all) = (0, 0);
    for s in tests["samples"].as_array().unwrap() {
        let lang = s["language"].as_str().unwrap();
        if !only.is_empty() && lang != only {
            continue;
        }
        let mut wav =
            hound::WavReader::open(folder.join("tests").join(s["audio"].as_str().unwrap()))?;
        let pcm: Vec<f32> = match wav.spec().sample_format {
            hound::SampleFormat::Int => wav
                .samples::<i16>()
                .map(|v| v.unwrap() as f32 / 32768.0)
                .collect(),
            hound::SampleFormat::Float => wav.samples::<f32>().map(|v| v.unwrap()).collect(),
        };
        for (mode, key) in [(Mode::Verbatim, "verbatim"), (Mode::Clean, "clean")] {
            let t = Instant::now();
            let r = m.run(&pcm, &[], Some(lang), mode)?;
            let took = t.elapsed().as_secs_f64();
            let want = s["outputs"][key]["transcript"].as_str().unwrap();
            let ok = r.text.trim() == want;
            all += 1;
            same += usize::from(ok);
            let c = r.clock;
            println!("{} {lang} {key} {:.1} s of sound in {took:.2} s (mel {:.0}, encode {:.0}, decode {:.0} ms, {} tokens)",
                if ok { "same" } else { "DIFF" }, pcm.len() as f64 / 16e3, c.mel, c.encode, c.decode, r.ids.len());
            if !ok {
                println!("  got  {}\n  want {want}", r.text.trim());
            }
        }
    }
    println!("{same} of {all} the same");
    Ok(())
}
