//! States to text, one token at a time.

use anyhow::{ensure, Result};
use burn::tensor::{DType, Device, Int, Tensor, TensorData};

use crate::layers::{attend, FeedForward, Linear, Norm, Rope, Weights};

const WIDTH: usize = 1024;
const HEADS: usize = 8;
const HEAD: usize = 128;
const LAYERS: usize = 4;
/// Tokens in one pass, the prompt and what was said before included.
pub const TOKENS: usize = 512;

struct Attention {
    q: Linear,
    k: Linear,
    v: Linear,
    out: Linear,
    q_norm: Norm,
    k_norm: Norm,
    /// Heads of keys and values: fewer than of queries in self-attention.
    shared: usize,
}

impl Attention {
    fn load(w: &Weights, name: &str, shared: usize) -> Result<Self> {
        let l = |n: &str| Linear::load(w, &format!("{name}.{n}_proj"), false);
        Ok(Self {
            q: l("q")?,
            k: l("k")?,
            v: l("v")?,
            out: l("o")?,
            q_norm: Norm::load(w, &format!("{name}.q_norm"))?,
            k_norm: Norm::load(w, &format!("{name}.k_norm"))?,
            shared,
        })
    }

    fn queries(&self, x: Tensor<3>) -> Tensor<4> {
        let n = x.dims()[1];
        let q = self.q.run(x).reshape([1, n, HEADS, HEAD]).swap_dims(1, 2);
        self.q_norm.run(q)
    }

    fn keys(&self, x: Tensor<3>) -> (Tensor<4>, Tensor<4>) {
        let n = x.dims()[1];
        let split = |x: Tensor<3>| x.reshape([1, n, self.shared, HEAD]).swap_dims(1, 2);
        let k = self.k_norm.run(split(self.k.run(x.clone())));
        (k, split(self.v.run(x)))
    }

    /// Queries that share a head of keys ask it together.
    fn run(&self, q: Tensor<4>, k: Tensor<4>, v: Tensor<4>, mask: Option<Tensor<4>>) -> Tensor<3> {
        let n = q.dims()[2];
        let q = q.reshape([1, self.shared, HEADS / self.shared * n, HEAD]);
        let y = attend(q, k, v, mask).reshape([1, HEADS, n, HEAD]);
        self.out.run(y.swap_dims(1, 2).reshape([1, n, WIDTH]))
    }
}

struct Layer {
    own: (Norm, Attention),
    heard: (Norm, Attention),
    ff: (Norm, FeedForward),
}

pub struct Decoder {
    words: Tensor<2>,
    /// The same table as `[WIDTH, words]`: the scores of the next token.
    scores: Tensor<2>,
    bridge: Linear,
    layers: Vec<Layer>,
    norm: Norm,
    rope: Rope,
    device: Device,
    dtype: DType,
}

/// One pass over one piece of sound.
pub struct Pass {
    heard: Vec<(Tensor<4>, Tensor<4>)>,
    own: Vec<(Tensor<4>, Tensor<4>)>,
    n: usize,
}

impl Decoder {
    pub fn load(w: &Weights) -> Result<Self> {
        let p = "transf_decoder._decoder";
        let layer = |i: usize| -> Result<Layer> {
            let p = format!("{p}.layers.{i}");
            let norm = |n: &str| Norm::load(w, &format!("{p}.{n}_norm"));
            Ok(Layer {
                own: (
                    norm("self")?,
                    Attention::load(w, &format!("{p}.self_attention"), HEADS / 2)?,
                ),
                heard: (
                    norm("cross")?,
                    Attention::load(w, &format!("{p}.cross_attention"), HEADS)?,
                ),
                ff: (
                    norm("ffn")?,
                    FeedForward::load(w, &format!("{p}.ffn"), false)?,
                ),
            })
        };
        let table = format!("{p}.embedding.token_embedding.weight");
        Ok(Self {
            words: w.get(&table)?,
            scores: w.matrix(&table)?,
            bridge: Linear::load(w, &format!("{p}.encoder_bridge"), false)?,
            layers: (0..LAYERS).map(layer).collect::<Result<_>>()?,
            norm: Norm::load(w, &format!("{p}.final_norm"))?,
            rope: Rope::new(0, TOKENS, HEAD, &w.device, w.dtype),
            device: w.device.clone(),
            dtype: w.dtype,
        })
    }

    pub fn start(&self, states: Tensor<3>) -> Pass {
        let states = self.bridge.run(states);
        let room = || {
            Tensor::zeros(
                [1, HEADS / 2, TOKENS, HEAD],
                (&self.device, self.dtype),
            )
        };
        Pass {
            heard: self
                .layers
                .iter()
                .map(|l| l.heard.1.keys(states.clone()))
                .collect(),
            own: self.layers.iter().map(|_| (room(), room())).collect(),
            n: 0,
        }
    }

    /// Read `ids`, and say the `count` tokens that come next. They stay on
    /// the device until the last is known: reading one back takes longer
    /// than computing it on a GPU.
    pub fn next(&self, pass: &mut Pass, ids: &[u32], count: usize) -> Result<Vec<u32>> {
        let ids: Vec<i32> = ids.iter().map(|i| *i as i32).collect();
        let n = ids.len();
        ensure!(pass.n + n + count <= TOKENS + 1, "more than {TOKENS} tokens in one pass");
        let mut ids = Tensor::<1, Int>::from_data(TensorData::new(ids, [n]), &self.device);
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            ids = self.step(pass, ids);
            out.push(ids.clone());
        }
        let out = Tensor::cat(out, 0).into_data();
        Ok(out.iter::<i64>().map(|i| i as u32).collect())
    }

    fn step(&self, pass: &mut Pass, ids: Tensor<1, Int>) -> Tensor<1, Int> {
        let (from, n) = (pass.n, ids.dims()[0]);
        let all = from + n;
        let mut x = self.words.clone().select(0, ids).unsqueeze::<3>();
        let rope = self.rope.narrow(from, n);
        // Each token sees those before it, for both queries of a shared head.
        let mask = (n > 1).then(|| {
            let row = |i: usize| (0..all).map(move |j| if j > from + i { -1e4 } else { 0.0 });
            let m: Vec<f32> = (0..2).flat_map(|_| (0..n).flat_map(row)).collect();
            let m = TensorData::new(m, [1, 1, 2 * n, all]).convert_dtype(self.dtype);
            Tensor::<4>::from_data(m, (&self.device, self.dtype))
        });
        for (i, l) in self.layers.iter().enumerate() {
            let y = l.own.0.run(x.clone());
            let q = rope.turn(l.own.1.queries(y.clone()));
            let (k, v) = l.own.1.keys(y);
            let at = [0..1, 0..HEADS / 2, from..all, 0..HEAD];
            let own = &mut pass.own[i];
            own.0 = own.0.clone().slice_assign(at.clone(), rope.turn(k));
            own.1 = own.1.clone().slice_assign(at, v);
            let (k, v) = (own.0.clone(), own.1.clone());
            let y = l
                .own
                .1
                .run(q, k.narrow(2, 0, all), v.narrow(2, 0, all), mask.clone());
            x = x + y;
            let q = l.heard.1.queries(l.heard.0.run(x.clone()));
            let (k, v) = pass.heard[i].clone();
            x = x + l.heard.1.run(q, k, v, None);
            x = x.clone() + l.ff.1.run(l.ff.0.run(x));
        }
        pass.n = all;
        let last = self.norm.run(x.narrow(1, n - 1, 1));
        last.matmul(self.scores.clone().unsqueeze())
            .argmax(2)
            .reshape([1])
    }
}
