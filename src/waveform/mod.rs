pub mod cache;

use crate::{
    audio::decoder::{Result, Source},
    personalization::{self, CustomTheme},
};
use cache::{CacheConfig, CachedOverview};
use slint::{Rgb8Pixel, SharedPixelBuffer};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::AtomicU64,
        atomic::Ordering,
        mpsc::{Receiver, TryRecvError},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub start: f64,
    pub span: f64,
    pub width: usize,
    pub mini_height: usize,
    pub light: bool,
    pub colors: Option<[u32; 4]>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            start: 0.,
            span: 1.,
            width: 800,
            mini_height: 16,
            light: false,
            colors: None,
        }
    }
}

#[derive(Clone, Copy)]
struct Palette {
    main_bg: Rgb8Pixel,
    main_fg: Rgb8Pixel,
    mini_bg: Rgb8Pixel,
    mini_fg: Rgb8Pixel,
}

fn palette(light: bool, custom: Option<[u32; 4]>) -> Palette {
    let values = custom.unwrap_or_else(|| {
        personalization::wave_colors(&CustomTheme {
            light,
            ..Default::default()
        })
    });
    let [main_bg, main_fg, mini_bg, mini_fg] = values.map(|value| {
        let [r, g, b, _] = value.to_be_bytes();
        Rgb8Pixel::new(r, g, b)
    });
    Palette {
        main_bg,
        main_fg,
        mini_bg,
        mini_fg,
    }
}

impl View {
    pub fn set_interval(
        &mut self,
        start: f64,
        end: f64,
        seconds: f64,
        min_view_seconds: f64,
    ) -> std::result::Result<(), &'static str> {
        if !(0. ..=1.).contains(&start) || !(0. ..=1.).contains(&end) || end <= start {
            return Err("err.nav_end_before_start");
        }
        let min_span = Self::min_span(seconds, min_view_seconds);
        if end - start + f64::EPSILON < min_span {
            return Err("err.nav_below_min_view");
        }
        self.set_bounds(start, end, min_span);
        Ok(())
    }

    pub fn show_full(&mut self) {
        self.start = 0.;
        self.span = 1.;
    }

    fn set_bounds(&mut self, start: f64, end: f64, min_span: f64) {
        // At the right edge 1 - (1 - min_span) can round below min_span.
        self.span = (end - start).clamp(min_span, 1.);
        self.start = start.clamp(0., 1. - self.span);
    }

    fn min_span(seconds: f64, min_view_seconds: f64) -> f64 {
        if seconds.is_finite()
            && seconds > 0.
            && min_view_seconds.is_finite()
            && min_view_seconds > 0.
        {
            (min_view_seconds / seconds).clamp(0., 1.)
        } else {
            1.
        }
    }

    pub fn zoom(&mut self, factor: f64, seconds: f64, min_view_seconds: f64) {
        let span = (self.span * factor).clamp(Self::min_span(seconds, min_view_seconds), 1.);
        self.start = (self.start + (self.span - span) * 0.5).clamp(0., 1. - span);
        self.span = span;
    }

    /// Zooms to `self.span * factor` while placing `focus` (0..=1) at `anchor`
    /// (e.g. `0.25` for one quarter from the left edge) within the visible view,
    /// clamped to `[0, 1]`.
    pub fn zoom_at(
        &mut self,
        factor: f64,
        focus: f64,
        anchor: f64,
        seconds: f64,
        min_view_seconds: f64,
    ) {
        let span = (self.span * factor).clamp(Self::min_span(seconds, min_view_seconds), 1.);
        let focus = focus.clamp(0., 1.);
        let anchor = anchor.clamp(0., 1.);
        self.start = (focus - span * anchor).clamp(0., 1. - span);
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
        min_view_seconds: f64,
    ) {
        let min_span = Self::min_span(seconds, min_view_seconds);
        let end = (anchor_start + anchor_span).clamp(min_span, 1.);
        let start = (anchor_start + delta).clamp(0., (end - min_span).max(0.));
        self.set_bounds(start, end, min_span);
    }

    pub fn resize_right_from(
        &mut self,
        anchor_start: f64,
        anchor_span: f64,
        delta: f64,
        seconds: f64,
        min_view_seconds: f64,
    ) {
        let min_span = Self::min_span(seconds, min_view_seconds);
        let start = anchor_start.clamp(0., (1. - min_span).max(0.));
        let end = (anchor_start + anchor_span + delta).clamp((start + min_span).min(1.), 1.);
        self.set_bounds(start, end, min_span);
    }

    pub fn contains(&self, position: f64) -> bool {
        if position < self.start {
            return false;
        }
        position < self.start + self.span
            || (position <= 1. && self.start + self.span >= 1. - f64::EPSILON)
    }

    pub fn follow(&mut self, position: f64) {
        let position = position.clamp(0., 1.);
        if self.span <= 0. || self.contains(position) {
            return;
        }
        let max_start = (1. - self.span).max(0.);
        let pages = ((position - self.start) / self.span).floor();
        let mut start = (self.start + pages * self.span).clamp(0., max_start);
        // Guard against floating-point rounding leaving `position` outside the new page.
        if position < start {
            start = position.clamp(0., max_start);
        } else if position >= start + self.span && start < max_start {
            start = (start + self.span).min(max_start);
            if position < start {
                start = position.clamp(0., max_start);
            }
        }
        self.start = start;
    }
}

type Pixels = SharedPixelBuffer<Rgb8Pixel>;
pub struct Images {
    pub view: View,
    pub main: Pixels,
    pub mini: Option<Pixels>,
    pub complete: bool,
    pub from_cache: bool,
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

    fn from_cached(cached: CachedOverview) -> Self {
        Self {
            peaks: cached.peaks,
            frames_per_peak: cached.frames_per_peak,
            frames: cached.total_frames,
            total: cached.total_frames,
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

pub fn analyze(
    path: &Path,
    rx: Receiver<View>,
    cache_config: Option<CacheConfig>,
    cache_epoch: Arc<AtomicU64>,
    mut send: impl FnMut(Images),
) -> Result<()> {
    let Ok(mut view) = rx.recv() else {
        return Ok(());
    };
    let start_epoch = cache_epoch.load(Ordering::Acquire);
    let mut source = Source::open(path, None)?;
    let info = source.info;
    let mut kbps = None;
    let (mut overview, mut complete, from_cache) = match cache_config
        .as_ref()
        .and_then(|cfg| cache::load(cfg, path, info.frames, info.rate))
    {
        Some(cached) => {
            kbps = cached.kbps;
            (Overview::from_cached(cached), true, true)
        }
        None => (Overview::new(info.frames), false, false),
    };
    let scan_start = Instant::now();
    let mut scan_elapsed = None;
    let mut saved_cache = from_cache;
    let mut interval = Duration::from_millis(24);
    let mut last = Instant::now();
    let mut last_mini = None;
    loop {
        if !complete {
            if let Some(pcm) = source.next()? {
                overview.push(pcm, info.channels);
            } else {
                kbps = source.average_kbps();
                scan_elapsed = Some(scan_start.elapsed());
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
        let colors = palette(view.light, view.colors);
        let mini_key = (view.width, view.mini_height.max(8), view.light, view.colors);
        let mini = if !complete || last_mini != Some(mini_key) {
            Some(render(
                &overview.bars(View {
                    width: view.width,
                    ..Default::default()
                }),
                mini_key.1,
                colors.mini_bg,
                colors.mini_fg,
                false,
            ))
        } else {
            None
        };
        if complete {
            last_mini = Some(mini_key);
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
                    last_mini = None;
                    continue;
                }
            }
        } else {
            overview.bars(view)
        };
        let main = render(
            &bars,
            56,
            colors.main_bg,
            colors.main_fg,
            complete && (view.span * info.frames as f64).round() <= info.rate as f64,
        );
        send(Images {
            view,
            main,
            mini,
            complete,
            from_cache,
            kbps,
            percent: (overview.frames.saturating_mul(100) / info.frames).min(99),
        });
        if complete && !saved_cache {
            saved_cache = true;
            if let (Some(cfg), Some(elapsed)) = (&cache_config, scan_elapsed) {
                let snapshot = CachedOverview {
                    kbps,
                    total_frames: info.frames,
                    sample_rate: info.rate,
                    frames_per_peak: overview.frames_per_peak,
                    peaks: overview.peaks.clone(),
                };
                let _ = cache::save(cfg, path, &snapshot, elapsed, &cache_epoch, start_epoch);
            }
        }
        last = Instant::now();
        if complete {
            let Ok(new) = rx.recv() else { return Ok(()) };
            view = new;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn numeric_interval_validates_before_changing_view() {
        let mut view = View::default();
        view.set_interval(0.2, 0.4, 100., 1.).unwrap();
        assert_eq!((view.start, view.span), (0.2, 0.2));
        let before = view;
        for (start, end) in [(0.4, 0.2), (0.3, 0.3), (0.4, 0.409), (0.5, 1.1)] {
            assert!(view.set_interval(start, end, 100., 1.).is_err());
            assert_eq!(view, before);
        }
        view.set_interval(0.8, 1., 100., 20.).unwrap();
        assert_eq!(view.span, 0.2);
        view.set_interval(0., 1., 0.2, 1.).unwrap();
        assert_eq!(view.span, 1.);
    }
    use super::*;
    #[test]
    fn full_track_after_subsecond_zoom() {
        for min_view in [1., 0.5, 0.05] {
            let mut view = View::default();
            view.zoom_at(0., 0.4, 0.25, 100., min_view);
            view.show_full();
            assert_eq!(view, View::default());
        }
    }

    #[test]
    fn minimap_minimum_at_track_end() {
        for seconds in [10., 60., 100., 180., 240., 3600.] {
            for min in [1., 0.05] {
                let mut view = View::default();
                view.resize_left_from(0., 1., 1., seconds, min);
                assert!((view.span * seconds - min).abs() < 0.0001);
                assert!((view.start + view.span - 1.).abs() * seconds < 0.0001);
                view.resize_right_from(view.start, view.span, -0.2, seconds, min);
                assert!((view.span * seconds - min).abs() < 0.0001);
                assert!((view.start + view.span - 1.).abs() * seconds < 0.0001);
            }
        }
    }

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
        view.zoom(0.5, 100., 1.);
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
        view.resize_left_from(0.2, 0.2, -0.5, 100., 1.);
        assert!((view.start - 0.0).abs() < 1e-8);
        assert!((view.span - 0.4).abs() < 1e-8);

        view.resize_left_from(0.2, 0.2, 0.5, 100., 1.);
        assert!((view.start - 0.39).abs() < 1e-8);
        assert!((view.span - 0.01).abs() < 1e-8);

        // Right handle keeps the left edge fixed at 20s (0.2).
        view.resize_right_from(0.2, 0.2, 0.9, 100., 1.);
        assert!((view.start - 0.2).abs() < 1e-8);
        assert!((view.span - 0.8).abs() < 1e-8);

        view.resize_right_from(0.2, 0.2, -0.5, 100., 1.);
        assert!((view.start - 0.2).abs() < 1e-8);
        assert!((view.span - 0.01).abs() < 1e-8);

        // Custom min_view_seconds = 5s on a 100s track -> min span 0.05.
        view.resize_right_from(0.2, 0.2, -0.5, 100., 5.);
        assert!((view.span - 0.05).abs() < 1e-8);

        // Short tracks (< min_view_seconds) stay at full track span.
        view.resize_left_from(0., 1., 0.5, 0.5, 1.);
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

    #[test]
    fn left_flow_zoom_and_page_turn_table_tests() {
        const EPS: f64 = 0.0001;

        // (track_sec, init_start_sec, span_sec, playhead_sec, exp_start_sec, exp_end_sec)
        let page_cases = [
            (100.0, 0.0, 20.0, 0.0, 0.0, 20.0),
            (100.0, 0.0, 20.0, 19.9, 0.0, 20.0),
            (100.0, 0.0, 20.0, 19.9999, 0.0, 20.0),
            (100.0, 0.0, 20.0, 20.0, 20.0, 40.0),
            (100.0, 20.0, 20.0, 39.9, 20.0, 40.0),
            (100.0, 20.0, 20.0, 40.0, 40.0, 60.0),
            (100.0, 40.0, 20.0, 0.0, 0.0, 20.0),
            (100.0, 0.0, 20.0, 65.0, 60.0, 80.0),
            (95.0, 60.0, 20.0, 79.9, 60.0, 80.0),
            (95.0, 60.0, 20.0, 80.0, 75.0, 95.0),
            (95.0, 75.0, 20.0, 0.0, 0.0, 20.0),
            (100.0, 0.0, 100.0, 50.0, 0.0, 100.0),
        ];
        for (total, s0, w, pos, exp_s, exp_e) in page_cases {
            let mut v = View {
                start: s0 / total,
                span: w / total,
                ..Default::default()
            };
            v.follow(pos / total);
            let actual_s = v.start * total;
            let actual_e = (v.start + v.span) * total;
            assert!(
                (actual_s - exp_s).abs() < EPS && (actual_e - exp_e).abs() < EPS,
                "page case total={total} [{s0}, + {w}] pos={pos}: got [{actual_s}, {actual_e}], expected [{exp_s}, {exp_e}]"
            );
            assert!(v.start >= 0.0 && v.start + v.span <= 1.0 + 1e-12);
        }

        // (track_sec, init_start_sec, init_span_sec, factor, min_sec, exp_start_sec, exp_end_sec)
        let zoom_cases = [
            // 20..40s -> 10s width around midpoint 30s -> 25..35s
            (100.0, 20.0, 20.0, 0.5, 1.0, 25.0, 35.0),
            // Left edge clamp when zooming out from 0..20s
            (100.0, 0.0, 20.0, 2.0, 1.0, 0.0, 40.0),
            // Right edge clamp when zooming out from 80..100s
            (100.0, 80.0, 20.0, 2.0, 1.0, 60.0, 100.0),
            // Zoom out past full track clamps to 0..100s
            (100.0, 40.0, 20.0, 10.0, 1.0, 0.0, 100.0),
            // Deep zoom clamps to min_view_seconds = 1s around midpoint 50s -> 49.5..50.5s
            (100.0, 40.0, 20.0, 0.001, 1.0, 49.5, 50.5),
            // Short 0.5s track with 1s minimum stays full track 0..0.5s
            (0.5, 0.0, 0.5, 0.5, 1.0, 0.0, 0.5),
        ];
        for (total, s0, w, factor, min_s, exp_s, exp_e) in zoom_cases {
            let mut v = View {
                start: s0 / total,
                span: w / total,
                ..Default::default()
            };
            v.zoom(factor, total, min_s);
            let actual_s = v.start * total;
            let actual_e = (v.start + v.span) * total;
            assert!(
                (actual_s - exp_s).abs() < EPS && (actual_e - exp_e).abs() < EPS,
                "zoom case total={total} [{s0}, +{w}] x{factor}: got [{actual_s}, {actual_e}], expected [{exp_s}, {exp_e}]"
            );
            assert!(v.start >= 0.0 && v.start + v.span <= 1.0 + 1e-12);
        }

        // Playhead-anchored zoom at 1/4 from the left edge:
        // (track_sec, init_span_sec, pos_sec, factor, min_sec, exp_start_sec, exp_end_sec)
        let anchor_cases = [
            // 100s track, full -> 50s width with playhead at 40s -> 40 - 12.5 = 27.5..77.5s
            (100.0, 100.0, 40.0, 0.5, 1.0, 27.5, 77.5),
            // Zoom in near start (pos=2s, new span=20s -> 2 - 5 = -3 -> clamped to 0..20s)
            (100.0, 40.0, 2.0, 0.5, 1.0, 0.0, 20.0),
            // Zoom in near end (pos=95s, new span=20s -> 95 - 5 = 90 -> clamped to 80..100s)
            (100.0, 40.0, 95.0, 0.5, 1.0, 80.0, 100.0),
            // Zoom out from 20s -> 40s with playhead at 50s -> 50 - 10 = 40..80s
            (100.0, 20.0, 50.0, 2.0, 1.0, 40.0, 80.0),
            // Deep zoom clamps to min_view = 1s at pos=60s -> 59.75..60.75s
            (100.0, 20.0, 60.0, 0.001, 1.0, 59.75, 60.75),
        ];
        for (total, w, pos, factor, min_s, exp_s, exp_e) in anchor_cases {
            let mut v = View {
                start: 0.0,
                span: w / total,
                ..Default::default()
            };
            v.zoom_at(factor, pos / total, 0.25, total, min_s);
            let actual_s = v.start * total;
            let actual_e = (v.start + v.span) * total;
            assert!(
                (actual_s - exp_s).abs() < EPS && (actual_e - exp_e).abs() < EPS,
                "zoom_at case total={total} w={w} pos={pos} x{factor}: got [{actual_s}, {actual_e}], expected [{exp_s}, {exp_e}]"
            );
            assert!(v.start >= 0.0 && v.start + v.span <= 1.0 + 1e-12);
        }
    }

    #[test]
    fn deep_zoom_continuous_follow_never_detaches() {
        let rate = 48_000u64;
        let total_seconds = 3600.0;
        let total_frames = (total_seconds * rate as f64) as u64;
        let mut view = View {
            start: 0.75,
            span: 0.05 / total_seconds,
            ..Default::default()
        };
        let mut prev_frame = (0.75 * total_frames as f64) as u64;
        let step_frames = rate / 100; // 10 ms progress ticks
        let mut page_turns = 0usize;
        for _ in 0..1500 {
            let prev = prev_frame as f64 / total_frames as f64;
            assert!(
                view.contains(prev),
                "follow detached at frame {prev_frame} (prev={prev}, start={}, span={})",
                view.start,
                view.span
            );
            let next_frame = (prev_frame + step_frames).min(total_frames - 1);
            let next = next_frame as f64 / total_frames as f64;
            let before = view.start;
            view.follow(next);
            if view.start != before {
                page_turns += 1;
            }
            assert!(
                view.contains(next),
                "new page excluded position at frame {next_frame} (next={next}, start={}, span={})",
                view.start,
                view.span
            );
            prev_frame = next_frame;
        }
        assert!(page_turns >= 250);

        // Exact right-edge hits across arbitrary tiny spans must always keep the playhead in view.
        for i in 1..200 {
            let mut v = View {
                start: 0.5 + i as f64 * 0.0017,
                span: 1.0 / (36_000.0 + i as f64 * 13.0),
                ..Default::default()
            };
            let edge = v.start + v.span;
            v.follow(edge);
            assert!(v.contains(edge), "edge {edge} missed at iteration {i}");
        }
    }

    #[test]
    fn analyze_saves_and_reuses_cache_and_recovers_from_corrupt_file() {
        use std::{
            fs,
            sync::mpsc,
            time::{SystemTime, UNIX_EPOCH},
        };

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "rusty-potato-analyze-cache-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let wav_path = dir.join("sample.wav");
        let frames = 2400u32;
        let size = frames * 2;
        let mut wav = b"RIFF".to_vec();
        wav.extend((36 + size).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend([1, 0, 1, 0]);
        wav.extend(48000u32.to_le_bytes());
        wav.extend(96000u32.to_le_bytes());
        wav.extend([2, 0, 16, 0]);
        wav.extend(b"data");
        wav.extend(size.to_le_bytes());
        for i in 0..frames as i16 {
            wav.extend((i.wrapping_mul(10)).to_le_bytes());
        }
        fs::write(&wav_path, wav).unwrap();

        let cache_dir = dir.join("cache");
        let cfg = CacheConfig {
            dir: cache_dir.clone(),
            enabled: true,
            threshold: Duration::ZERO,
            limit_bytes: 1024 * 1024,
        };
        let epoch = Arc::new(AtomicU64::new(0));

        // 1st run: scans source and writes .wfp cache.
        let (tx, rx) = mpsc::channel();
        tx.send(View::default()).unwrap();
        let mut hold = Some(tx);
        let mut first = Vec::new();
        analyze(&wav_path, rx, Some(cfg.clone()), epoch.clone(), |img| {
            if img.complete {
                hold.take();
            }
            first.push(img);
        })
        .unwrap();
        assert!(first.last().unwrap().complete);
        assert!(!first.last().unwrap().from_cache);

        // 2nd run: loads directly from .wfp cache without rescanning.
        let (tx, rx) = mpsc::channel();
        tx.send(View::default()).unwrap();
        let mut hold = Some(tx);
        let mut second = Vec::new();
        analyze(&wav_path, rx, Some(cfg.clone()), epoch.clone(), |img| {
            if img.complete {
                hold.take();
            }
            second.push(img);
        })
        .unwrap();
        assert_eq!(second.len(), 1);
        assert!(second[0].complete);
        assert!(second[0].from_cache);
        assert_eq!(first.last().unwrap().kbps, Some(768));
        assert_eq!(second[0].kbps, first.last().unwrap().kbps);

        // 3rd run with corrupted cache: falls back cleanly to rescanning.
        let wfp = cache_dir.join(format!("{}.wfp", cache::key_for_path(&wav_path)));
        fs::write(&wfp, b"corrupt").unwrap();
        let (tx, rx) = mpsc::channel();
        tx.send(View::default()).unwrap();
        let mut hold = Some(tx);
        let mut third = Vec::new();
        analyze(&wav_path, rx, Some(cfg), epoch.clone(), |img| {
            if img.complete {
                hold.take();
            }
            third.push(img);
        })
        .unwrap();
        assert!(third.last().unwrap().complete);
        assert!(!third.last().unwrap().from_cache);

        // 4th run: toggling view.light re-renders both main and minimap with light palette.
        let (tx, rx) = mpsc::channel();
        let dark_view = View {
            width: 32,
            mini_height: 12,
            light: false,
            ..Default::default()
        };
        let light_view = View {
            light: true,
            ..dark_view
        };
        let custom_view = View {
            colors: Some([0x030507ff, 0xaaccddff, 0x17395bff, 0xcececeff]),
            ..light_view
        };
        tx.send(dark_view).unwrap();
        let mut hold = Some(tx);
        let mut themed = Vec::new();
        analyze(&wav_path, rx, None, epoch, |img| {
            if img.complete {
                if img.view == custom_view {
                    hold.take();
                } else if let Some(sender) = hold.as_ref() {
                    let next = if img.view == dark_view {
                        light_view
                    } else {
                        custom_view
                    };
                    sender.send(next).unwrap();
                }
            }
            themed.push(img);
        })
        .unwrap();
        let dark_img = themed
            .iter()
            .find(|img| img.complete && !img.view.light)
            .unwrap();
        let light_img = themed
            .iter()
            .find(|img| img.complete && img.view == light_view)
            .unwrap();
        assert_eq!(dark_img.main.as_slice()[0], palette(false, None).main_bg);
        assert_eq!(light_img.main.as_slice()[0], palette(true, None).main_bg);
        assert_eq!(
            dark_img.mini.as_ref().unwrap().as_slice()[0],
            palette(false, None).mini_bg
        );
        assert_eq!(
            light_img.mini.as_ref().unwrap().as_slice()[0],
            palette(true, None).mini_bg
        );
        let custom_img = themed.iter().find(|img| img.view == custom_view).unwrap();
        assert_eq!(custom_img.main.as_slice()[0], Rgb8Pixel::new(3, 5, 7));
        assert_eq!(
            custom_img.mini.as_ref().unwrap().as_slice()[0],
            Rgb8Pixel::new(23, 57, 91)
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
