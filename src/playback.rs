#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoopRange {
    pub start: u64,
    pub end: u64,
}

impl LoopRange {
    pub fn new(start: u64, end: u64, frames: u64) -> Option<Self> {
        (start < end && end <= frames).then_some(Self { start, end })
    }

    pub fn limit(self, frame: u64) -> u64 {
        frame.clamp(self.start, self.end - 1)
    }

    pub fn advance(self, from: u64, frames: u64) -> u64 {
        self.start + (from - self.start + frames) % (self.end - self.start)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Off,
    Track,
    Start(u64),
    Range(LoopRange, bool),
}

impl Repeat {
    pub fn active(self) -> Option<LoopRange> {
        match self {
            Self::Range(range, true) => Some(range),
            _ => None,
        }
    }

    pub fn limit(self, at: u64) -> u64 {
        self.active().map_or(at, |range| range.limit(at))
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Range(range, enabled) => Self::Range(range, !enabled),
            Self::Track => Self::Off,
            _ => Self::Track,
        }
    }
}

#[derive(Default)]
pub struct Transport {
    pub serial: u64,
    pub frame: u64,
    pub playing: bool,
    pub ended: bool,
    pub scrubbing: bool,
}

impl Transport {
    pub fn request(&mut self, at: Option<u64>, playing: bool) {
        self.serial += 1;
        self.playing = playing;
        self.scrubbing = false;
        if let Some(frame) = at {
            self.frame = frame;
            self.ended = false;
        }
    }

    pub fn update(&mut self, serial: u64, frame: u64, ended: bool) -> bool {
        if self.serial != serial || self.scrubbing {
            return false;
        }
        self.frame = frame;
        self.ended = ended;
        if ended {
            self.playing = false;
        }
        true
    }
}

pub fn time(seconds: u64, long: bool) -> String {
    if long {
        format!(
            "{:02}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loop_seeks_clamp_but_playback_wraps() {
        let rate = 48_000;
        let range = LoopRange::new(10 * rate, 15 * rate, 20 * rate).unwrap();
        let repeat = Repeat::Range(range, true);
        for (seconds, expected) in [
            (8, range.start),
            (12, 12 * rate),
            (15, range.end - 1),
            (20, range.end - 1),
        ] {
            assert_eq!(repeat.limit(seconds * rate), expected);
        }
        assert_eq!(range.advance(range.end - 1, 1), range.start);
        assert_eq!(range.advance(12 * rate, 11 * rate), 13 * rate);
        assert_eq!(repeat.toggle().limit(0), 0);
        assert_eq!(repeat.toggle().toggle(), repeat);
        assert_eq!(Repeat::Off.toggle(), Repeat::Track);
        assert_eq!(Repeat::Track.toggle(), Repeat::Off);
    }

    #[test]
    fn loop_must_fit_in_track_and_have_at_least_one_frame() {
        for (a, b) in [(5, 5), (5, 4), (0, 11)] {
            assert!(LoopRange::new(a, b, 10).is_none());
        }
        let last = LoopRange::new(9, 10, 10).unwrap();
        assert_eq!(last.advance(9, 9000), 9);
    }

    #[test]
    fn stop_supersedes_pending_seek() {
        let mut t = Transport::default();
        t.request(Some(32000), true);
        t.request(Some(0), false);
        assert!(!t.update(1, 32000, false));
        assert_eq!(t.frame, 0);
        assert!(!t.playing);
    }
    #[test]
    fn pause_survives_seek() {
        let mut t = Transport {
            scrubbing: true,
            ..Default::default()
        };
        assert!(!t.update(0, 20, false));
        t.request(Some(500), false);
        assert!(t.update(1, 500, false));
        assert!(!t.playing);
    }
}
