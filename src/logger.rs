use crate::{I18n, Player, settings};
use slint::ComponentHandle;
use std::{
    fs::{self, File},
    io::{self, Write},
    sync::mpsc::{self, Sender},
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Entry {
    track: u64,
    stage: &'static str,
    elapsed: Duration,
    queued: Duration,
}

pub struct Logger {
    tx: Sender<Entry>,
    worker: JoinHandle<()>,
}

impl Logger {
    pub fn start(ui: slint::Weak<Player>) -> io::Result<Self> {
        let dir = settings::data_dir()?.join("logs");
        fs::create_dir_all(&dir)?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_millis();
        let mut file = File::create_new(dir.join(format!("{stamp}-{}.log", std::process::id())))?;
        writeln!(
            file,
            "Rusty Potato Player {} started_unix_ms={stamp}",
            env!("CARGO_PKG_VERSION")
        )?;
        let (tx, rx) = mpsc::channel::<Entry>();
        let worker = thread::Builder::new().name("log".into()).spawn(move || {
            for entry in rx {
                if writeln!(
                    file,
                    "track={} {} elapsed_ms={:.2} ui_wait_ms={:.2}",
                    entry.track,
                    entry.stage,
                    entry.elapsed.as_secs_f64() * 1000.,
                    entry.queued.as_secs_f64() * 1000.
                )
                .is_err()
                {
                    let _ = ui.upgrade_in_event_loop(|ui| {
                        let msg = ui.global::<I18n>().get_notice_log_write_failed();
                        ui.set_notice(msg);
                    });
                    break;
                }
            }
        })?;
        Ok(Self { tx, worker })
    }

    pub fn mark(&self, track: u64, stage: &'static str, start: Instant, when: Instant) {
        let _ = self.tx.send(Entry {
            track,
            stage,
            elapsed: when.saturating_duration_since(start),
            queued: when.elapsed(),
        });
    }

    pub fn close(self) {
        drop(self.tx);
        let _ = self.worker.join();
    }
}
