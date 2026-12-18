pub mod decoder;
mod output;
mod resampler;

use crate::playback::LoopRange;
use decoder::{Info, Result, Source, Tags};
use output::Output;
use resampler::Converter;
use std::{
    path::Path,
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

pub enum Command {
    Transport {
        serial: u64,
        seek: Option<u64>,
        playing: bool,
        speed: f64,
        range: Option<LoopRange>,
    },
    Volume(u32),
}

pub enum Event {
    Opened(Info, Tags),
    OutputReady,
    Progress {
        serial: u64,
        frame: u64,
        ended: bool,
    },
    DeviceLost(bool),
    SeekFailed {
        serial: u64,
        frame: u64,
    },
    Error(String),
}

struct Player {
    source: Source,
    output: Output,
    converter: Converter,
    block: Vec<f32>,
    offset: usize,
    eof: bool,
    start: u64,
    written: u64,
    speed: f64,
    serial: u64,
    playing: bool,
    volume: u32,
    range: Option<LoopRange>,
}

impl Player {
    fn open(source: Source, volume: u32, speed: f64) -> Result<Self> {
        let output = Output::open()?;
        output.volume(volume);
        let converter = Converter::new(source.info.rate, output.rate, speed)?;
        output.set_playing(true);
        Ok(Self {
            source,
            output,
            converter,
            block: Vec::new(),
            offset: 0,
            eof: false,
            start: 0,
            written: 0,
            speed,
            serial: 0,
            playing: true,
            volume,
            range: None,
        })
    }

    fn position(&self) -> u64 {
        // Count frames actually consumed by the output, excluding starvation silence.
        let consumed = self.written.saturating_sub(self.output.queued() as u64);
        let input =
            consumed as f64 * self.source.info.rate as f64 * self.speed / self.output.rate as f64;
        let frames = input.round() as u64;
        match self.range {
            Some(range) => range.advance(self.start, frames),
            None => (self.start + frames).min(self.source.info.frames),
        }
    }

    fn reset(&mut self, at: u64, speed: f64) -> Result<()> {
        self.output.set_playing(false);
        let at = at.min(self.source.info.frames - 1);
        let at = self.range.map_or(at, |range| range.limit(at));
        self.source.seek(at)?;
        self.converter = Converter::new(self.source.info.rate, self.output.rate, speed)?;
        if let Some(range) = self.range {
            self.converter.set_loop(range, at);
        }
        self.output.discard();
        self.start = at;
        self.speed = speed;
        self.written = 0;
        self.block.clear();
        self.offset = 0;
        self.eof = false;
        Ok(())
    }

    fn apply(&mut self, cmd: Command) -> Result<()> {
        match cmd {
            Command::Volume(v) => {
                self.volume = v;
                self.output.volume(v);
            }
            Command::Transport {
                serial,
                seek,
                playing,
                speed,
                range,
            } => {
                self.serial = serial;
                if seek.is_some() || self.speed != speed || self.range != range {
                    let at = seek.unwrap_or_else(|| self.position());
                    self.range = range;
                    self.reset(at, speed)?;
                }
                self.playing = playing;
                self.output.set_playing(playing);
            }
        }
        Ok(())
    }

    fn pump(&mut self) -> Result<bool> {
        if self.offset == self.block.len() && !self.eof {
            let data = self.converter.next(&mut self.source)?;
            self.block.clear();
            self.block.extend_from_slice(data);
            self.offset = 0;
            self.eof = data.is_empty();
        }
        let n = self.output.write(&self.block[self.offset..]);
        self.written += n as u64;
        self.offset += n * 2;
        Ok(n > 0)
    }

    fn run(&mut self, commands: Receiver<Command>, send: &impl Fn(Event)) -> Result<()> {
        let mut last = Instant::now();
        let mut wait = Duration::ZERO;
        let mut lost = false;
        loop {
            match commands.recv_timeout(wait) {
                Ok(Command::Volume(v)) => self.apply(Command::Volume(v))?,
                Ok(cmd) => {
                    let previous = self.position();
                    if self.apply(cmd).is_err() {
                        // Restore decoder, filter and queue at the last known position.
                        self.reset(previous, self.speed)?;
                        self.playing = false;
                        send(Event::SeekFailed {
                            serial: self.serial,
                            frame: self.start,
                        });
                        continue;
                    }
                    send(Event::Progress {
                        serial: self.serial,
                        frame: self.position(),
                        ended: false,
                    });
                }
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
                Err(RecvTimeoutError::Timeout) => {}
            }
            if self.output.failed() {
                if !lost {
                    send(Event::DeviceLost(true));
                    lost = true;
                }
                if let Ok(output) = Output::open() {
                    let at = self.position();
                    self.output = output;
                    self.output.volume(self.volume);
                    self.reset(at, self.speed)?;
                    self.output.set_playing(self.playing);
                    lost = false;
                    send(Event::DeviceLost(false));
                } else {
                    wait = Duration::from_millis(500);
                    continue;
                }
            }
            if !self.playing {
                wait = Duration::from_millis(500);
                continue;
            }
            let filled = self.pump()?;
            let ended = self.eof && self.output.queued() == 0;
            if ended || last.elapsed() >= Duration::from_millis(16) {
                send(Event::Progress {
                    serial: self.serial,
                    frame: self.position(),
                    ended,
                });
                last = Instant::now();
            }
            if ended {
                self.playing = false;
                self.output.set_playing(false);
            }
            wait = if filled {
                Duration::ZERO
            } else {
                Duration::from_millis(4)
            };
        }
    }
}

pub fn play(
    path: &Path,
    commands: Receiver<Command>,
    volume: u32,
    speed: f64,
    send: impl Fn(Event),
) {
    let run = || -> Result<()> {
        let mut tags = Tags::default();
        let source = Source::open(path, Some(&mut tags))?;
        send(Event::Opened(source.info, tags));
        let mut player = Player::open(source, volume, speed)?;
        send(Event::OutputReady);
        player.run(commands, &send)
    };
    if let Err(e) = run() {
        send(Event::Error(e.to_string()));
    }
}
