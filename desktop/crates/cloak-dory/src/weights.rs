//! GGUF stores input columns contiguously. Keep the checkpoint in its original
//! precision. The only expansion is one embedding row or a projection result.
use crate::{Cancel, Error, Result, check};
use rayon::prelude::*;
use std::collections::HashMap;

pub(crate) struct Config {
    pub hidden: usize,
    pub ffn: usize,
    pub heads: usize,
    pub kv_heads: usize,
    pub head_dim: usize,
    pub input: usize,
    pub shared: usize,
    pub output: usize,
    pub cond: usize,
    pub max_loops: usize,
    pub rank: usize,
    pub kernel: usize,
    pub key_dim: usize,
    pub key_heads: usize,
    pub value_heads: usize,
    pub value_dim: usize,
    pub steps: usize,
    pub vocab: usize,
    pub pattern: Vec<u8>,
    pub eps: f32,
    pub mixing: bool,
}

pub(crate) struct Tensor {
    pub offset: usize,
    pub shape: Vec<usize>,
    pub bf16: bool,
}

pub(crate) struct Weights {
    pub cfg: Config,
    pub tensors: HashMap<String, Tensor>,
    pub bytes: Vec<u8>,
}

impl Weights {
    fn tensor(&self, name: &str) -> Result<&Tensor> {
        self.tensors
            .get(name)
            .ok_or(Error::Format("missing weight"))
    }

    pub(crate) fn data<'a>(&'a self, t: &Tensor) -> Result<&'a [u8]> {
        let size = t
            .shape
            .iter()
            .try_fold(if t.bf16 { 2usize } else { 4 }, |a, &b| a.checked_mul(b));
        size.and_then(|count| t.offset.checked_add(count))
            .and_then(|end| self.bytes.get(t.offset..end))
            .ok_or(Error::Format("weight bounds"))
    }

    pub fn vector(&self, name: &str) -> Result<Vec<f32>> {
        let t = self.tensor(name)?;
        Ok(unpack(self.data(t)?, t.bf16))
    }

    pub fn row(&self, name: &str, id: usize) -> Result<Vec<f32>> {
        let t = self.tensor(name)?;
        let &[width, count] = t.shape.as_slice() else {
            return Err(Error::Format("embedding shape"));
        };
        if id >= count {
            return Err(Error::Input("Invalid token."));
        }
        let data = self.data(t)?;
        let stride = width * if t.bf16 { 2 } else { 4 };
        Ok(unpack(&data[id * stride..(id + 1) * stride], t.bf16))
    }

    pub fn project(&self, name: &str, x: &[f32], stop: Cancel<'_>) -> Result<Vec<f32>> {
        check(stop)?;
        let t = self.tensor(name)?;
        let &[cols, rows] = t.shape.as_slice() else {
            return Err(Error::Format("matrix shape"));
        };
        if cols == 0 || cols != x.len() {
            return Err(Error::Format("matrix width"));
        }
        let data = self.data(t)?;
        let stride = cols * if t.bf16 { 2 } else { 4 };
        let mut result = vec![0.0; rows];
        let calc = |(index, out): (usize, &mut [f32])| -> Result<()> {
            check(stop)?;
            let src = &data[index * ROWS * stride..];
            for (row, y) in src.chunks_exact(stride).zip(out.iter_mut()) {
                *y = if t.bf16 {
                    dot::<2>(row, x, |b| {
                        f32::from_bits(u32::from(u16::from_le_bytes(b)) << 16)
                    })
                } else {
                    dot::<4>(row, x, f32::from_le_bytes)
                };
            }
            Ok(())
        };
        const ROWS: usize = 32;
        if data.len() >= 512 * 1024 {
            result.par_chunks_mut(ROWS).enumerate().try_for_each(calc)?;
        } else {
            result.chunks_mut(ROWS).enumerate().try_for_each(calc)?;
        }
        Ok(result)
    }

    pub fn linear(&self, stem: &str, x: &[f32], stop: Cancel<'_>) -> Result<Vec<f32>> {
        let mut out = self.project(&format!("{stem}.weight"), x, stop)?;
        let bias = self.vector(&format!("{stem}.bias"))?;
        if bias.len() != out.len() {
            return Err(Error::Format("projection bias"));
        }
        for (y, b) in out.iter_mut().zip(bias) {
            *y += b;
        }
        Ok(out)
    }
}

fn unpack(row: &[u8], bf16: bool) -> Vec<f32> {
    if bf16 {
        row.as_chunks::<2>()
            .0
            .iter()
            .map(|&b| f32::from_bits(u32::from(u16::from_le_bytes(b)) << 16))
            .collect()
    } else {
        row.as_chunks::<4>()
            .0
            .iter()
            .map(|&b| f32::from_le_bytes(b))
            .collect()
    }
}

/// Independent accumulators let LLVM emit portable vector instructions without
/// changing the reduction order with CPU count or the parallel row partition.
#[inline]
fn dot<const SIZE: usize>(row: &[u8], x: &[f32], read: impl Fn([u8; SIZE]) -> f32) -> f32 {
    const LANES: usize = 16;
    let (x, tail) = x.as_chunks::<LANES>();
    let (weights, last) = row.as_chunks::<SIZE>().0.as_chunks::<LANES>();
    let mut sum = [0.0f32; LANES];
    for (w, a) in weights.iter().zip(x) {
        for i in 0..LANES {
            sum[i] += read(w[i]) * a[i];
        }
    }
    let mut result = sum.into_iter().sum::<f32>();
    for (&w, &a) in last.iter().zip(tail) {
        result += read(w) * a;
    }
    result
}
