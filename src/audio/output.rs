use super::decoder::Result;
use cpal::{
    Device, FromSample, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, Ordering},
};

struct Frame {
    epoch: u32,
    stereo: [f32; 2],
}

struct Controls {
    epoch: AtomicU32,
    playing: AtomicBool,
    volume: AtomicU32,
    failed: AtomicBool,
}

pub struct Output {
    _stream: Stream,
    controls: Arc<Controls>,
    producer: Producer<Frame>,
    pub rate: u32,
}

impl Output {
    pub fn open() -> Result<Self> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or("既定の出力機器がありません")?;
        let supported = device.default_output_config()?;
        let config = supported.config();
        let rate = config.sample_rate.0;
        let (producer, consumer) = RingBuffer::new((rate / 20) as usize);
        let controls = Arc::new(Controls {
            epoch: AtomicU32::new(0),
            playing: AtomicBool::new(false),
            volume: AtomicU32::new(0),
            failed: AtomicBool::new(false),
        });
        let stream = match supported.sample_format() {
            SampleFormat::F32 => stream::<f32>(&device, &config, consumer, controls.clone())?,
            SampleFormat::I16 => stream::<i16>(&device, &config, consumer, controls.clone())?,
            SampleFormat::I32 => stream::<i32>(&device, &config, consumer, controls.clone())?,
            SampleFormat::U16 => stream::<u16>(&device, &config, consumer, controls.clone())?,
            _ => return Err("この出力形式には対応していません".into()),
        };
        stream.play()?;
        Ok(Self {
            _stream: stream,
            controls,
            producer,
            rate,
        })
    }

    pub fn set_playing(&self, playing: bool) {
        self.controls.playing.store(playing, Ordering::Release);
    }
    pub fn volume(&self, percent: u32) {
        self.controls.volume.store(percent, Ordering::Relaxed);
    }
    pub fn failed(&self) -> bool {
        self.controls.failed.load(Ordering::Acquire)
    }
    pub fn discard(&self) {
        self.controls.epoch.fetch_add(1, Ordering::Release);
    }
    pub fn queued(&self) -> usize {
        self.producer.buffer().capacity() - self.producer.slots()
    }
    pub fn write(&mut self, samples: &[f32]) -> usize {
        let epoch = self.controls.epoch.load(Ordering::Relaxed);
        let count = self.producer.slots().min(samples.len() / 2);
        for pair in samples[..2 * count].as_chunks::<2>().0 {
            let _ = self.producer.push(Frame {
                epoch,
                stereo: *pair,
            });
        }
        count
    }
}

fn stream<T: SizedSample + FromSample<f32>>(
    device: &Device,
    config: &StreamConfig,
    mut ring: Consumer<Frame>,
    ctl: Arc<Controls>,
) -> Result<Stream> {
    let channels = config.channels as usize;
    let errors = ctl.clone();
    Ok(device.build_output_stream(
        config,
        move |data: &mut [T], _| {
            data.fill(T::EQUILIBRIUM);
            let epoch = ctl.epoch.load(Ordering::Acquire);
            // Only the consumer can discard queued samples. Never discard a newer epoch.
            while ring.peek().is_ok_and(|f| f.epoch != epoch) {
                if ctl.epoch.load(Ordering::Acquire) != epoch {
                    return;
                }
                let _ = ring.pop();
            }
            if !ctl.playing.load(Ordering::Acquire) {
                return;
            }
            let gain = ctl.volume.load(Ordering::Relaxed) as f32 / 100.;
            for frame in data.chunks_exact_mut(channels) {
                if !ring.peek().is_ok_and(|f| f.epoch == epoch) {
                    break;
                }
                let Ok(Frame { stereo: [l, r], .. }) = ring.pop() else {
                    break;
                };
                if channels == 1 {
                    frame[0] = T::from_sample(((l + r) * 0.5 * gain).clamp(-1., 1.));
                } else {
                    frame[0] = T::from_sample((l * gain).clamp(-1., 1.));
                    frame[1] = T::from_sample((r * gain).clamp(-1., 1.));
                }
            }
        },
        move |_| errors.failed.store(true, Ordering::Release),
        None,
    )?)
}
