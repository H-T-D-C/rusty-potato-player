use crate::audio::decoder::{Result, Source};
use slint::{Rgb8Pixel, SharedPixelBuffer};
use std::{
    path::Path,
    sync::mpsc::{Receiver, TryRecvError},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub start: f64,
    pub span: f64,
    pub width: usize,
}

impl Default for View {
    fn default() -> Self {
        Self {
            start: 0.,
            span: 1.,
            width: 800,
        }
    }
}

impl View {
    fn min_span(seconds: f64) -> f64 {
        if seconds.is_finite() && seconds > 0. {
            (1. / seconds).min(1.)
        } else {
            1.
        }
    }

    pub fn zoom(&mut self, factor: f64, seconds: f64) {
        let span = (self.span * factor).clamp(Self::min_span(seconds), 1.);
        self.start = (self.start + (self.span - span) * 0.5).clamp(0., 1. - span);
        self.span = span;
    }

    pub fn pan_from(&mut self, anchor_start: f64, anchor_span: f64, delta: f64) {
        let span = anchor_span.clamp(0., 1.);
        self.span = span;
        self.start = (anchor_start + delta).clamp(0., (1. - span).max(0.));
    }

    pub fn resize_left_from(
        &mut self,
        anchor_start: f64,
        anchor_span: f64,
        delta: f64,
        seconds: f64,
    ) {
        let min_span = Self::min_span(seconds);
        let end = (anchor_start + anchor_span).clamp(min_span, 1.);
        let start = (anchor_start + delta).clamp(0., (end - min_span).max(0.));
        self.start = start;
        self.span = (end - start).clamp(min_span, 1. - start);
    }

    pub fn resize_right_from(
        &mut self,
        anchor_start: f64,
        anchor_span: f64,
        delta: f64,
        seconds: f64,
    ) {
        let min_span = Self::min_span(seconds);
        let start = anchor_start.clamp(0., (1. - min_span).max(0.));
        let end = (anchor_start + anchor_span + delta).clamp((start + min_span).min(1.), 1.);
        self.start = start;
        self.span = (end - start).clamp(min_span, 1. - start);
    }

    pub fn follow(&mut self, position: f64) {
        if position < self.start || position >= self.start + self.span {
            let pages = ((position - self.start) / self.span).floor();
            self.start = (self.start + pages * self.span).clamp(0., 1. - self.span);
        }
    }
}

type Pixels = SharedPixelBuffer<Rgb8Pixel>;
pub struct Images {
    pub view: View,
    pub main: Pixels,
    pub mini: Option<Pixels>,
    pub complete: bool,
    pub kbps: Option<u32>,
    pub percent: u64,
}

fn render(
    bars: &[(f32, f32)],
    height: usize,
    bg: Rgb8Pixel,
    fg: Rgb8Pixel,
    signed: bool,
) -> Pixels {
    let mut pixels = Pixels::new(bars.len() as u32, height as u32);
    let data = pixels.make_mut_slice();
    data.fill(bg);
    let center = (height / 2) as f32;
    let step = if signed { 1 } else { 3 };
    for (index, group) in bars.chunks(step).enumerate() {
        let x = index * step;
        let (lo, hi) = group.iter().fold((1f32, -1f32), |(low, high), &(a, b)| {
            (low.min(a), high.max(b))
        });
        if lo > hi {
            continue;
        }
        let top = (center - hi * center).round() as usize;
        let bottom = (center - lo * center).round() as usize;
        for y in top.min(height - 1)..bottom.max(top + 1).min(height) {
            let start = y * bars.len() + x;
            data[start..start + group.len().min(2)].fill(fg);
        }
    }
    pixels
}

// Stable source-frame boundaries across decoder packets, zoom levels and resizes.
struct Overview {
    peaks: Vec<u8>,
    frames_per_peak: u64,
    frames: u64,
    total: u64,
}

impl Overview {
    fn new(total: u64) -> Self {
        let frames_per_peak = total.div_ceil(65_536).next_power_of_two();
        Self {
            peaks: vec![0; total.div_ceil(frames_per_peak) as usize],
            frames_per_peak,
            frames: 0,
            total,
        }
    }

    fn push(&mut self, mut samples: &[f32], channels: usize) {
        while !samples.is_empty() && self.frames < self.total {
            let index = (self.frames / self.frames_per_peak) as usize;
            let remaining = self.frames_per_peak - self.frames % self.frames_per_peak;
            let n = remaining
                .min(self.total - self.frames)
                .min((samples.len() / channels) as u64);
            if n == 0 {
                break;
            }
            let (chunk, tail) = samples.split_at(n as usize * channels);
            // Quantize once per group. A short packet can end in the middle of a peak.
            let peak = chunk
                .iter()
                .fold(0f32, |acc, &sample| acc.max(sample.abs()));
            self.peaks[index] = self.peaks[index].max((peak * 255.).round() as u8);
            self.frames += n;
            samples = tail;
        }
    }

    fn bars(&self, view: View) -> Vec<(f32, f32)> {
        let scale = self.total as f64 / self.frames_per_peak as f64;
        let col = |i: usize| (view.start + view.span * i as f64 / view.width as f64) * scale;
        let filled = self.frames.div_ceil(self.frames_per_peak) as usize;
        (0..view.width)
            .map(|i| {
                let from = (col(i) as usize).min(self.peaks.len() - 1);
                if from >= filled {
                    return (1., -1.);
                }
                let to = (col(i + 1).ceil() as usize).clamp(from + 1, filled);
                let v = *self.peaks[from..to].iter().max().unwrap() as f32 / 255.;
                (-v, v)
            })
            .collect()
    }
}

fn detail(
    source: &mut Source,
    view: View,
    rx: &Receiver<View>,
    next: &mut Option<View>,
) -> Result<Option<Vec<(f32, f32)>>> {
    let info = source.info;
    let start = (view.start * info.frames as f64).round() as u64;
    let length = (view.span * info.frames as f64).round().max(1.) as u64;
    let signed = length <= info.rate as u64;
    let mut bars = vec![(1f32, -1f32); view.width];
    source.seek(start)?;
    let mut n = 0;
    while n < length {
        match rx.try_recv() {
            Ok(new) => {
                *next = Some(new);
                return Ok(None);
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => return Ok(None),
        }
        let Some(pcm) = source.next()? else { break };
        for frame in pcm.chunks_exact(info.channels) {
            if n >= length {
                break;
            }
            let x = (n * view.width as u64 / length) as usize;
            for sample in frame {
                let v = sample.clamp(-1., 1.);
                let bar = &mut bars[x];
                bar.0 = bar.0.min(v);
                bar.1 = bar.1.max(v);
            }
            n += 1;
        }
    }
    for bar in &mut bars {
        if bar.0 > bar.1 {
            *bar = (0., 0.);
        }
        if !signed {
            let v = bar.0.abs().max(bar.1.abs());
            *bar = (-v, v);
        }
    }
    Ok(Some(bars))
}

pub fn analyze(path: &Path, rx: Receiver<View>, send: impl Fn(Images)) -> Result<()> {
    let Ok(mut view) = rx.recv() else {
        return Ok(());
    };
    let mut source = Source::open(path, None)?;
    let info = source.info;
    let mut overview = Overview::new(info.frames);
    let mut interval = Duration::from_millis(24);
    let mut last = Instant::now();
    let mut last_width = 0;
    let mut complete = false;
    let mut kbps = None;
    loop {
        if !complete {
            if let Some(pcm) = source.next()? {
                overview.push(pcm, info.channels);
            } else {
                kbps = source.average_kbps();
                complete = true;
            }
        }
        loop {
            match rx.try_recv() {
                Ok(new) => view = new,
                Err(TryRecvError::Disconnected) => return Ok(()),
                Err(TryRecvError::Empty) => break,
            }
        }
        if !complete && last.elapsed() < interval {
            continue;
        }
        interval = Duration::from_millis(100);
        let mini = if !complete || last_width != view.width {
            Some(render(
                &overview.bars(View {
                    width: view.width,
                    ..Default::default()
                }),
                16,
                Rgb8Pixel::new(60, 60, 60),
                Rgb8Pixel::new(130, 136, 145),
                false,
            ))
        } else {
            None
        };
        if complete {
            last_width = view.width;
        }
        let bars = if complete
            && (view.span * (info.frames as f64 / overview.frames_per_peak as f64)
                < view.width as f64
                || view.span * info.frames as f64 <= info.rate as f64)
        {
            let mut next = None;
            match detail(&mut source, view, &rx, &mut next)? {
                Some(bars) => bars,
                None => {
                    let Some(new) = next else { return Ok(()) };
                    view = new;
                    last_width = 0;
                    continue;
                }
            }
        } else {
            overview.bars(view)
        };
        let main = render(
            &bars,
            56,
            Rgb8Pixel::new(37, 37, 37),
            Rgb8Pixel::new(120, 180, 255),
            complete && (view.span * info.frames as f64).round() <= info.rate as f64,
        );
        send(Images {
            view,
            main,
            mini,
            complete,
            kbps,
            percent: (overview.frames.saturating_mul(100) / info.frames).min(99),
        });
        last = Instant::now();
        if complete {
            let Ok(new) = rx.recv() else { return Ok(()) };
            view = new;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_packets_preserve_both_channels_and_the_last_peak() {
        let mut overview = Overview::new(131_073);
        assert_eq!(overview.frames_per_peak, 4);
        overview.push(&[0.25, -0.8, 0.7, 0.1], 2);
        assert_eq!(overview.bars(View::default())[799], (1., -1.));
        overview.push(&[0., 0., 0., 0., 0.5, -0.5], 2);
        assert_eq!(&overview.peaks[..2], &[204, 128]);
        overview.push(&vec![0.; 2 * (131_072 - 5)], 2);
        overview.push(&[0., -1.], 2);
        assert_eq!(overview.bars(View::default())[799], (-1., 1.));
        assert_eq!(overview.peaks.len(), 32_769);
    }

    #[test]
    fn pages_follow_right_edge_and_end_at_track_end() {
        let mut view = View {
            span: 0.2,
            ..Default::default()
        };
        view.follow(0.199);
        assert_eq!(view.start, 0.);
        view.follow(0.2);
        assert_eq!(view.start, 0.2);
        view.zoom(0.5, 100.);
        assert!((view.start - 0.25).abs() < 1e-8);
        view.follow(0.);
        assert_eq!(view.start, 0.);
        view.span = 20. / 95.;
        view.follow(80. / 95.);
        assert!((view.start * 95. - 75.).abs() < 1e-8);
    }

    #[test]
    fn minimap_handles_respect_track_bounds_and_min_span() {
        let mut view = View::default();

        // Left handle keeps the right edge fixed at 40s (0.4).
        view.resize_left_from(0.2, 0.2, -0.5, 100.);
        assert!((view.start - 0.0).abs() < 1e-8);
        assert!((view.span - 0.4).abs() < 1e-8);

        view.resize_left_from(0.2, 0.2, 0.5, 100.);
        assert!((view.start - 0.39).abs() < 1e-8);
        assert!((view.span - 0.01).abs() < 1e-8);

        // Right handle keeps the left edge fixed at 20s (0.2).
        view.resize_right_from(0.2, 0.2, 0.9, 100.);
        assert!((view.start - 0.2).abs() < 1e-8);
        assert!((view.span - 0.8).abs() < 1e-8);

        view.resize_right_from(0.2, 0.2, -0.5, 100.);
        assert!((view.start - 0.2).abs() < 1e-8);
        assert!((view.span - 0.01).abs() < 1e-8);

        // Short tracks (< 1s) stay at full track span.
        view.resize_left_from(0., 1., 0.5, 0.5);
        assert!((view.start - 0.0).abs() < 1e-8);
        assert!((view.span - 1.0).abs() < 1e-8);
    }

    #[test]
    fn minimap_pan_preserves_span_and_clamps_to_track() {
        let mut view = View::default();

        view.pan_from(0.2, 0.2, 0.3);
        assert!((view.start - 0.5).abs() < 1e-8);
        assert!((view.span - 0.2).abs() < 1e-8);

        view.pan_from(0.2, 0.2, 0.9);
        assert!((view.start - 0.8).abs() < 1e-8);
        assert!((view.span - 0.2).abs() < 1e-8);

        view.pan_from(0.2, 0.2, -0.5);
        assert!((view.start - 0.0).abs() < 1e-8);
        assert!((view.span - 0.2).abs() < 1e-8);
    }
}
