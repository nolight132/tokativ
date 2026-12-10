//! Converts mono audio at the device rate to the 16 kHz the VAD and the engines take.

use anyhow::{Context as _, Result};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler as _, WindowFunction};

use crate::RATE;

const CHUNK: usize = 1024;

/// A streaming resampler. Input arrives in buffers of any length and output comes out in
/// whatever lengths the FFT blocks give, with a delay of about one block.
pub(crate) struct Resampler {
    inner: Option<Fft<f32>>,
    pending: Vec<f32>,
}

impl Resampler {
    pub fn new(from: u32) -> Result<Self> {
        let inner = match from == RATE {
            true => None,
            false => Some(
                Fft::new_custom(
                    from as usize,
                    RATE as usize,
                    CHUNK,
                    2,
                    1,
                    WindowFunction::BlackmanHarris2,
                    FixedSync::Input,
                )
                .context("building the resampler")?,
            ),
        };
        Ok(Self {
            inner,
            pending: Vec::new(),
        })
    }

    /// Feeds `input` and appends any finished output to `output`.
    pub fn push(&mut self, input: &[f32], output: &mut Vec<f32>) {
        let Some(inner) = &mut self.inner else {
            output.extend_from_slice(input);
            return;
        };
        self.pending.extend_from_slice(input);
        let mut start = 0;
        loop {
            let needed = inner.input_frames_next();
            if self.pending.len() - start < needed {
                break;
            }
            process(inner, &self.pending[start..start + needed], output);
            start += needed;
        }
        self.pending.drain(..start);
    }

    /// Pushes out whatever is still buffered, padding the last block with silence.
    pub fn finish(&mut self, output: &mut Vec<f32>) {
        let Some(inner) = &mut self.inner else {
            return;
        };
        let mut last = std::mem::take(&mut self.pending);
        last.resize(inner.input_frames_next(), 0.0);
        process(inner, &last, output);
    }
}

/// Resamples one block of exactly the length the resampler asks for and appends the result.
fn process(inner: &mut Fft<f32>, block: &[f32], output: &mut Vec<f32>) {
    let start = output.len();
    let frames = inner.output_frames_next();
    output.resize(start + frames, 0.0);
    let input = InterleavedSlice::new(block, 1, block.len()).expect("mono input is whole frames");
    let mut out = InterleavedSlice::new_mut(&mut output[start..], 1, frames).expect("sized to fit");
    match inner.process_into_buffer(&input, &mut out, None) {
        Ok((_, written)) => output.truncate(start + written),
        Err(error) => {
            log::warn!("resample: {error}");
            output.truncate(start);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn length_follows_the_ratio() {
        let mut resampler = Resampler::new(48_000).unwrap();
        let mut output = Vec::new();
        for _ in 0..100 {
            resampler.push(&[0.25; 480], &mut output);
        }
        resampler.finish(&mut output);
        let expected = 48_000 / 3;
        assert!(output.len().abs_diff(expected) <= CHUNK, "{}", output.len());
    }
}
