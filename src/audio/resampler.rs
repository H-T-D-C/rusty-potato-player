use super::decoder::{Result, Source};
use crate::playback::LoopRange;
use audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Async, FixedAsync, Resampler, SincInterpolationParameters, SincInterpolationType};

const BLOCK: usize = 1024;

// Fold at B before resampling so even the sinc filter never sees audio past B.
struct LoopInput {
    range: LoopRange,
    cursor: u64,
    // A short loop can wrap many times per output block. Save at most 64 KiB.
    cycle: Vec<f32>,
}

pub struct Converter {
    filter: Option<Async<f32>>,
    pending: Vec<f32>,
    output: Vec<f32>,
    ratio: f64,
    input_frames: u64,
    emitted: u64,
    delay: usize,
    ended: bool,
    repeat: Option<LoopInput>,
}

impl Converter {
    pub fn new(input: u32, output: u32, speed: f64) -> Result<Self> {
        let ratio = output as f64 / (input as f64 * speed);
        let filter = if ratio == 1.0 {
            None
        } else {
            let params = SincInterpolationParameters {
                sinc_len: 256,
                oversampling_factor: 128,
                interpolation: SincInterpolationType::Linear,
                ..Default::default()
            };
            Some(Async::new_sinc(
                ratio,
                1.0,
                &params,
                BLOCK,
                2,
                FixedAsync::Input,
            )?)
        };
        let delay = filter.as_ref().map_or(0, Resampler::output_delay);
        let capacity = filter.as_ref().map_or(BLOCK, Resampler::output_frames_max);
        Ok(Self {
            filter,
            pending: Vec::new(),
            output: vec![0.; capacity * 2],
            ratio,
            input_frames: 0,
            emitted: 0,
            delay,
            ended: false,
            repeat: None,
        })
    }

    pub fn set_loop(&mut self, range: LoopRange, cursor: u64) {
        self.repeat = Some(LoopInput {
            range,
            cursor,
            cycle: Vec::new(),
        });
    }

    fn fill(&mut self, source: &mut Source) -> Result<()> {
        let channels = source.info.channels;
        if let Some(input) = &mut self.repeat
            && input.cursor == input.range.end
        {
            if !input.cycle.is_empty() {
                self.pending.extend_from_slice(&input.cycle);
                self.input_frames += (input.cycle.len() / 2) as u64;
                return Ok(());
            }
            source.seek(input.range.start)?;
            input.cursor = input.range.start;
        }
        let Some(mut samples) = source.next()? else {
            if let Some(input) = &mut self.repeat {
                // Some MP3/Ogg streams decode slightly fewer frames than the container header reports.
                if input.cursor > input.range.start {
                    input.range.end = input.cursor;
                    if !input.cycle.is_empty() {
                        self.pending.extend_from_slice(&input.cycle);
                        self.input_frames += (input.cycle.len() / 2) as u64;
                        return Ok(());
                    }
                    source.seek(input.range.start)?;
                    input.cursor = input.range.start;
                    return Ok(());
                }
                return Err("err.audio_loop_eof".into());
            }
            self.ended = true;
            return Ok(());
        };
        if let Some(input) = &self.repeat {
            let n = (samples.len() / channels).min((input.range.end - input.cursor) as usize);
            samples = &samples[..n * channels];
        }
        let offset = self.pending.len();
        if channels == 1 {
            self.pending.extend(samples.iter().flat_map(|&x| [x, x]));
        } else {
            self.pending.extend_from_slice(samples);
        }
        let frames = (samples.len() / channels) as u64;
        if let Some(input) = &mut self.repeat {
            if input.range.end - input.range.start <= 8192
                && (input.cursor == input.range.start || !input.cycle.is_empty())
            {
                input.cycle.extend_from_slice(&self.pending[offset..]);
            }
            input.cursor += frames;
        }
        self.input_frames += frames;
        Ok(())
    }

    pub fn next(&mut self, source: &mut Source) -> Result<&[f32]> {
        loop {
            while !self.ended && self.pending.len() < BLOCK * 2 {
                self.fill(source)?;
            }
            // Flush the Sinc delay, but never play the zero padding of the last block.
            let total = (self.input_frames as f64 * self.ratio).round() as u64;
            if self.ended && self.emitted >= total {
                return Ok(&[]);
            }
            if self.pending.len() < 2 * BLOCK {
                self.pending.resize(2 * BLOCK, 0.);
            }
            let count = if let Some(filter) = &mut self.filter {
                let src = InterleavedSlice::new(&self.pending[..BLOCK * 2], 2, BLOCK)?;
                let capacity = self.output.len() / 2;
                let mut dst = InterleavedSlice::new_mut(&mut self.output, 2, capacity)?;
                filter.process_into_buffer(&src, &mut dst, None)?.1
            } else {
                self.output.copy_from_slice(&self.pending[..BLOCK * 2]);
                BLOCK
            };
            self.pending.drain(..BLOCK * 2);
            let start = count.min(self.delay);
            self.delay -= start;
            let n = (count - start).min(total.saturating_sub(self.emitted) as usize);
            if n > 0 {
                self.emitted += n as u64;
                return Ok(&self.output[2 * start..2 * (start + n)]);
            }
        }
    }
}
