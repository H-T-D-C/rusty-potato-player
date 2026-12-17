use audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
    Async, FixedAsync, PolynomialDegree, Resampler, SincInterpolationParameters,
    SincInterpolationType,
};
use std::{f64::consts::TAU, hint::black_box, time::Instant};

const N: usize = 480; // Stereo output, 10 ms at 48 kHz
const MODES: [&str; 4] = ["poly3", "s128lin", "s256lin", "s256cub"];
fn setup(mode: &str, ratio: f64) -> Async<f32> {
    if mode == "poly3" {
        return Async::new_poly(
            ratio,
            1.0,
            PolynomialDegree::Cubic,
            N,
            2,
            FixedAsync::Output,
        )
        .unwrap();
    }
    let mut p = SincInterpolationParameters::default();
    if mode == "s128lin" {
        p.sinc_len = 128;
    }
    if mode.ends_with("lin") {
        p.interpolation = SincInterpolationType::Linear;
    }
    Async::new_sinc(ratio, 1.0, &p, N, 2, FixedAsync::Output).unwrap()
}
fn block(r: &mut Async<f32>, input: &[f32], output: &mut [f32]) -> usize {
    let n = r.input_frames_next();
    let src = InterleavedSlice::new(&input[..2 * n], 2, n).unwrap();
    let mut dst = InterleavedSlice::new_mut(output, 2, N).unwrap();
    let (used, written) = r.process_into_buffer(&src, &mut dst, None).unwrap();
    assert_eq!((used, written), (n, N));
    used
}
fn time_ms(mode: &str, ratio: f64) -> f64 {
    let mut r = setup(mode, ratio);
    let buf: Vec<f32> = (0..2 * r.input_frames_max())
        .map(|i| (i as f32 * 0.17).sin() * 0.5)
        .collect();
    let mut out = [0.0; 2 * N];
    let mut times = vec![];
    for trial in 0..10 {
        let start = Instant::now();
        for _ in 0..2000 {
            block(&mut r, black_box(&buf), black_box(&mut out));
            black_box(&out);
        }
        let elapsed = start.elapsed().as_secs_f64();
        if trial > 0 {
            times.push(elapsed * 1000.0 / 20.0);
        }
    }
    times.sort_by(f64::total_cmp);
    times[4]
}
// Measure amplitude at one frequency, relative to a 0.5-peak input.
// Discard startup. The selected tones have integer cycles in each retained block.
fn tone_db(mode: &str, rate: f64, speed: f64, freq: f64, target: f64) -> (f64, f64) {
    let mut r = setup(mode, 48000.0 / (rate * speed));
    let mut out = [0.0; 2 * N];
    let mut sum_sq = 0.0;
    let (mut pos, mut re, mut im) = (0, 0.0, 0.0);
    for b in 0..110 {
        let input: Vec<f32> = (pos..pos + r.input_frames_next())
            .flat_map(|i| {
                let x = (0.5 * (TAU * freq * i as f64 / rate).sin()) as f32;
                [x, x]
            })
            .collect();
        pos += block(&mut r, &input, &mut out);
        if b >= 10 {
            for i in 0..N {
                let phase = TAU * target * i as f64 / 48000.0;
                sum_sq += (out[2 * i] as f64).powi(2);
                re += phase.cos() * out[2 * i] as f64;
                im += phase.sin() * out[2 * i] as f64;
            }
        }
    }
    let gain = re.hypot(im) * 4.0 / 48000.0;
    let residual_power = sum_sq * 8.0 / 48000.0 - gain * gain;
    (20.0 * gain.log10(), 10.0 * residual_power.max(0.0).log10())
}
fn main() {
    for (rate, speed) in [
        (44100.0, 1.0),
        (48000.0, 0.25),
        (48000.0, 0.5),
        (48000.0, 2.0),
    ] {
        print!("{rate} x{speed} ms/s");
        for mode in MODES {
            print!(" {mode}={:.4}", time_ms(mode, 48000.0 / (rate * speed)));
        }
        println!();
    }
    for (rate, speed, freq, target) in [
        (44100.0, 1.0, 1000.0, 1000.0),
        (44100.0, 1.0, 10000.0, 10000.0),
        (44100.0, 1.0, 20000.0, 20000.0),
        (48000.0, 2.0, 9000.0, 18000.0),
        (48000.0, 2.0, 10000.0, 20000.0),
        (48000.0, 2.0, 15000.0, 18000.0),
        (48000.0, 2.0, 18000.0, 12000.0),
        (48000.0, 0.5, 10000.0, 19000.0),
    ] {
        print!("{rate} x{speed} {freq}->{target} dB");
        for mode in MODES {
            let (gain, residual) = tone_db(mode, rate, speed, freq, target);
            print!(" {mode}={gain:.4}");
            if freq * speed == target {
                print!("(residual {residual:.2})");
            }
        }
        println!();
    }
}
