//! The model as a whole.

use std::path::Path;
use std::time::Instant;

use anyhow::{bail, Context, Result};
use burn::tensor::{DType, Device, DeviceKind, DeviceType, Tensor, TensorData};

use crate::decoder::{Decoder, TOKENS};
use crate::encoder::Encoder;
use crate::layers::Weights;
use crate::mel::{Mel, BANDS, HOP};
use crate::tokenizer::Tokenizer;

/// The most sound for one pass, in seconds.
pub const MAX_SECONDS: usize = 35;

pub const LANGUAGES: [&str; 14] = [
    "ar", "de", "el", "en", "es", "fr", "it", "ja", "ko", "nl", "pl", "pt", "vi", "zh",
];

/// Where the model runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Where {
    Cpu,
    Gpu,
}

/// Leave out "uh" and repeated words, or keep them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Clean,
    Verbatim,
}

/// Milliseconds spent in each part.
#[derive(Debug, Clone, Copy, Default)]
pub struct Clock {
    pub mel: f64,
    pub encode: f64,
    pub decode: f64,
}

pub struct Decoded {
    /// With the space in front of the first word, when it starts one.
    pub text: String,
    /// The new tokens only, not the ones it was told to begin with.
    pub ids: Vec<u32>,
    pub clock: Clock,
}

pub struct Model {
    mel: Mel,
    encoder: Encoder,
    decoder: Decoder,
    pub(crate) tokenizer: Tokenizer,
    device: Device,
    dtype: DType,
    at: Where,
}

/// The GPU here, by name. A graphics card that is only software, as WSL has,
/// is slower than the CPU by itself, and isn't one.
pub fn gpu() -> Option<String> {
    if Device::enumerate(DeviceType::Wgpu).is_empty() {
        return None;
    }
    let id = Device::wgpu(DeviceKind::DefaultDevice).identity()?;
    id.physical.map(|_| id.name)
}

impl Model {
    /// Read the model from the folder with its files.
    pub fn load(folder: &Path, at: Where) -> Result<Self> {
        let device = match at {
            Where::Cpu => {
                // One for each core and no more: with two, it is slower.
                let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
                let _ = rayon::ThreadPoolBuilder::new()
                    .num_threads((cores / 2).clamp(1, 8))
                    .build_global();
                Device::flex()
            }
            Where::Gpu => Device::wgpu(DeviceKind::DefaultDevice),
        };
        let whole = std::env::var_os("ASPEN_SPEECH_F32").is_some();
        let dtype = if at == Where::Gpu && !whole && device.supports_dtype(DType::F16) {
            DType::F16
        } else {
            DType::F32
        };
        let path = folder.join("model.safetensors");
        let file = std::fs::File::open(&path).with_context(|| format!("{}", path.display()))?;
        // Safety: nothing else writes a model file once it is in place.
        let bytes = unsafe { memmap2::Mmap::map(&file)? };
        let w = Weights::new(&bytes, device.clone(), dtype)?;
        let json = std::fs::read_to_string(folder.join("tokenizer.json"))?;
        Ok(Self {
            mel: Mel::new(),
            encoder: Encoder::load(&w)?,
            decoder: Decoder::load(&w)?,
            tokenizer: Tokenizer::read(&json)?,
            device,
            dtype,
            at,
        })
    }

    /// Some token, to try out a reading that begins with words.
    pub fn a_word(&self) -> Result<u32> {
        self.tokenizer.id("\u{2581}the")
    }

    pub fn precision(&self) -> &'static str {
        if self.dtype == DType::F16 {
            "f16"
        } else {
            "f32"
        }
    }

    /// What `samples` say, in one pass. `said` are the tokens that the text
    /// is known to begin with. `language` is one of [`LANGUAGES`], or none
    /// for the model to hear it.
    pub fn run(
        &self,
        samples: &[f32],
        said: &[u32],
        language: Option<&str>,
        mode: Mode,
    ) -> Result<Decoded> {
        if samples.len() > MAX_SECONDS * crate::RATE {
            bail!("more than {MAX_SECONDS} seconds in one pass");
        }
        let mut clock = Clock::default();
        let mut none = Decoded {
            text: String::new(),
            ids: Vec::new(),
            clock,
        };
        if samples.len() < HOP * 10 {
            return Ok(none);
        }
        let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
        let t = Instant::now();
        let (frames, mel) = self.mel.run(samples);
        clock.mel = ms(t);
        let t = Instant::now();
        let mel = TensorData::new(mel, [1, 1, frames, BANDS]).convert_dtype(self.dtype);
        let mel = Tensor::from_data(mel, (&self.device, self.dtype));
        let mut pass = self.decoder.start(self.encoder.run(mel));
        clock.encode = ms(t);
        let t = Instant::now();
        let id = |p: &str| self.tokenizer.id(p);
        let language = match language {
            Some(l) if LANGUAGES.contains(&l) => format!("<|{l}|>"),
            Some(l) => bail!("the model doesn't know the language {l}"),
            None => "<|unklang|>".into(),
        };
        let mut prompt = vec![
            id("\u{2581}")?,
            id("<|startofcontext|>")?,
            id("<|startoftranscript|>")?,
            id("<|pnc|>")?,
            id(match mode {
                Mode::Clean => "<|clean|>",
                Mode::Verbatim => "<|verbatim|>",
            })?,
            id(&language)?,
        ];
        prompt.extend(said);
        let end = id("<|endoftext|>")?;
        // Nobody says more than some 8 tokens a second: past that, it loops.
        let most = (samples.len() / crate::RATE * 12 + 24).min(TOKENS - prompt.len().min(TOKENS));
        let ahead = if self.at == Where::Gpu { 8 } else { 1 };
        let mut next = self.decoder.next(&mut pass, &prompt, 1)?;
        'said: loop {
            for id in &next {
                if *id == end || none.ids.len() == most {
                    break 'said;
                }
                none.ids.push(*id);
            }
            let last = none.ids[none.ids.len() - 1];
            let room = TOKENS - prompt.len() - none.ids.len();
            if room == 0 {
                break;
            }
            next = self.decoder.next(&mut pass, &[last], ahead.min(room))?;
        }
        clock.decode = ms(t);
        none.text = self.tokenizer.text(&none.ids);
        none.clock = clock;
        Ok(none)
    }
}
