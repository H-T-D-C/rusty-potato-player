use crate::{
    Player,
    audio::{self, Command, Event, decoder::Info},
    playback::{Transport, time},
    waveform::{self, Images, View},
};
use slint::{
    ComponentHandle, Image,
    winit_030::{WinitWindowAccessor, winit::window::ResizeDirection},
};
use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::mpsc::{self, Sender},
    thread::{self, JoinHandle},
};

enum Update {
    Player(u64, Event),
    Wave(u64, Images),
    WaveError(u64),
}

struct App {
    updates: Sender<Update>,
    path: PathBuf,
    track: u64,
    wave_id: u64,
    audio: Option<Sender<Command>>,
    wave: Option<Sender<View>>,
    workers: Vec<JoinHandle<()>>,
    info: Option<Info>,
    state: Transport,
    view: View,
    speed: i32,
}

fn notify(ui: &slint::Weak<Player>, tx: &Sender<Update>, event: Update) {
    if tx.send(event).is_ok() {
        let _ = ui.upgrade_in_event_loop(|window| window.invoke_wake());
    }
}

fn volume(ui: &Player) -> u32 {
    if ui.get_muted() {
        0
    } else {
        ui.get_volume() as u32
    }
}

impl App {
    fn open(&mut self, ui: &Player, path: PathBuf) {
        self.audio = None;
        self.clear_wave(ui);
        self.workers.retain(|t| !t.is_finished());
        self.track += 1;
        self.info = None;
        self.path = path.clone();
        self.state = Transport {
            playing: true,
            ..Default::default()
        };
        self.view = View::default();
        ui.set_start(0.);
        ui.set_span(1.);
        ui.set_track(
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .as_ref()
                .into(),
        );
        ui.set_ready(false);
        ui.set_playing(false);
        ui.set_position(0.);
        ui.set_elapsed("00:00".into());
        ui.set_duration("00:00".into());
        ui.set_info("読み込み中…".into());
        ui.set_notice("".into());
        let (tx, rx) = mpsc::channel();
        self.audio = Some(tx);
        let id = self.track;
        let updates = self.updates.clone();
        let gain = volume(ui);
        let speed = self.speed as f64 / 100.;
        let weak = ui.as_weak();
        self.workers.push(thread::spawn(move || {
            audio::play(&path, rx, gain, speed, |msg| {
                notify(&weak, &updates, Update::Player(id, msg))
            });
        }));
    }

    fn clear_wave(&mut self, ui: &Player) {
        self.wave = None;
        self.wave_id += 1;
        ui.set_waveform(Image::default());
        ui.set_overview(Image::default());
        ui.set_wave_status("".into());
    }

    fn start_wave(&mut self, ui: &Player) {
        if !ui.get_waves() || self.info.is_none() {
            return;
        }
        ui.set_wave_status("波形を解析中…".into());
        let id = self.wave_id;
        let path = self.path.clone();
        let updates = self.updates.clone();
        let weak = ui.as_weak();
        let (tx, rx) = mpsc::channel();
        self.wave = Some(tx);
        self.refresh(ui);
        self.workers.push(thread::spawn(move || {
            if waveform::analyze(&path, rx, |images| {
                notify(&weak, &updates, Update::Wave(id, images))
            })
            .is_err()
            {
                notify(&weak, &updates, Update::WaveError(id));
            }
        }));
    }

    fn refresh(&mut self, ui: &Player) {
        let Some(info) = self.info else {
            return;
        };
        self.view.width = (ui.get_plot_width() * ui.window().scale_factor())
            .round()
            .clamp(1., 16384.) as usize;
        ui.set_start(self.view.start as f32);
        ui.set_span(self.view.span as f32);
        ui.set_range_label(
            format!(
                "表示範囲: {:.2} 秒",
                self.view.span * info.frames as f64 / info.rate as f64
            )
            .into(),
        );
        if let Some(tx) = &self.wave {
            let _ = tx.send(self.view);
        }
    }

    fn display(&mut self, ui: &Player, frame: u64, follow: bool) {
        let Some(info) = self.info else {
            return;
        };
        let p = frame as f64 / info.frames as f64;
        ui.set_position(p as f32);
        let label = time(frame / info.rate as u64, ui.get_long_track());
        if ui.get_elapsed().as_str() != label {
            ui.set_elapsed(label.into());
        }
        if follow {
            let prev = self.view.start;
            self.view.follow(p);
            if self.view.start != prev {
                self.refresh(ui);
            }
        }
    }

    fn update(&mut self, ui: &Player, msg: Update) {
        match msg {
            Update::Player(id, event) if id == self.track => match event {
                Event::Opened(info) => {
                    self.info = Some(info);
                    let seconds = info.frames / info.rate as u64;
                    ui.set_long_track(seconds >= 3600);
                    ui.set_duration(time(seconds, ui.get_long_track()).into());
                    ui.set_ready(true);
                    ui.set_playing(true);
                    ui.set_info(
                        format!(
                            "{}Hz | {}",
                            info.rate,
                            if info.channels == 1 { "Mono" } else { "Stereo" }
                        )
                        .into(),
                    );
                    self.start_wave(ui);
                }
                Event::Progress {
                    serial,
                    frame,
                    ended,
                } => {
                    let prev = ui.get_position();
                    let follow = prev >= ui.get_start() && prev < ui.get_start() + ui.get_span();
                    if !self.state.update(serial, frame, ended) {
                        return;
                    }
                    if ended && ui.get_looping() {
                        self.transport(ui, Some(0), true);
                    } else {
                        ui.set_playing(self.state.playing);
                        self.display(ui, frame, follow);
                    }
                }
                Event::SeekFailed { serial, frame } => {
                    if self.state.update(serial, frame, false) {
                        self.state.playing = false;
                        ui.set_playing(false);
                        self.display(ui, frame, true);
                        ui.set_notice("指定位置へ移動できませんでした".into());
                    }
                }
                Event::Error(text) => {
                    ui.set_ready(false);
                    ui.set_playing(false);
                    self.state.playing = false;
                    self.audio = None;
                    if self.info.is_none() {
                        ui.set_info("".into());
                    }
                    ui.set_notice(format!("再生できません。{text}").into());
                }
                Event::DeviceLost(lost) => ui.set_notice(
                    if lost {
                        "出力機器を再接続しています…"
                    } else {
                        "既定の出力に切り替えました"
                    }
                    .into(),
                ),
            },
            Update::Wave(id, img) if id == self.wave_id => {
                if let Some(mini) = img.mini {
                    ui.set_overview(Image::from_rgb8(mini));
                }
                if self.view == img.view {
                    ui.set_waveform(Image::from_rgb8(img.main));
                    ui.set_wave_status(if img.complete { "" } else { "解析中…" }.into());
                }
            }
            Update::WaveError(id) if id == self.wave_id => {
                ui.set_wave_status("波形を表示できません".into())
            }
            _ => {}
        }
    }

    fn send(&self, command: Command) {
        if let Some(tx) = &self.audio {
            let _ = tx.send(command);
        }
    }

    fn transport(&mut self, ui: &Player, seek: Option<u64>, playing: bool) {
        if !ui.get_ready() {
            return;
        }
        self.state.request(seek, playing);
        ui.set_playing(playing);
        if let Some(at) = seek {
            self.display(ui, at, true);
        }
        self.send(Command::Transport {
            serial: self.state.serial,
            seek,
            playing,
            speed: self.speed as f64 / 100.,
        });
    }

    fn scrub(&mut self, ui: &Player, fraction: f32, done: bool) {
        let Some(info) = self.info else {
            return;
        };
        let at = ((fraction as f64 * info.frames as f64).round() as u64).min(info.frames - 1);
        if done {
            if self.state.scrubbing {
                self.transport(ui, Some(at), self.state.playing);
            }
        } else {
            if !self.state.scrubbing {
                self.state.scrubbing = true;
                self.send(Command::Transport {
                    serial: self.state.serial,
                    seek: None,
                    playing: false,
                    speed: self.speed as f64 / 100.,
                });
            }
            self.display(ui, at, false);
        }
    }

    fn action(&mut self, ui: &Player, cmd: &str) {
        let playing = self.state.playing;
        match cmd {
            "play" => self.transport(ui, self.state.ended.then_some(0), !playing),
            "stop" => self.transport(ui, Some(0), false),
            "home" => self.transport(ui, Some(0), playing),
            "back" | "forward" => {
                if let Some(info) = self.info {
                    let step = info.rate as u64 * 5;
                    let target = if cmd == "back" {
                        self.state.frame.saturating_sub(step)
                    } else {
                        (self.state.frame + step).min(info.frames - 1)
                    };
                    self.transport(ui, Some(target), playing);
                }
            }
            "loop" => ui.set_looping(!ui.get_looping()),
            "volume-up" | "volume-down" | "louder" | "quieter" | "mute" => {
                if cmd == "mute" {
                    ui.set_muted(!ui.get_muted());
                } else {
                    let delta = match cmd {
                        "volume-up" => 1,
                        "volume-down" => -1,
                        "louder" => 5,
                        _ => -5,
                    };
                    ui.set_volume((ui.get_volume() + delta).clamp(0, 100));
                    ui.set_muted(false);
                }
                self.send(Command::Volume(volume(ui)));
            }
            "faster" | "slower" | "normal" => {
                self.speed = match cmd {
                    "faster" => self.speed + 5,
                    "slower" => self.speed - 5,
                    _ => 100,
                }
                .clamp(25, 200);
                ui.set_speed_label(format!("{:.2}x", self.speed as f64 / 100.).into());
                self.transport(ui, None, playing);
            }
            "waves" => {
                ui.set_waves(!ui.get_waves());
                if ui.get_waves() {
                    self.start_wave(ui);
                } else {
                    self.clear_wave(ui);
                }
            }
            "zoom-in" | "zoom-out" | "full" | "left" | "right" => {
                if let Some(info) = self.info {
                    let seconds = info.frames as f64 / info.rate as f64;
                    match cmd {
                        "left" | "right" => {
                            let delta = if cmd == "left" { -0.2 } else { 0.2 };
                            self.view.start =
                                (self.view.start + delta / seconds).clamp(0., 1. - self.view.span);
                        }
                        _ => self.view.zoom(
                            match cmd {
                                "zoom-in" => 0.5,
                                "zoom-out" => 2.,
                                _ => seconds.max(1.),
                            },
                            seconds,
                        ),
                    }
                    self.refresh(ui);
                }
            }
            _ => {}
        }
    }
}

pub fn run(path: Option<PathBuf>) -> Result<(), slint::PlatformError> {
    let ui = Player::new()?;
    let (updates, rx) = mpsc::channel();
    let app = Rc::new(RefCell::new(App {
        updates,
        path: PathBuf::new(),
        track: 0,
        wave_id: 0,
        audio: None,
        wave: None,
        workers: vec![],
        info: None,
        state: Transport::default(),
        view: View::default(),
        speed: 100,
    }));
    let state = app.clone();
    let weak = ui.as_weak();
    ui.on_wake(move || {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        for msg in rx.try_iter() {
            state.borrow_mut().update(&ui, msg);
        }
    });
    let state = app.clone();
    let weak = ui.as_weak();
    ui.on_action(move |cmd| {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        match cmd.as_str() {
            "open" => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("音声ファイル", &["wav", "mp3", "flac", "ogg"])
                    .pick_file()
                {
                    state.borrow_mut().open(&ui, path);
                }
            }
            "exit" => {
                let _ = ui.hide();
            }
            "minimize" => ui.window().set_minimized(true),
            "maximize" => ui.window().set_maximized(!ui.window().is_maximized()),
            "move" | "resize" => {
                ui.window().with_winit_window(|window| {
                    let _ = if cmd == "move" {
                        window.drag_window()
                    } else {
                        window.drag_resize_window(ResizeDirection::SouthEast)
                    };
                });
            }
            "about" => {
                rfd::MessageDialog::new()
                    .set_title("Rusty Potato Player")
                    .set_description(concat!(
                        "Rusty Potato Player ",
                        env!("CARGO_PKG_VERSION"),
                        "\nRust + Slint"
                    ))
                    .show();
            }
            _ => state.borrow_mut().action(&ui, &cmd),
        }
    });
    let state = app.clone();
    let weak = ui.as_weak();
    ui.on_refresh(move || {
        if let (Some(ui), Ok(mut app)) = (weak.upgrade(), state.try_borrow_mut()) {
            app.refresh(&ui);
        }
    });
    let state = app.clone();
    let weak = ui.as_weak();
    ui.on_scrub(move |pos, done| {
        if let Some(ui) = weak.upgrade() {
            state.borrow_mut().scrub(&ui, pos, done);
        }
    });
    let weak = ui.as_weak();
    ui.on_scroll(move |delta, zoom| {
        if let Some(ui) = weak.upgrade() {
            ui.invoke_action(
                match (delta > 0, zoom) {
                    (true, true) => "zoom-in",
                    (false, true) => "zoom-out",
                    (true, false) => "left",
                    _ => "right",
                }
                .into(),
            );
        }
    });
    let state = app.clone();
    let weak = ui.as_weak();
    ui.on_gain(move |value| {
        if let Some(ui) = weak.upgrade() {
            ui.set_muted(false);
            ui.set_volume((100. * value).round() as i32);
            state.borrow().send(Command::Volume(volume(&ui)));
        }
    });
    ui.show()?;
    if let Some(path) = path {
        app.borrow_mut().open(&ui, path);
    }
    let result = slint::run_event_loop();
    let mut app = app.borrow_mut();
    app.audio = None;
    app.wave = None;
    for worker in app.workers.drain(..) {
        let _ = worker.join();
    }
    result
}
