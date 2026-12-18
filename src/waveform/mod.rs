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
    pub fn zoom(&mut self, factor: f64, seconds: f64) {
        let span = (self.span * factor).clamp((1. / seconds).min(1.), 1.);
        self.start = (self.start + (self.span - span) * 0.5).clamp(0., 1. - span);
        self.span = span;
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
        let top = (center - hi * center).round() as usize;
        let bottom = (center - lo * center).round() as usize;
        for y in top.min(height - 1)..bottom.max(top + 1).min(height) {
            let start = y * bars.len() + x;
            data[start..start + group.len().min(2)].fill(fg);
        }
    }
    pixels
}

fn overview(peaks: &[u8], view: View) -> Vec<(f32, f32)> {
    let col =
        |i: usize| (view.start + view.span * i as f64 / view.width as f64) * peaks.len() as f64;
    (0..view.width)
        .map(|i| {
            let from = (col(i) as usize).min(peaks.len() - 1);
            let to = (col(i + 1).ceil() as usize).clamp(from + 1, peaks.len());
            let v = *peaks[from..to].iter().max().unwrap() as f32 / 255.;
            (-v, v)
        })
        .collect()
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
    let mut source = Source::open(path)?;
    let info = source.info;
    let mut peaks = vec![0u8; info.frames.min(65536) as usize];
    let mut frame = 0u64;
    let mut last = Instant::now();
    let mut last_width = 0;
    let mut complete = false;
    loop {
        if !complete {
            if let Some(pcm) = source.next()? {
                for samples in pcm.chunks_exact(info.channels) {
                    let bin = (frame * peaks.len() as u64 / info.frames) as usize;
                    if bin >= peaks.len() {
                        break;
                    }
                    for sample in samples {
                        peaks[bin] = peaks[bin].max((sample.abs() * 255.).round() as u8);
                    }
                    frame += 1;
                }
            } else {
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
        if !complete && last.elapsed() < Duration::from_millis(120) {
            continue;
        }
        let mini = if !complete || last_width != view.width {
            Some(render(
                &overview(
                    &peaks,
                    View {
                        width: view.width,
                        ..Default::default()
                    },
                ),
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
            && (view.span * (peaks.len() as f64) < view.width as f64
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
            overview(&peaks, view)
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
}
