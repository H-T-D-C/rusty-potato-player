use std::{fs::File, io::ErrorKind, path::Path};
use symphonia::core::{
    audio::SampleBuffer,
    codecs::{Decoder, DecoderOptions},
    errors::Error,
    formats::{FormatOptions, FormatReader, SeekMode, SeekTo},
    io::MediaSourceStream,
    meta::{Metadata, StandardTagKey, Tag, Value},
    probe::Hint,
};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Copy)]
pub struct Info {
    pub rate: u32,
    pub frames: u64,
    pub channels: usize,
}

#[derive(Default)]
pub struct Tags {
    pub title: String,
    pub artist: String,
}

impl Tags {
    fn read(&mut self, mut metadata: Metadata<'_>) {
        if let Some(revision) = metadata.skip_to_latest() {
            self.merge(revision.tags());
        }
    }

    fn merge(&mut self, tags: &[Tag]) {
        for tag in tags {
            let field = match tag.std_key {
                Some(StandardTagKey::TrackTitle) => &mut self.title,
                Some(StandardTagKey::Artist) => &mut self.artist,
                _ => continue,
            };
            let Value::String(text) = &tag.value else {
                continue;
            };
            if !field.is_empty() {
                continue;
            }
            // Keep multiline tags on one line and bound the text sent to Slint.
            let mut space = false;
            for c in text.chars().take(512) {
                if c.is_whitespace() || c.is_control() {
                    space = !field.is_empty();
                } else {
                    if space {
                        field.push(' ');
                        space = false;
                    }
                    field.push(c);
                }
            }
        }
    }
}

pub struct Source {
    pub info: Info,
    reader: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track: u32,
    skip: u64,
    encoded_bytes: u64,
    decoded_frames: u64,
    buffer: Option<SampleBuffer<f32>>,
}

impl Source {
    pub fn open(path: &Path, tags: Option<&mut Tags>) -> Result<Self> {
        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|ext| ext.to_str()) {
            hint.with_extension(ext);
        }
        let stream = MediaSourceStream::new(Box::new(File::open(path)?), Default::default());
        Self::probe(stream, &hint, tags)
    }

    fn probe(stream: MediaSourceStream, hint: &Hint, tags: Option<&mut Tags>) -> Result<Self> {
        let options = FormatOptions {
            enable_gapless: true,
            ..Default::default()
        };
        let mut probe =
            symphonia::default::get_probe().format(hint, stream, &options, &Default::default())?;
        let mut reader = probe.format;
        if let Some(tags) = tags {
            // ID3v2 can precede the container. FLAC, Ogg and WAV carry their own tags.
            if let Some(metadata) = probe.metadata.get() {
                tags.read(metadata);
            }
            tags.read(reader.metadata());
        }
        let track = reader.default_track().ok_or("err.audio_no_track")?;
        let params = &track.codec_params;
        let rate = params
            .sample_rate
            .filter(|r| *r > 0)
            .ok_or("err.audio_unknown_rate")?;
        let frames = params
            .n_frames
            .filter(|n| *n > 0)
            .ok_or("err.audio_unknown_duration")?;
        let channels = params.channels.ok_or("err.audio_unknown_channels")?.count();
        if !(1..=2).contains(&channels) {
            return Err("err.audio_channels_unsupported".into());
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
            encoded_bytes: 0,
            decoded_frames: 0,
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
        self.encoded_bytes = 0;
        self.decoded_frames = 0;
        self.skip = frame.saturating_sub(position.actual_ts);
        Ok(())
    }

    // Use only after an uninterrupted pass. Count audio packets, excluding artwork and tags.
    pub fn average_kbps(&self) -> Option<u32> {
        if self.decoded_frames == 0 || self.encoded_bytes == 0 {
            return None;
        }
        let bits_per_sec =
            self.encoded_bytes as f64 * 8. * self.info.rate as f64 / self.decoded_frames as f64;
        Some((bits_per_sec / 1000.).round() as u32)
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
            self.encoded_bytes += packet.data.len() as u64;
            let pcm = self.decoder.decode(&packet)?;
            self.decoded_frames += pcm.frames() as u64;
            if pcm.spec().channels.count() != self.info.channels
                || pcm.spec().rate != self.info.rate
            {
                return Err("err.audio_format_changed".into());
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
    use crate::playback::LoopRange;
    use std::io::Cursor;

    fn wav_bytes() -> Vec<u8> {
        ramp(2401)
    }

    fn ramp(frames: i16) -> Vec<u8> {
        let size = frames as u32 * 2;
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
        for value in 0i16..frames {
            bytes.extend(value.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn loop_repeats_exact_samples_across_packet_and_block_boundaries() {
        for (a, b, at) in [
            (12, 13, 12),
            (1149, 1327, 1326),
            (333, 9999, 500),
            (2400, 11000, 2400),
        ] {
            let data =
                MediaSourceStream::new(Box::new(Cursor::new(ramp(11000))), Default::default());
            let mut source = Source::probe(data, &Hint::new(), None).unwrap();
            let range = LoopRange::new(a, b, source.info.frames).unwrap();
            let mut converter = Converter::new(48000, 48000, 1.).unwrap();
            source.seek(at).unwrap();
            converter.set_loop(range, at);
            let mut expected = at;
            for _ in 0..25 {
                let block = converter.next(&mut source).unwrap();
                assert!(!block.is_empty());
                for &pair in block.as_chunks::<2>().0 {
                    assert_eq!(pair, [expected as f32 / 32768.; 2]);
                    expected = if expected + 1 == b { a } else { expected + 1 };
                }
            }
        }
    }

    #[test]
    fn resampled_loop_never_reads_outside_audio_into_the_filter() {
        // Only the loop is silent. Neither side should bleed into any output sample.
        let mut bytes = wav_bytes();
        bytes[44 + 1111 * 2..44 + 1277 * 2].fill(0);
        for speed in [0.25, 1., 2.] {
            let data =
                MediaSourceStream::new(Box::new(Cursor::new(bytes.clone())), Default::default());
            let mut source = Source::probe(data, &Hint::new(), None).unwrap();
            let mut converter = Converter::new(48000, 44100, speed).unwrap();
            source.seek(1111).unwrap();
            converter.set_loop(
                LoopRange::new(1111, 1277, source.info.frames).unwrap(),
                1111,
            );
            for _ in 0..4 {
                let block = converter.next(&mut source).unwrap();
                assert!(!block.is_empty() && block.iter().all(|sample| *sample == 0.));
            }
        }
    }

    fn mono_wav() -> Source {
        let stream = MediaSourceStream::new(Box::new(Cursor::new(wav_bytes())), Default::default());
        Source::probe(stream, &Hint::new(), None).unwrap()
    }

    #[test]
    fn reads_riff_info_without_counting_tags_in_audio_bitrate() {
        let mut bytes = wav_bytes();
        let info = b"LIST\x24\0\0\0INFOINAM\x08\0\0\0Song 1\0\0IART\x08\0\0\0Artist\0\0";
        bytes.splice(36..36, info.iter().copied());
        let len = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&len.to_le_bytes());
        let stream = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
        let mut tags = Tags::default();
        let mut source = Source::probe(stream, &Hint::new(), Some(&mut tags)).unwrap();
        assert_eq!(tags.title, "Song 1");
        assert_eq!(tags.artist, "Artist");
        assert_eq!(source.average_kbps(), None);
        while source.next().unwrap().is_some() {}
        assert_eq!(source.average_kbps(), Some(768));
    }

    #[test]
    fn ignores_empty_or_binary_tags_and_preserves_first_title() {
        use StandardTagKey::{Artist, TrackTitle};
        let mut tags = Tags::default();
        tags.merge(&[
            Tag::new(Some(TrackTitle), "TIT2", "  \0\r\n".into()),
            Tag::new(Some(Artist), "TPE1", Value::Binary(Box::new([0, 1]))),
        ]);
        assert!(tags.title.is_empty() && tags.artist.is_empty());
        tags.merge(&[Tag::new(Some(TrackTitle), "TIT2", "  春の\n\t歌 ".into())]);
        tags.merge(&[
            Tag::new(Some(TrackTitle), "INAM", "Other".into()),
            Tag::new(Some(Artist), "IART", "歌手\0".into()),
        ]);
        assert_eq!(tags.title, "春の 歌");
        assert_eq!(tags.artist, "歌手");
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

    #[test]
    fn loop_wraps_at_actual_eof_when_header_overstates_frames() {
        // Header claims 2401 frames, but actual PCM ends at 2350 frames.
        let mut truncated = ramp(2401);
        truncated.truncate(44 + 2350 * 2);

        for start_at in [2200u64, 2300u64] {
            let stream = MediaSourceStream::new(
                Box::new(Cursor::new(truncated.clone())),
                Default::default(),
            );
            let mut source = Source::probe(stream, &Hint::new(), None).unwrap();
            assert_eq!(source.info.frames, 2401);
            let range = LoopRange::new(2200, 2401, source.info.frames).unwrap();
            let mut converter = Converter::new(48000, 48000, 1.).unwrap();
            source.seek(start_at).unwrap();
            converter.set_loop(range, start_at);

            let mut expected = start_at;
            for _ in 0..4 {
                let block = converter.next(&mut source).unwrap();
                assert!(!block.is_empty());
                for &pair in block.as_chunks::<2>().0 {
                    assert_eq!(pair, [expected as f32 / 32768.; 2]);
                    expected = if expected + 1 == 2350 {
                        2200
                    } else {
                        expected + 1
                    };
                }
            }
        }

        // If A itself is past actual EOF, return an error instead of looping forever.
        let stream = MediaSourceStream::new(Box::new(Cursor::new(truncated)), Default::default());
        let mut source = Source::probe(stream, &Hint::new(), None).unwrap();
        let range = LoopRange::new(2360, 2401, source.info.frames).unwrap();
        let mut converter = Converter::new(48000, 48000, 1.).unwrap();
        source.seek(2360).unwrap();
        converter.set_loop(range, 2360);
        assert!(converter.next(&mut source).is_err());
    }

    #[test]
    fn corrupt_inputs_return_error_without_panicking_and_allow_next_track() {
        let mut zero_len_wav = ramp(0);
        zero_len_wav[40..44].copy_from_slice(&0u32.to_le_bytes());

        let broken_cases: &[(&str, Vec<u8>)] = &[
            ("empty", Vec::new()),
            ("garbage", b"not an audio file at all!".to_vec()),
            ("truncated_header", b"RIFF\x24\0\0\0WAVEfmt ".to_vec()),
            ("zero_length_wav", zero_len_wav),
        ];
        for (name, bytes) in broken_cases {
            let stream =
                MediaSourceStream::new(Box::new(Cursor::new(bytes.clone())), Default::default());
            assert!(
                Source::probe(stream, &Hint::new(), None).is_err(),
                "expected error for {name}"
            );
        }

        // Opening a valid track immediately afterwards still works cleanly.
        let mut valid = mono_wav();
        let samples = valid.next().unwrap().unwrap();
        assert!(!samples.is_empty());
    }
}
