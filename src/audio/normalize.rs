use super::decoder::Source;
use ebur128::{Channel, EbuR128, Mode};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::UNIX_EPOCH,
};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug)]
struct Measurement {
    lufs: f64,
    peak_db: f64,
}

impl Measurement {
    fn gain(self) -> Option<f32> {
        if !self.lufs.is_finite() || !self.peak_db.is_finite() {
            return None;
        }
        let db = (-18.0 - self.lufs).min(-1.0 - self.peak_db).min(6.0);
        let gain = 10f64.powf(db / 20.) as f32;
        (gain > 0.).then_some(gain)
    }
}

fn meter(channels: u32, rate: u32) -> Option<EbuR128> {
    let mut meter =
        EbuR128::new(channels, rate, Mode::I | Mode::TRUE_PEAK | Mode::HISTOGRAM).ok()?;
    if channels == 1 {
        // The playback converter duplicates a mono source into both channels.
        meter.set_channel(0, Channel::DualMono).ok()?;
    }
    Some(meter)
}

fn finish(mut meter: EbuR128) -> Option<Measurement> {
    // Read integrated loudness before draining the true-peak interpolator.
    // Its 48 taps require up to 24 input frames at 2x oversampling.
    let lufs = meter.loudness_global().ok()?;
    let drain = vec![0.; 24 * meter.channels() as usize];
    meter.add_frames_f32(&drain).ok()?;

    let mut peak = 0f64;
    for ch in 0..meter.channels() {
        peak = peak.max(meter.true_peak(ch).ok()?);
    }
    Some(Measurement {
        lufs,
        peak_db: 20. * peak.log10(),
    })
}

// Each slot holds a single measurement. Collisions evict an entry, never reuse it.
fn cache_slot(path: &Path) -> Option<(PathBuf, String)> {
    let meta = fs::metadata(path).ok()?;
    let stamp = meta
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let hash = crate::waveform::cache::key_for_path(path);
    let file = crate::settings::data_dir()
        .ok()?
        .join("loudness")
        .join(format!("{}.txt", &hash[30..]));
    Some((file, format!("v2 {hash} {} {stamp}", meta.len())))
}

fn parse(text: &str, key: &str) -> Option<f32> {
    let values = text.strip_prefix(key)?.strip_prefix(' ')?;
    let (lufs, peak) = values.split_once(' ')?;
    Measurement {
        lufs: lufs.parse().ok()?,
        peak_db: peak.parse().ok()?,
    }
    .gain()
}

pub fn cached(path: &Path) -> Option<f32> {
    let (file, key) = cache_slot(path)?;
    if fs::metadata(&file).ok()?.len() > 256 {
        return None;
    }
    parse(&fs::read_to_string(file).ok()?, &key)
}

pub fn analyze(path: &Path, cancelled: impl Fn() -> bool) -> Option<f32> {
    if cancelled() {
        return None;
    }
    if let Some(gain) = cached(path) {
        return Some(gain);
    }
    let slot = cache_slot(path);
    let result = measure(path, &cancelled)?;
    let gain = result.gain()?;
    if cancelled() || cache_slot(path) != slot {
        return None;
    }
    if let Some((file, key)) = slot {
        write_cache(&file, &format!("{key} {} {}", result.lufs, result.peak_db));
    }
    Some(gain)
}

fn write_cache(file: &Path, content: &str) {
    let Some(dir) = file.parent() else {
        return;
    };
    if fs::create_dir_all(dir).is_err() {
        return;
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = file.with_extension(format!("{}.{seq}.tmp", std::process::id()));
    if fs::write(&tmp, content).is_err() || fs::rename(&tmp, file).is_err() {
        let _ = fs::remove_file(&tmp);
    }
}

fn measure(path: &Path, cancelled: impl Fn() -> bool) -> Option<Measurement> {
    let mut source = Source::open(path, None).ok()?;
    let mut meter = meter(source.info.channels as u32, source.info.rate)?;
    while !cancelled() {
        let Some(samples) = source.next().ok()? else {
            return finish(meter);
        };
        if !samples.iter().all(|v| v.is_finite()) {
            return None;
        }
        meter.add_frames_f32(samples).ok()?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gain_respects_peak_and_boost_limits_and_cache_identity() {
        for (text, db) in [("id -12 -2", -6.), ("id -24 -3", 2.), ("id -40 -20", 6.)] {
            assert!((20. * parse(text, "id").unwrap().log10() - db).abs() < 0.001);
        }
        for text in [
            "id NaN -2",
            "id -inf -inf",
            "other -20 -2",
            "id -12",
            "id2 -18 -1",
        ] {
            assert_eq!(parse(text, "id"), None);
        }
    }

    #[test]
    fn six_db_difference_is_corrected_without_changing_stereo_balance() {
        let mut levels = Vec::new();
        for amplitude in [0.4, 0.2] {
            let samples: Vec<f32> = (0..48000)
                .flat_map(|i| {
                    let s = (i as f32 * std::f32::consts::TAU / 48.).sin() * amplitude;
                    [s * 0.5, s]
                })
                .collect();
            let mut input = meter(2, 48000).unwrap();
            input.add_frames_f32(&samples).unwrap();
            let result = finish(input).unwrap();
            assert!((result.peak_db - 20. * f64::from(amplitude).log10()).abs() < 0.2);
            let gain = result.gain().unwrap();
            let corrected: Vec<_> = samples.iter().map(|s| s * gain).collect();
            let mut output = meter(2, 48000).unwrap();
            output.add_frames_f32(&corrected).unwrap();
            let lufs = finish(output).unwrap().lufs;
            assert!((lufs + 18.).abs() < 0.2);
            levels.push(lufs);
        }
        assert!((levels[0] - levels[1]).abs() < 0.2);
    }

    #[test]
    fn final_inter_sample_peak_is_not_lost() {
        for rate in [44100, 48000, 96000] {
            let mut input = meter(1, rate).unwrap();
            input.add_frames_f32(&vec![0.005; rate as usize]).unwrap();
            input.add_frames_f32(&[0.8, 0.8]).unwrap();
            let measurement = finish(input).unwrap();
            // Two adjacent high samples have an inter-sample peak above 0.8.
            let gain = measurement.gain().unwrap();
            assert!(
                measurement.peak_db > -1.,
                "{rate}: {measurement:?}, gain {gain}"
            );
            assert!(gain < 1.);
        }
    }

    #[test]
    fn silence_short_clips_and_dual_mono() {
        let mut mono = meter(1, 48000).unwrap();
        mono.add_frames_f32(&[0.; 48000]).unwrap();
        assert!(finish(mono).and_then(Measurement::gain).is_none());
        let samples: Vec<_> = (0..48000)
            .map(|i| (i as f32 * std::f32::consts::TAU / 48.).sin() * 0.2)
            .collect();
        let mut mono = meter(1, 48000).unwrap();
        mono.add_frames_f32(&samples[..100]).unwrap();
        assert!(finish(mono).and_then(Measurement::gain).is_none());
        let mut mono = meter(1, 48000).unwrap();
        mono.add_frames_f32(&samples).unwrap();
        let mut stereo = meter(2, 48000).unwrap();
        for block in samples.chunks(1000) {
            let frames: Vec<_> = block.iter().flat_map(|&s| [s, s]).collect();
            stereo.add_frames_f32(&frames).unwrap();
        }
        let a = finish(mono).unwrap();
        let b = finish(stereo).unwrap();
        assert!((a.lufs - b.lufs).abs() < 0.15, "{a:?} {b:?}");
        assert!((a.lufs + 14.).abs() < 0.3);
    }
}
