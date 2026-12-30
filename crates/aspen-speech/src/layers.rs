//! What the encoder and the decoder share.

use anyhow::{anyhow, bail, Result};
use burn::tensor::{activation, f16, DType, Device, Tensor, TensorData};
use rayon::prelude::*;
use safetensors::{tensor::Dtype, SafeTensors};

/// The model file's tensors, on a device.
pub struct Weights<'a> {
    file: SafeTensors<'a>,
    pub device: Device,
    /// What the layers compute in: 16-bit floats where the GPU has them.
    pub dtype: DType,
}

impl<'a> Weights<'a> {
    pub fn new(bytes: &'a [u8], device: Device, dtype: DType) -> Result<Self> {
        let file = SafeTensors::deserialize(bytes)?;
        Ok(Self {
            file,
            device,
            dtype,
        })
    }

    /// The numbers of one tensor, and its shape. The file holds bfloat16.
    pub fn numbers(&self, name: &str) -> Result<(Vec<f32>, Vec<usize>)> {
        let t = self.file.tensor(name).map_err(|e| anyhow!("{name}: {e}"))?;
        let v = match t.dtype() {
            Dtype::BF16 => t
                .data()
                .as_chunks::<2>()
                .0
                .par_iter()
                .with_min_len(1 << 16)
                .map(|b| f32::from_bits(u32::from(u16::from_le_bytes(*b)) << 16))
                .collect(),
            Dtype::F32 => t
                .data()
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect(),
            other => bail!("{name} is stored as {other:?}, which isn't supported"),
        };
        Ok((v, t.shape().to_vec()))
    }

    pub fn put<const D: usize>(&self, v: Vec<f32>, shape: [usize; D]) -> Tensor<D> {
        let data = if self.dtype == DType::F16 {
            // Half of the time to load, on one core.
            let v: Vec<f16> = v
                .par_iter()
                .with_min_len(1 << 16)
                .map(|x| f16::from_f32(*x))
                .collect();
            TensorData::new(v, shape)
        } else {
            TensorData::new(v, shape)
        };
        Tensor::from_data(data, (&self.device, self.dtype))
    }

    pub fn get<const D: usize>(&self, name: &str) -> Result<Tensor<D>> {
        let (v, shape) = self.numbers(name)?;
        let shape: [usize; D] = shape
            .try_into()
            .map_err(|s| anyhow!("{name} has the shape {s:?}, not {D} dimensions"))?;
        Ok(self.put(v, shape))
    }

    /// A stored matrix `[out, in]`, turned to `[in, out]`: the order that a
    /// row times a matrix wants.
    pub fn matrix(&self, name: &str) -> Result<Tensor<2>> {
        let (v, s) = self.numbers(name)?;
        let (o, i) = (s[0], v.len() / s[0]);
        let mut t = vec![0.0; v.len()];
        for r in 0..o {
            for c in 0..i {
                t[c * o + r] = v[r * i + c];
            }
        }
        Ok(self.put(t, [i, o]))
    }
}

pub struct Linear {
    w: Tensor<2>,
    b: Option<Tensor<1>>,
}

impl Linear {
    pub fn load(w: &Weights, name: &str, bias: bool) -> Result<Self> {
        Ok(Self {
            w: w.matrix(&format!("{name}.weight"))?,
            b: if bias {
                Some(w.get(&format!("{name}.bias"))?)
            } else {
                None
            },
        })
    }

    /// `[1, n, in]` to `[1, n, out]`.
    pub fn run(&self, x: Tensor<3>) -> Tensor<3> {
        let y = x.matmul(self.w.clone().unsqueeze());
        match &self.b {
            Some(b) => y + b.clone().unsqueeze(),
            None => y,
        }
    }
}

/// The model's own: 1e-6 for values 1/64 of the usual size.
const EPSILON: f64 = 2.441_406_25e-10;

/// RMSNorm over the last dimension.
pub struct Norm {
    w: Tensor<1>,
}

impl Norm {
    pub fn load(w: &Weights, name: &str) -> Result<Self> {
        Ok(Self {
            w: w.get(&format!("{name}.weight"))?,
        })
    }

    pub fn run<const D: usize>(&self, x: Tensor<D>) -> Tensor<D> {
        // In 32 bits: the epsilon and the squares are out of reach of 16.
        let to = x.dtype();
        let x = x.cast(DType::F32);
        let mean = x.clone().square().mean_dim(D - 1);
        (x * mean.add_scalar(EPSILON).sqrt().recip()).cast(to) * self.w.clone().unsqueeze()
    }
}

/// `down(silu(gate(x)) * up(x))`.
pub struct FeedForward {
    gate: Linear,
    up: Linear,
    down: Linear,
}

impl FeedForward {
    pub fn load(w: &Weights, name: &str, bias: bool) -> Result<Self> {
        let l = |n: &str| Linear::load(w, &format!("{name}.{n}_proj"), bias);
        Ok(Self {
            gate: l("gate")?,
            up: l("up")?,
            down: l("down")?,
        })
    }

    pub fn run(&self, x: Tensor<3>) -> Tensor<3> {
        self.down
            .run(activation::silu(self.gate.run(x.clone())) * self.up.run(x))
    }
}

/// Rotary positions `from..from + n`, each `[1, 1, n, width]`.
pub struct Rope {
    cos: Tensor<4>,
    sin: Tensor<4>,
}

impl Rope {
    pub fn new(from: usize, n: usize, width: usize, device: &Device, dtype: DType) -> Self {
        let half = width / 2;
        let mut cos = vec![0.0f32; n * width];
        let mut sin = cos.clone();
        for p in 0..n {
            for i in 0..half {
                let turn = 10_000f64.powf(-2.0 * i as f64 / width as f64);
                let (s, c) = ((from + p) as f64 * turn).sin_cos();
                for at in [p * width + i, p * width + half + i] {
                    cos[at] = c as f32;
                    sin[at] = s as f32;
                }
            }
        }
        let put = |v| {
            let d = TensorData::new(v, [1, 1, n, width]).convert_dtype(dtype);
            Tensor::from_data(d, (device, dtype))
        };
        Self {
            cos: put(cos),
            sin: put(sin),
        }
    }

    pub fn narrow(&self, from: usize, n: usize) -> Self {
        Self {
            cos: self.cos.clone().narrow(2, from, n),
            sin: self.sin.clone().narrow(2, from, n),
        }
    }

    pub fn turn(&self, x: Tensor<4>) -> Tensor<4> {
        let half = x.dims()[3] / 2;
        let a = x.clone().narrow(3, 0, half);
        let b = x.clone().narrow(3, half, half);
        x * self.cos.clone() + Tensor::cat(vec![b.neg(), a], 3) * self.sin.clone()
    }
}

/// Attention over `[1, heads, n, width]`, with an optional mask to add.
pub fn attend(q: Tensor<4>, k: Tensor<4>, v: Tensor<4>, mask: Option<Tensor<4>>) -> Tensor<4> {
    let scale = 1.0 / (q.dims()[3] as f64).sqrt();
    let mut s = q.matmul(k.swap_dims(2, 3)).mul_scalar(scale);
    if let Some(m) = mask {
        s = s + m;
    }
    activation::softmax(s, 3).matmul(v)
}
