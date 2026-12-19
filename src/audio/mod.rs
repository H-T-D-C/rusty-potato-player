pub mod decoder;
pub mod normalize;
mod output;
mod resampler;

pub use output::{
    DEFAULT_DEVICE, DeviceEntry, DeviceLabels, DeviceWatcher, list_devices, menu_entries,
};

use crate::playback::LoopRange;
use decoder::{Info, Result, Source, Tags};
use output::{DeviceAction, Output};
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
    Normalize(f32),
    SetDevice(String),
    SystemDeviceChanged,
}

pub enum Event {
    Opened(Info, Tags),
    OutputReady(bool),
    Progress {
        serial: u64,
        frame: u64,
        ended: bool,
    },
    DeviceLost(bool),
    DeviceFallback,
    DeviceSelected,
    DeviceRestored,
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
    normalization: f32,
    range: Option<LoopRange>,
    preferred_device: String,
    fell_back: bool,
}

impl Player {
    fn open(
        source: Source,
        volume: u32,
        speed: f64,
        device: &str,
        normalization: f32,
    ) -> Result<(Self, bool)> {
        let (output, fell_back) = Output::open(device)?;
        output.volume(volume);
        output.normalize(normalization);
        let converter = Converter::new(source.info.rate, output.rate, speed)?;
        output.set_playing(true);
        Ok((
            Self {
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
                normalization,
                range: None,
                preferred_device: device.to_owned(),
                fell_back,
            },
            fell_back,
        ))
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
            Command::Normalize(gain) => {
                self.normalization = gain;
                self.output.normalize(gain);
            }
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
                    let prev_range = self.range;
                    self.range = range;
                    if let Err(err) = self.reset(at, speed) {
                        self.range = prev_range;
                        return Err(err);
                    }
                }
                self.playing = playing;
                self.output.set_playing(playing);
            }
            Command::SetDevice(_) | Command::SystemDeviceChanged => {}
        }
        Ok(())
    }

    fn swap_output(&mut self, output: Output) -> Result<()> {
        let at = self.position();
        let was_eof = self.eof;
        self.output.set_playing(false);
        self.output = output;
        self.output.volume(self.volume);
        self.output.normalize(self.normalization);
        self.reset(at, self.speed)?;
        self.eof = was_eof;
        self.output.set_playing(self.playing);
        Ok(())
    }

    fn reconcile_device(&mut self, send: &impl Fn(Event)) -> Result<bool> {
        let default_name = output::default_device_name();
        let preferred_available = self.fell_back
            && self.preferred_device != DEFAULT_DEVICE
            && output::has_device(&self.preferred_device);
        match output::reconcile_action(
            &self.preferred_device,
            &self.output.device_name,
            self.fell_back,
            default_name.as_deref(),
            preferred_available,
        ) {
            DeviceAction::None => Ok(false),
            DeviceAction::SwitchToPreferred => match Output::open(&self.preferred_device) {
                Ok((output, false)) => {
                    self.swap_output(output)?;
                    self.fell_back = false;
                    send(Event::DeviceRestored);
                    Ok(false)
                }
                Ok((_, true)) | Err(_) => Ok(true),
            },
            DeviceAction::SwitchToDefault => match Output::open_default() {
                Ok(output) => {
                    self.swap_output(output)?;
                    send(Event::DeviceLost(false));
                    Ok(false)
                }
                Err(_) => Ok(true),
            },
        }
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
        let mut recheck_at: Option<Instant> = None;
        let mut recheck_left = 0u8;
        loop {
            let timeout = match recheck_at {
                Some(deadline) => wait.min(deadline.saturating_duration_since(Instant::now())),
                None => wait,
            };
            match commands.recv_timeout(timeout) {
                Ok(cmd @ (Command::Volume(_) | Command::Normalize(_))) => self.apply(cmd)?,
                Ok(Command::SetDevice(target)) => {
                    self.preferred_device = target.clone();
                    recheck_at = None;
                    recheck_left = 0;
                    match Output::open(&target) {
                        Ok((output, fell_back)) => {
                            self.swap_output(output)?;
                            self.fell_back = fell_back;
                            lost = false;
                            if fell_back {
                                send(Event::DeviceFallback);
                            } else {
                                send(Event::DeviceSelected);
                            }
                        }
                        Err(_) => {
                            if !lost {
                                send(Event::DeviceLost(true));
                                lost = true;
                            }
                        }
                    }
                }
                Ok(Command::SystemDeviceChanged) => {
                    if !lost && !self.output.failed() {
                        if self.reconcile_device(send)? {
                            recheck_left = 4;
                            recheck_at = Some(Instant::now() + Duration::from_millis(250));
                        } else {
                            recheck_left = 0;
                            recheck_at = None;
                        }
                    }
                }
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
            if let Some(deadline) = recheck_at
                && Instant::now() >= deadline
            {
                if !lost && !self.output.failed() && self.reconcile_device(send)? {
                    recheck_left = recheck_left.saturating_sub(1);
                    recheck_at =
                        (recheck_left > 0).then(|| Instant::now() + Duration::from_millis(250));
                } else {
                    recheck_left = 0;
                    recheck_at = None;
                }
            }
            if lost || self.output.failed() {
                let was_lost = lost;
                if !lost {
                    send(Event::DeviceLost(true));
                    lost = true;
                }
                let reopened = if !was_lost && self.output.failed() {
                    Output::open_default()
                        .map(|output| (output, self.preferred_device != DEFAULT_DEVICE))
                } else {
                    Output::open(&self.preferred_device)
                };
                if let Ok((output, fell_back)) = reopened {
                    self.swap_output(output)?;
                    self.fell_back = fell_back;
                    lost = false;
                    recheck_left = 0;
                    recheck_at = None;
                    if fell_back || self.preferred_device == DEFAULT_DEVICE {
                        send(Event::DeviceLost(false));
                    } else {
                        send(Event::DeviceRestored);
                    }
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
    device: &str,
    cached_gain: Option<f32>,
    send: impl Fn(Event),
) {
    let run = || -> Result<()> {
        let mut tags = Tags::default();
        let source = Source::open(path, Some(&mut tags))?;
        send(Event::Opened(source.info, tags));
        let (mut player, fell_back) =
            Player::open(source, volume, speed, device, cached_gain.unwrap_or(1.))?;
        send(Event::OutputReady(cached_gain.is_some()));
        if fell_back {
            send(Event::DeviceFallback);
        }
        player.run(commands, &send)
    };
    if let Err(e) = run() {
        send(Event::Error(e.to_string()));
    }
}
