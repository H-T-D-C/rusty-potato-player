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
