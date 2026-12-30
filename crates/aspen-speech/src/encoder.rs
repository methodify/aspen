//! Sound to states, one for each 80 ms: three halvings of the spectrogram,
//! then a FastConformer with rotary positions.

use anyhow::Result;
use burn::tensor::ops::ConvOptions;
use burn::tensor::{activation, module, Tensor};

use crate::layers::{attend, FeedForward, Linear, Norm, Rope, Weights};

pub const WIDTH: usize = 768;
const HEADS: usize = 8;
const LAYERS: usize = 24;
const KERNEL: usize = 9;

struct Conv {
    w: Tensor<4>,
    b: Tensor<1>,
    options: ConvOptions<2>,
}

impl Conv {
    fn load(w: &Weights, at: usize, deep: bool) -> Result<Self> {
        let name = format!("encoder.pre_encode.conv.{at}");
        let kernel: Tensor<4> = w.get(&format!("{name}.weight"))?;
        let point = kernel.dims()[3] == 1;
        let (stride, pad) = if point { (1, 0) } else { (2, 1) };
        Ok(Self {
            options: ConvOptions::new(
                [stride; 2],
                [pad; 2],
                [1; 2],
                if deep { kernel.dims()[0] } else { 1 },
            ),
            w: kernel,
            b: w.get(&format!("{name}.bias"))?,
        })
    }

    fn run(&self, x: Tensor<4>) -> Tensor<4> {
        module::conv2d(
            x,
            self.w.clone(),
            Some(self.b.clone()),
            self.options.clone(),
        )
    }
}

/// Pointwise, gate, depthwise over 9 states, pointwise.
struct ConvBlock {
    into: Linear,
    /// `[WIDTH, 1, KERNEL]`, with the batch norm worked in.
    deep: Tensor<3>,
    deep_b: Tensor<1>,
    out: Linear,
}

impl ConvBlock {
    fn load(w: &Weights, name: &str) -> Result<Self> {
        let n = |s: &str| Ok::<_, anyhow::Error>(w.numbers(&format!("{name}.{s}"))?.0);
        // Batch norm, once trained, is a scale and a shift for each channel.
        let (scale, var) = (n("batch_norm.weight")?, n("batch_norm.running_var")?);
        let (shift, mean) = (n("batch_norm.bias")?, n("batch_norm.running_mean")?);
        let mut deep = n("depthwise_conv.weight")?;
        let mut bias = n("depthwise_conv.bias")?;
        for c in 0..WIDTH {
            let s = scale[c] / (var[c] + 1e-5).sqrt();
            deep[c * KERNEL..(c + 1) * KERNEL]
                .iter_mut()
                .for_each(|v| *v *= s);
            bias[c] = bias[c] * s + shift[c] - mean[c] * s;
        }
        Ok(Self {
            into: Linear::load(w, &format!("{name}.pointwise_conv1"), true)?,
            deep: w.put(deep, [WIDTH, 1, KERNEL]),
            deep_b: w.put(bias, [WIDTH]),
            out: Linear::load(w, &format!("{name}.pointwise_conv2"), true)?,
        })
    }

    fn run(&self, x: Tensor<3>) -> Tensor<3> {
        let x = self.into.run(x);
        let gate = activation::sigmoid(x.clone().narrow(2, WIDTH, WIDTH));
        let x = (x.narrow(2, 0, WIDTH) * gate).swap_dims(1, 2);
        let o = ConvOptions::new([1], [KERNEL / 2], [1], WIDTH);
        let x = module::conv1d(x, self.deep.clone(), Some(self.deep_b.clone()), o);
        self.out.run(activation::silu(x.swap_dims(1, 2)))
    }
}

struct Attention {
    q: Linear,
    k: Linear,
    v: Linear,
    out: Linear,
    q_norm: Norm,
    k_norm: Norm,
}

impl Attention {
    fn load(w: &Weights, name: &str) -> Result<Self> {
        let l = |n: &str, b| Linear::load(w, &format!("{name}.linear_{n}"), b);
        Ok(Self {
            q: l("q", false)?,
            k: l("k", false)?,
            v: l("v", false)?,
            out: l("out", true)?,
            q_norm: Norm::load(w, &format!("{name}.q_norm"))?,
            k_norm: Norm::load(w, &format!("{name}.k_norm"))?,
        })
    }

    fn run(&self, x: Tensor<3>, rope: &Rope) -> Tensor<3> {
        let n = x.dims()[1];
        let split = |x: Tensor<3>| x.reshape([1, n, HEADS, WIDTH / HEADS]).swap_dims(1, 2);
        let q = rope.turn(self.q_norm.run(split(self.q.run(x.clone()))));
        let k = rope.turn(self.k_norm.run(split(self.k.run(x.clone()))));
        let v = split(self.v.run(x));
        let y = attend(q, k, v, None);
        self.out.run(y.swap_dims(1, 2).reshape([1, n, WIDTH]))
    }
}

struct Layer {
    ff1: (Norm, FeedForward),
    attention: (Norm, Attention),
    conv: (Norm, ConvBlock),
    ff2: (Norm, FeedForward),
}

pub struct Encoder {
    first: Vec<(Conv, bool)>,
    into: Linear,
    layers: Vec<Layer>,
    norm: Norm,
}

impl Encoder {
    pub fn load(w: &Weights) -> Result<Self> {
        // (where in the file, depthwise, an activation follows)
        let first = [
            (0, false, true),
            (2, true, false),
            (3, false, true),
            (5, true, false),
            (6, false, true),
        ];
        let layer = |i: usize| -> Result<Layer> {
            let p = format!("encoder.layers.{i}");
            let norm = |n: &str| Norm::load(w, &format!("{p}.norm_{n}"));
            let ff = |n: &str| FeedForward::load(w, &format!("{p}.{n}"), true);
            Ok(Layer {
                ff1: (norm("feed_forward1")?, ff("feed_forward1")?),
                attention: (
                    norm("self_att")?,
                    Attention::load(w, &format!("{p}.self_attn"))?,
                ),
                conv: (norm("conv")?, ConvBlock::load(w, &format!("{p}.conv"))?),
                ff2: (norm("feed_forward2")?, ff("feed_forward2")?),
            })
        };
        Ok(Self {
            first: first
                .into_iter()
                .map(|(at, deep, act)| Ok((Conv::load(w, at, deep)?, act)))
                .collect::<Result<_>>()?,
            into: Linear::load(w, "encoder.pre_encode.out", true)?,
            layers: (0..LAYERS).map(layer).collect::<Result<_>>()?,
            norm: Norm::load(w, "encoder.final_norm")?,
        })
    }

    /// A spectrogram `[1, 1, frames, bins]` to states `[1, n, WIDTH]`.
    pub fn run(&self, mel: Tensor<4>) -> Tensor<3> {
        let mut x = mel;
        for (conv, act) in &self.first {
            x = conv.run(x);
            if *act {
                x = activation::silu(x);
            }
        }
        let [_, c, n, f] = x.dims();
        let mut x = self.into.run(x.swap_dims(1, 2).reshape([1, n, c * f]));
        let rope = Rope::new(0, n, WIDTH / HEADS, &x.device(), x.dtype());
        for l in &self.layers {
            x = x.clone() + l.ff1.1.run(l.ff1.0.run(x)).mul_scalar(0.5);
            x = x.clone() + l.attention.1.run(l.attention.0.run(x), &rope);
            x = x.clone() + l.conv.1.run(l.conv.0.run(x));
            x = x.clone() + l.ff2.1.run(l.ff2.0.run(x)).mul_scalar(0.5);
        }
        self.norm.run(x)
    }
}
