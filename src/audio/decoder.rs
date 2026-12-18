use std::{fs::File, io::ErrorKind, path::Path};
use symphonia::core::{
    audio::SampleBuffer,
    codecs::{Decoder, DecoderOptions},
    errors::Error,
    formats::{FormatOptions, FormatReader, SeekMode, SeekTo},
    io::MediaSourceStream,
    probe::Hint,
};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Copy)]
pub struct Info {
    pub rate: u32,
    pub frames: u64,
    pub channels: usize,
}

pub struct Source {
    pub info: Info,
    reader: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track: u32,
    skip: u64,
    buffer: Option<SampleBuffer<f32>>,
}

impl Source {
    pub fn open(path: &Path) -> Result<Self> {
        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|ext| ext.to_str()) {
            hint.with_extension(ext);
        }
        let stream = MediaSourceStream::new(Box::new(File::open(path)?), Default::default());
        Self::probe(stream, &hint)
    }

    fn probe(stream: MediaSourceStream, hint: &Hint) -> Result<Self> {
        let options = FormatOptions {
            enable_gapless: true,
            ..Default::default()
        };
        let reader = symphonia::default::get_probe()
            .format(hint, stream, &options, &Default::default())?
            .format;
        let track = reader.default_track().ok_or("音声トラックがありません")?;
        let params = &track.codec_params;
        let rate = params
            .sample_rate
            .filter(|r| *r > 0)
            .ok_or("周波数が不明です")?;
        let frames = params
            .n_frames
            .filter(|n| *n > 0)
            .ok_or("曲の長さが不明です")?;
        let channels = params.channels.ok_or("チャンネル数が不明です")?.count();
        if !(1..=2).contains(&channels) {
            return Err("モノラルとステレオに対応しています".into());
        }
        let decoder = symphonia::default::get_codecs().make(params, &DecoderOptions::default())?;
        Ok(Self {
            info: Info {
                rate,
                frames,
                channels,
            },
            track: track.id,
            reader,
            decoder,
            skip: 0,
            buffer: None,
        })
    }

    pub fn seek(&mut self, frame: u64) -> Result<()> {
        let position = self.reader.seek(
            SeekMode::Accurate,
            SeekTo::TimeStamp {
                ts: frame,
                track_id: self.track,
            },
        )?;
        self.decoder.reset();
        self.skip = frame.saturating_sub(position.actual_ts);
        Ok(())
    }

    // Reuse one packet buffer. A seek may land several packets before our target.
    pub fn next(&mut self) -> Result<Option<&[f32]>> {
        loop {
            let packet = match self.reader.next_packet() {
                Ok(packet) => packet,
                Err(Error::IoError(e)) if e.kind() == ErrorKind::UnexpectedEof => return Ok(None),
                Err(e) => return Err(e.into()),
            };
            if packet.track_id() != self.track {
                continue;
            }
            let pcm = self.decoder.decode(&packet)?;
            if pcm.spec().channels.count() != self.info.channels
                || pcm.spec().rate != self.info.rate
            {
                return Err("再生中に音声形式が変化しました".into());
            }
            if self.skip >= pcm.frames() as u64 {
                self.skip -= pcm.frames() as u64;
                continue;
            }
            let offset = std::mem::take(&mut self.skip) as usize * self.info.channels;
            if self
                .buffer
                .as_ref()
                .is_none_or(|b| b.capacity() < pcm.capacity() * self.info.channels)
            {
                self.buffer = Some(SampleBuffer::new(pcm.capacity() as u64, *pcm.spec()));
            }
            let buf = self.buffer.as_mut().unwrap();
            buf.copy_interleaved_ref(pcm);
            return Ok(Some(&buf.samples()[offset..]));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::resampler::Converter;
    use std::io::Cursor;

    fn mono_wav() -> Source {
        let size = 2401u32 * 2;
        let mut bytes = b"RIFF".to_vec();
        bytes.extend((36 + size).to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16u32.to_le_bytes());
        bytes.extend([1, 0, 1, 0]); // PCM, mono
        bytes.extend(48000u32.to_le_bytes());
        bytes.extend(96000u32.to_le_bytes());
        bytes.extend([2, 0, 16, 0]);
        bytes.extend(b"data");
        bytes.extend(size.to_le_bytes());
        for value in 0i16..2401 {
            bytes.extend(value.to_le_bytes());
        }
        let stream = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
        Source::probe(stream, &Hint::new()).unwrap()
    }

    #[test]
    fn seek_to_non_packet_boundary_and_rewind() {
        let mut source = mono_wav();
        assert_eq!(source.info.frames, 2401);
        for frame in [1249, 2400, 0] {
            source.seek(frame).unwrap();
            let packet = source.next().unwrap().unwrap();
            assert_eq!(packet[0], frame as f32 / 32768.);
        }
    }

    #[test]
    fn conversion_preserves_channels_and_trims_padding() {
        for (rate, speed) in [(48000, 1.), (44100, 1.), (48000, 0.25), (48000, 2.)] {
            let mut source = mono_wav();
            let mut converter = Converter::new(source.info.rate, rate, speed).unwrap();
            let mut frames = 0;
            let mut peak = 0f32;
            loop {
                let output = converter.next(&mut source).unwrap();
                if output.is_empty() {
                    break;
                }
                for [left, right] in output.as_chunks::<2>().0 {
                    assert_eq!(left, right);
                    peak = peak.max(left.abs());
                    frames += 1;
                }
            }
            assert!(peak > 0.06);
            assert_eq!(
                frames,
                (2401. * rate as f64 / (48000. * speed)).round() as usize
            );
        }
    }
}
