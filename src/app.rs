use crate::{
    I18n, Player, SettingsWindow, Theme,
    audio::{self, Command, DeviceEntry, Event, decoder::Info},
    dialog::{self, AUDIO_EXTENSIONS},
    hotkeys::{ACTIONS, Hotkeys, capture_binding},
    i18n::{I18nManager, LanguageOption},
    logger::Logger,
    personalization::{self, CustomTheme},
    playback::{LoopRange, Repeat, Transport, position_fraction, position_frame, step_frame, time},
    recent::{MAX_LIMIT, Recent},
    settings::{self, Settings, ThemeMode},
    waveform::{self, Images, View, cache::CacheConfig},
};
use slint::{
    ComponentHandle, Image, Model, ModelRc, SharedString, Timer, TimerMode, VecModel,
    winit_030::{
        EventResult, WinitWindowAccessor,
        winit::{
            dpi::LogicalSize,
            event::WindowEvent,
            window::{Fullscreen, ResizeDirection, Theme as WinitTheme, WindowLevel},
        },
    },
};
use std::{
    cell::{Cell, RefCell},
    fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const MIN_WIDTH: f64 = 500.;
const COMPACT_HEIGHT: f64 = 160.;
const MENU_FADE_IN_DELAY: Duration = Duration::from_millis(60);
const MENU_FADE_IN_TOTAL: Duration = Duration::from_millis(200);
const MENU_FADE_OUT_DURATION: Duration = Duration::from_millis(500);
const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
const ZOOM_PLAYHEAD_ANCHOR: f64 = 0.25;

fn file_extension_label(path: &Path) -> String {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(str::trim)
        .filter(|ext| !ext.is_empty())
        .map(|ext| ext.to_ascii_uppercase())
        .unwrap_or_default()
}

fn explorer_select_arg(path: &Path) -> String {
    let cleaned = path.to_string_lossy().replace('"', "");
    format!("/select,\"{cleaned}\"")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuAnim {
    Idle,
    FadeIn { target: i32, started: Instant },
    FadeOut { started: Instant },
}

fn menu_fade_in_opacity(elapsed: Duration) -> Option<f32> {
    if elapsed >= MENU_FADE_IN_TOTAL {
        None
    } else if elapsed <= MENU_FADE_IN_DELAY {
        Some(0.0)
    } else {
        let fade_elapsed = (elapsed - MENU_FADE_IN_DELAY).as_secs_f32();
        let fade_span = (MENU_FADE_IN_TOTAL - MENU_FADE_IN_DELAY).as_secs_f32();
        Some((fade_elapsed / fade_span).clamp(0.0, 1.0))
    }
}

fn menu_fade_out_opacity(elapsed: Duration) -> Option<f32> {
    if elapsed >= MENU_FADE_OUT_DURATION {
        None
    } else {
        Some((1.0 - elapsed.as_secs_f32() / MENU_FADE_OUT_DURATION.as_secs_f32()).clamp(0.0, 1.0))
    }
}

fn resize_direction(cmd: &str) -> Option<ResizeDirection> {
    Some(match cmd {
        "resize-n" => ResizeDirection::North,
        "resize-s" => ResizeDirection::South,
        "resize-e" => ResizeDirection::East,
        "resize-w" => ResizeDirection::West,
        "resize-nw" => ResizeDirection::NorthWest,
        "resize-ne" => ResizeDirection::NorthEast,
        "resize-sw" => ResizeDirection::SouthWest,
        "resize-se" | "resize" => ResizeDirection::SouthEast,
        _ => return None,
    })
}

fn base_window_height(waves: bool, minimap_visible: bool, minimap_height: i32) -> f64 {
    if !waves {
        COMPACT_HEIGHT
    } else if minimap_visible {
        198. + minimap_height as f64
    } else {
        196.
    }
}

fn resized_minimap_height(current: f64, previous_min: f64, new_min: f64) -> f64 {
    // Allow for rounding to physical pixels on fractional DPI scales.
    if current <= previous_min + 0.5 {
        new_min
    } else {
        current.max(new_min)
    }
}

fn toggle_window_height(
    waves_after: bool,
    current_height: f64,
    full_min_height: f64,
    expanded_height: &mut Option<f64>,
) -> f64 {
    if waves_after {
        expanded_height
            .unwrap_or(full_min_height)
            .max(current_height)
            .max(full_min_height)
    } else {
        *expanded_height = Some(current_height.max(full_min_height));
        COMPACT_HEIGHT
    }
}

// Windows sends a hover batch followed by a drop event for each file.
fn dropped_track<'a>(event: &'a WindowEvent, accepted: &mut bool) -> Option<&'a Path> {
    match event {
        WindowEvent::HoveredFile(_) | WindowEvent::HoveredFileCancelled => *accepted = false,
        WindowEvent::DroppedFile(path) if !*accepted => {
            let ext = path.extension()?.to_str()?;
            if AUDIO_EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext)) {
                *accepted = true;
                return Some(path);
            }
        }
        _ => {}
    }
    None
}

enum Update {
    Player(u64, Event, Instant),
    Wave(u64, Images, Instant),
    WaveError(u64),
    Normalized(u64, u64, f32),
    SystemDeviceChanged,
    LoopWaitExpired(u64, u64),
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
    repeat: Repeat,
    view: View,
    minimap_anchor: Option<(i32, f64, f64, f64)>,
    speed: i32,
    preferred_device: String,
    device_fallback: bool,
    device_entries: Vec<DeviceEntry>,
    device_watcher: Option<audio::DeviceWatcher>,
    prefs: Settings,
    recent: Option<Recent>,
    cache_epoch: Arc<AtomicU64>,
    expanded_height: Option<f64>,
    normalization_id: Arc<AtomicU64>,
    output_ready: bool,
    size_locked: bool,
    os_light: bool,
    installed_fonts: Option<std::collections::BTreeSet<String>>,
    i18n: I18nManager,
    settings_win: Option<SettingsWindow>,
    settings_devices: Vec<DeviceEntry>,
    settings_languages: Vec<LanguageOption>,
    saved_settings: Settings,
    settings_broken: bool,
    logger: Option<Logger>,
    opened: Instant,
    audio_started: bool,
    wave_complete: bool,
    picking: bool,
    loop_wait_timer: Timer,
    loop_wait_token: u64,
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
    fn recent(&mut self) -> std::io::Result<&mut Recent> {
        if self.recent.is_none() {
            self.recent = Some(Recent::load()?);
        }
        Ok(self.recent.as_mut().unwrap())
    }

    fn refresh_recent(&mut self, ui: &Player) {
        let limit = self.prefs.recent_limit as usize;
        let rows: Vec<crate::RecentEntry> = match self.recent() {
            Ok(history) => {
                ui.set_recent_message("".into());
                history
                    .paths()
                    .iter()
                    .take(limit)
                    .map(|path| crate::RecentEntry {
                        name: path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .as_ref()
                            .into(),
                        path: path.to_string_lossy().as_ref().into(),
                    })
                    .collect()
            }
            Err(_) => {
                ui.set_recent_message(self.i18n.tr("status.recent_load_failed").into());
                Vec::new()
            }
        };
        ui.set_recent_entries(ModelRc::new(VecModel::from(rows)));
    }

    fn open_recent(&mut self, ui: &Player, index: usize) {
        let Some(path) = self
            .recent
            .as_ref()
            .and_then(|history| history.paths().get(index))
            .cloned()
        else {
            return;
        };
        if !path.is_file() {
            ui.set_recent_message(self.i18n.tr("status.recent_file_missing").into());
            return;
        }
        ui.invoke_menu_close_now();
        self.open(ui, path, "open_recent");
    }

    fn remove_recent(&mut self, ui: &Player, index: usize) {
        if self
            .recent()
            .and_then(|history| history.remove(index))
            .is_ok()
        {
            self.refresh_recent(ui);
        } else {
            ui.set_recent_message(self.i18n.tr("status.recent_save_failed").into());
        }
    }

    fn current_settings(&self, ui: &Player) -> Settings {
        Settings {
            output_device: self.preferred_device.clone(),
            volume: ui.get_volume(),
            muted: ui.get_muted(),
            speed: self.speed,
            loop_track: self.repeat == Repeat::Track,
            waves: ui.get_waves(),
            range_percent: ui.get_range_percent(),
            logging: ui.get_logging(),
            ..self.prefs.clone()
        }
    }

    fn cache_config(&self) -> Option<CacheConfig> {
        let dir = waveform::cache::cache_dir().ok()?;
        Some(CacheConfig {
            dir,
            enabled: self.prefs.cache_enabled,
            threshold: Duration::from_millis(self.prefs.cache_threshold_ms as u64),
            limit_bytes: self.prefs.cache_limit_bytes,
        })
    }

    fn cache_usage_label(&self) -> String {
        let usage = waveform::cache::cache_dir()
            .and_then(|dir| waveform::cache::usage(&dir))
            .unwrap_or_default();
        let count = usage.files.to_string();
        let size = waveform::cache::format_bytes(usage.bytes);
        self.i18n.fmt(
            "settings.cache_usage",
            &[("count", &count), ("size", &size)],
        )
    }

    fn clear_waveform_cache_message(&self) -> Result<String, String> {
        let dir = waveform::cache::cache_dir()
            .map_err(|_| self.i18n.tr("status.cache_dir_failed").to_owned())?;
        match waveform::cache::clear(&dir, &self.cache_epoch) {
            Ok(report) if report.removed_files == 0 => {
                Ok(self.i18n.tr("status.cache_none").to_owned())
            }
            Ok(report) => {
                let count = report.removed_files.to_string();
                let size = waveform::cache::format_bytes(report.removed_bytes);
                Ok(self.i18n.fmt(
                    "status.cache_cleared",
                    &[("count", &count), ("size", &size)],
                ))
            }
            Err(_) => Err(self.i18n.tr("status.cache_clear_failed").to_owned()),
        }
    }

    fn set_waves(&mut self, ui: &Player, waves: bool) {
        if ui.get_waves() == waves {
            return;
        }
        ui.set_waves(waves);
        let full_min_h =
            base_window_height(true, self.prefs.minimap_visible, self.prefs.minimap_height);
        let expanded = &mut self.expanded_height;
        ui.window().with_winit_window(|window| {
            let min_h = if waves { full_min_h } else { COMPACT_HEIGHT };
            window.set_min_inner_size(Some(LogicalSize::new(MIN_WIDTH, min_h)));
            if !window.is_maximized() {
                let scale = window.scale_factor();
                let size = window.inner_size().to_logical::<f64>(scale);
                let next_h = toggle_window_height(waves, size.height, full_min_h, expanded);
                let _ = window.request_inner_size(LogicalSize::new(size.width, next_h));
            }
        });
        if waves {
            self.start_wave(ui);
        } else {
            self.clear_wave(ui);
        }
    }

    fn sync_minimap_layout(&self, ui: &Player, previous: &Settings) {
        let previous_min = base_window_height(
            ui.get_waves(),
            previous.minimap_visible,
            previous.minimap_height,
        );
        let min_h = base_window_height(
            ui.get_waves(),
            self.prefs.minimap_visible,
            self.prefs.minimap_height,
        );
        ui.window().with_winit_window(|window| {
            window.set_min_inner_size(Some(LogicalSize::new(MIN_WIDTH, min_h)));
            if !window.is_maximized() {
                let scale = window.scale_factor();
                let size = window.inner_size().to_logical::<f64>(scale);
                let height = resized_minimap_height(size.height, previous_min, min_h);
                if (height - size.height).abs() > 0.5 {
                    let _ = window.request_inner_size(LogicalSize::new(size.width, height));
                }
            }
        });
    }

    fn refresh_settings_languages(&mut self, win: &SettingsWindow, selected_code: &str) {
        self.i18n.set_language(&self.prefs.language);
        let options = self.i18n.options(selected_code);
        let normalized = crate::i18n::normalize_code(selected_code)
            .unwrap_or_else(|| crate::i18n::SYSTEM_LANGUAGE.to_owned());
        let selected_index = options
            .iter()
            .position(|opt| opt.code == normalized)
            .unwrap_or(0) as i32;
        let labels: Vec<SharedString> = options
            .iter()
            .map(|opt| opt.label.as_str().into())
            .collect();
        self.settings_languages = options;
        win.set_language_labels(ModelRc::new(VecModel::from(labels)));
        win.set_language_index(selected_index);
    }

    fn sync_language(&mut self, ui: &Player) {
        self.i18n.sync_global(&ui.global::<I18n>());
        self.show_repeat(ui);
        if let Some(info) = self.info {
            let seconds = format!(
                "{:.2}",
                self.view.span * info.frames as f64 / info.rate as f64
            );
            ui.set_range_label(
                self.i18n
                    .fmt("player.range_seconds", &[("seconds", &seconds)])
                    .into(),
            );
        }
        ui.invoke_refresh_taskbar(false);
        if let Some(file) = self.i18n.take_load_error_file() {
            ui.set_notice(
                self.i18n
                    .fmt("notice.lang_load_failed", &[("file", &file)])
                    .into(),
            );
        }
        if let Some(win) = self
            .settings_win
            .as_ref()
            .map(ComponentHandle::clone_strong)
        {
            self.i18n.sync_global(&win.global::<I18n>());
            let selected_lang = self.prefs.language.clone();
            self.refresh_settings_languages(&win, &selected_lang);
            let idx = usize::try_from(win.get_device_index()).unwrap_or(0);
            let selected_dev = self
                .settings_devices
                .get(idx)
                .map_or_else(|| self.preferred_device.clone(), |e| e.id.clone());
            self.refresh_settings_devices(&win, &selected_dev);
            let hotkeys = self.prefs.hotkeys.clone();
            fill_hotkey_form(&win, &hotkeys, &self.i18n);
            win.set_cache_usage_text(self.cache_usage_label().into());
            win.set_cache_clear_status("".into());
            win.set_recent_status("".into());
            win.set_tools_status("".into());
        }
    }

    fn refresh_settings_devices(&mut self, win: &SettingsWindow, selected_id: &str) {
        let available = audio::list_devices();
        let mut entries = Vec::with_capacity(available.len() + 2);
        entries.push(DeviceEntry {
            id: audio::DEFAULT_DEVICE.to_owned(),
            label: self.i18n.tr("device.windows_default").to_owned(),
        });
        let mut found = selected_id == audio::DEFAULT_DEVICE;
        for name in available {
            if name == selected_id {
                found = true;
            }
            entries.push(DeviceEntry {
                id: name.clone(),
                label: name,
            });
        }
        if !found {
            entries.push(DeviceEntry {
                id: selected_id.to_owned(),
                label: self
                    .i18n
                    .fmt("device.disconnected", &[("name", selected_id)]),
            });
        }
        let selected_index = entries
            .iter()
            .position(|e| e.id == selected_id)
            .unwrap_or(0) as i32;
        let labels: Vec<SharedString> = entries.iter().map(|e| e.label.as_str().into()).collect();
        self.settings_devices = entries;
        win.set_device_labels(ModelRc::new(VecModel::from(labels)));
        win.set_device_index(selected_index);
    }

    fn is_light(&self) -> bool {
        if self.prefs.theme == ThemeMode::Custom {
            self.prefs
                .custom_theme
                .as_ref()
                .is_some_and(|custom| custom.light)
        } else {
            self.prefs.theme.resolve_light(self.os_light)
        }
    }

    fn sync_theme(&mut self, ui: &Player) {
        let light = self.is_light();
        ui.set_theme_mode(self.prefs.theme.to_index());
        let custom = self
            .prefs
            .custom_theme
            .as_ref()
            .filter(|_| self.prefs.theme == ThemeMode::Custom);
        let colors = custom.map(personalization::wave_colors);
        if !self.prefs.font_family.is_empty() && self.installed_fonts.is_none() {
            self.installed_fonts = Some(personalization::installed_fonts());
        }
        let font = self
            .installed_fonts
            .as_ref()
            .and_then(|fonts| {
                fonts
                    .iter()
                    .find(|name| name.eq_ignore_ascii_case(&self.prefs.font_family))
            })
            .map_or(personalization::DEFAULT_FONT, String::as_str);
        let apply = |theme: Theme<'_>| {
            theme.set_light(light);
            theme.set_light_speaker(custom.map_or(light, personalization::light_background));
            theme.set_font_family(font.into());
            theme.set_font_scale(self.prefs.font_scale as f32 / 100.);
            theme.set_custom_colors(ModelRc::new(VecModel::from(custom.map_or_else(
                Vec::new,
                |palette| {
                    personalization::COLORS
                        .iter()
                        .map(|spec| personalization::color(palette.resolve(spec)))
                        .collect()
                },
            ))));
        };
        apply(ui.global::<Theme>());
        if let Some(settings) = &self.settings_win {
            apply(settings.global::<Theme>());
        }
        if self.view.light != light || self.view.colors != colors {
            self.view.light = light;
            self.view.colors = colors;
            if self.info.is_some() && ui.get_waves() {
                self.refresh(ui);
            }
        }
    }

    fn set_theme_mode(&mut self, ui: &Player, mode: ThemeMode) {
        if self.prefs.theme == mode {
            return;
        }
        if mode == ThemeMode::Custom && self.prefs.custom_theme.is_none() {
            self.prefs.custom_theme = Some(CustomTheme {
                light: self.is_light(),
                ..Default::default()
            });
        }
        self.prefs.theme = mode;
        self.sync_theme(ui);
        if let Some(win) = &self.settings_win {
            win.set_theme_mode(mode.to_index());
            if win.get_custom_base() < 0 {
                personalization::fill_colors(
                    win,
                    self.prefs.custom_theme.as_ref(),
                    self.is_light(),
                );
            }
            self.update_settings_dirty(ui, win);
        }
    }

    fn set_os_theme(&mut self, ui: &Player, os_light: bool) {
        self.os_light = os_light;
        self.sync_theme(ui);
    }

    fn fill_settings_form(&mut self, win: &SettingsWindow, target: &Settings) {
        fill_hotkey_form(win, &target.hotkeys, &self.i18n);
        // General
        self.refresh_settings_languages(win, &target.language);
        win.set_theme_mode(target.theme.to_index());
        win.set_font_choice(target.font_family.as_str().into());
        win.set_font_scale(target.font_scale);
        win.set_font_search("".into());
        self.filter_fonts(win, "");
        personalization::fill_colors(win, target.custom_theme.as_ref(), self.is_light());
        personalization::localize_colors(win, &self.i18n);
        win.set_restore_volume(target.restore_volume);
        win.set_remember_recent(target.remember_recent);
        win.set_recent_limit_text(target.recent_limit.to_string().into());
        win.set_recent_status("".into());
        win.set_restore_speed(target.restore_speed);
        win.set_restore_loop_track(target.restore_loop_track);
        win.set_default_volume_text(target.default_volume.to_string().into());
        // Audio & Playback
        win.set_normalize(target.normalize);
        self.refresh_settings_devices(win, &target.output_device);
        win.set_skip_seconds_text(settings::format_seconds(target.skip_ms).into());
        win.set_nudge_seconds_text(settings::format_seconds(target.nudge_ms).into());
        win.set_volume_step_key_text(target.volume_step_key.to_string().into());
        win.set_volume_step_wheel_text(target.volume_step_wheel.to_string().into());
        win.set_speed_step_text(target.speed_step_percent.to_string().into());
        win.set_loop_wait_text(settings::format_seconds(target.loop_wait_ms).into());
        // Waveform, Minimap & Cache
        win.set_waves(target.waves);
        win.set_min_view_text(settings::format_seconds(target.min_view_ms).into());
        win.set_zoom_factor_text(settings::format_zoom_factor(target.zoom_factor_x100).into());
        win.set_scroll_seconds_text(settings::format_seconds(target.scroll_ms).into());
        win.set_minimap_visible(target.minimap_visible);
        win.set_minimap_height_text(target.minimap_height.to_string().into());
        win.set_cache_enabled(target.cache_enabled);
        win.set_cache_threshold_text(settings::format_seconds(target.cache_threshold_ms).into());
        let (limit_text, limit_unit) = settings::split_cache_limit(target.cache_limit_bytes);
        win.set_cache_limit_text(limit_text.into());
        win.set_cache_limit_unit(limit_unit);
        win.set_cache_usage_text(self.cache_usage_label().into());
        // Logging
        win.set_logging(target.logging);
    }

    fn filter_fonts(&mut self, win: &SettingsWindow, query: &str) {
        let fonts = self
            .installed_fonts
            .get_or_insert_with(personalization::installed_fonts);
        let query = query.trim().to_lowercase();
        let choice = win.get_font_choice();
        let mut names = std::iter::once(self.i18n.tr("settings.font_default").into())
            .chain(
                fonts
                    .iter()
                    .filter(|name| name.to_lowercase().contains(&query))
                    .map(|name| name.as_str().into()),
            )
            .collect::<Vec<SharedString>>();
        let index = personalization::font_index(&mut names, choice);
        win.set_font_options(ModelRc::new(VecModel::from(names)));
        win.set_font_index(index);
    }

    fn reset_settings_section(&mut self, ui: &Player, win: &SettingsWindow, section: &str) {
        let d = Settings::default();
        match section {
            "hotkeys" => fill_hotkey_form(win, &d.hotkeys, &self.i18n),
            "general" => {
                self.refresh_settings_languages(win, &d.language);
                win.set_theme_mode(d.theme.to_index());
                win.set_font_choice("".into());
                win.set_font_scale(100);
                win.set_font_search("".into());
                self.filter_fonts(win, "");
                win.set_restore_volume(d.restore_volume);
                win.set_remember_recent(d.remember_recent);
                win.set_recent_limit_text(d.recent_limit.to_string().into());
                win.set_recent_status("".into());
                win.set_restore_speed(d.restore_speed);
                win.set_restore_loop_track(d.restore_loop_track);
                win.set_default_volume_text(d.default_volume.to_string().into());
            }
            "colors" => personalization::fill_colors(win, None, self.is_light()),
            "playback" => {
                win.set_normalize(d.normalize);
                win.set_skip_seconds_text(settings::format_seconds(d.skip_ms).into());
                win.set_nudge_seconds_text(settings::format_seconds(d.nudge_ms).into());
                win.set_volume_step_key_text(d.volume_step_key.to_string().into());
                win.set_volume_step_wheel_text(d.volume_step_wheel.to_string().into());
                win.set_speed_step_text(d.speed_step_percent.to_string().into());
                win.set_loop_wait_text(settings::format_seconds(d.loop_wait_ms).into());
            }
            "waveform" => {
                win.set_waves(d.waves);
                win.set_min_view_text(settings::format_seconds(d.min_view_ms).into());
                win.set_zoom_factor_text(settings::format_zoom_factor(d.zoom_factor_x100).into());
                win.set_scroll_seconds_text(settings::format_seconds(d.scroll_ms).into());
            }
            "minimap" => {
                win.set_minimap_visible(d.minimap_visible);
                win.set_minimap_height_text(d.minimap_height.to_string().into());
            }
            "cache" => {
                win.set_cache_enabled(d.cache_enabled);
                win.set_cache_threshold_text(settings::format_seconds(d.cache_threshold_ms).into());
                let (limit_text, limit_unit) = settings::split_cache_limit(d.cache_limit_bytes);
                win.set_cache_limit_text(limit_text.into());
                win.set_cache_limit_unit(limit_unit);
            }
            _ => return,
        }
        self.update_settings_dirty(ui, win);
    }

    fn read_settings_form(&self, ui: &Player, win: &SettingsWindow) -> Result<Settings, String> {
        let base = self.current_settings(ui);
        let fmt_err = |e: settings::FormError| self.i18n.format_form_error(&e);
        let lang_idx = usize::try_from(win.get_language_index()).unwrap_or(0);
        let language = self.settings_languages.get(lang_idx).map_or_else(
            || crate::i18n::SYSTEM_LANGUAGE.to_owned(),
            |l| l.code.clone(),
        );
        let default_volume = settings::parse_int_range(
            win.get_default_volume_text().as_str(),
            0,
            100,
            "settings.default_volume",
        )
        .map_err(fmt_err)?;
        let idx = usize::try_from(win.get_device_index()).unwrap_or(0);
        let output_device = self
            .settings_devices
            .get(idx)
            .map_or_else(|| audio::DEFAULT_DEVICE.to_owned(), |e| e.id.clone());
        let skip_ms = settings::parse_seconds(
            win.get_skip_seconds_text().as_str(),
            0.1,
            600.0,
            "settings.skip_seconds",
        )
        .map_err(fmt_err)?;
        let nudge_ms = settings::parse_seconds(
            win.get_nudge_seconds_text().as_str(),
            0.01,
            60.0,
            "settings.nudge_seconds",
        )
        .map_err(fmt_err)?;
        let volume_step_key = settings::parse_int_range(
            win.get_volume_step_key_text().as_str(),
            1,
            50,
            "settings.volume_step_key",
        )
        .map_err(fmt_err)?;
        let volume_step_wheel = settings::parse_int_range(
            win.get_volume_step_wheel_text().as_str(),
            1,
            50,
            "settings.volume_step_wheel",
        )
        .map_err(fmt_err)?;
        let speed_step_percent = settings::parse_int_range(
            win.get_speed_step_text().as_str(),
            1,
            50,
            "settings.speed_step",
        )
        .map_err(fmt_err)?;
        let loop_wait_ms = settings::parse_seconds(
            win.get_loop_wait_text().as_str(),
            0.0,
            60.0,
            "settings.loop_wait",
        )
        .map_err(fmt_err)?;
        let min_view_ms = settings::parse_seconds(
            win.get_min_view_text().as_str(),
            0.05,
            60.0,
            "settings.min_view",
        )
        .map_err(fmt_err)?;
        let zoom_factor_x100 =
            settings::parse_zoom_factor(win.get_zoom_factor_text().as_str()).map_err(fmt_err)?;
        let scroll_ms = settings::parse_seconds(
            win.get_scroll_seconds_text().as_str(),
            0.01,
            60.0,
            "settings.scroll_seconds",
        )
        .map_err(fmt_err)?;
        let minimap_height = settings::parse_int_range(
            win.get_minimap_height_text().as_str(),
            8,
            64,
            "settings.minimap_height",
        )
        .map_err(fmt_err)?;
        let cache_threshold_ms = settings::parse_seconds(
            win.get_cache_threshold_text().as_str(),
            0.0,
            3600.0,
            "settings.cache_threshold",
        )
        .map_err(fmt_err)?;
        let cache_limit_bytes = settings::parse_cache_limit(
            win.get_cache_limit_text().as_str(),
            win.get_cache_limit_unit(),
        )
        .map_err(fmt_err)?;
        let recent_limit = settings::parse_int_range(
            win.get_recent_limit_text().as_str(),
            1,
            MAX_LIMIT,
            "settings.recent_limit",
        )
        .map_err(fmt_err)?;
        let hotkeys = Hotkeys::parse(
            win.get_hotkeys()
                .iter()
                .map(|row| row.binding.into())
                .collect(),
        )
        .map_err(|e| self.i18n.format_hotkey_error(&e))?;
        let theme = ThemeMode::from_index(win.get_theme_mode());
        let custom_theme = personalization::read_colors(win, theme == ThemeMode::Custom)
            .ok_or_else(|| self.i18n.tr("settings.color_invalid").to_owned())?;
        Ok(Settings {
            language,
            font_family: win.get_font_choice().into(),
            font_scale: win.get_font_scale().clamp(90, 110),
            custom_theme,
            always_on_top: base.always_on_top,
            normalize: win.get_normalize(),
            theme,
            restore_volume: win.get_restore_volume(),
            restore_speed: win.get_restore_speed(),
            restore_loop_track: win.get_restore_loop_track(),
            default_volume,
            remember_recent: win.get_remember_recent(),
            recent_limit,
            output_device,
            volume: base.volume,
            muted: base.muted,
            speed: base.speed,
            loop_track: base.loop_track,
            skip_ms,
            nudge_ms,
            volume_step_key,
            volume_step_wheel,
            speed_step_percent,
            loop_wait_ms,
            waves: win.get_waves(),
            range_percent: base.range_percent,
            min_view_ms,
            zoom_factor_x100,
            scroll_ms,
            minimap_visible: win.get_minimap_visible(),
            minimap_height,
            cache_enabled: win.get_cache_enabled(),
            cache_threshold_ms,
            cache_limit_bytes,
            logging: win.get_logging(),
            hotkeys,
        })
    }

    fn update_settings_dirty(&self, ui: &Player, win: &SettingsWindow) {
        match self.read_settings_form(ui, win) {
            Ok(draft) => {
                win.set_error_text("".into());
                win.set_dirty(draft != self.current_settings(ui));
            }
            Err(msg) => {
                win.set_error_text(msg.into());
                win.set_dirty(true);
            }
        }
    }

    fn apply_settings(&mut self, ui: &Player, win: &SettingsWindow) -> bool {
        let next = match self.read_settings_form(ui, win) {
            Ok(s) => s,
            Err(msg) => {
                win.set_error_text(msg.into());
                return false;
            }
        };
        let prev = self.current_settings(ui);
        let personalization_changed = next.theme != prev.theme
            || next.custom_theme != prev.custom_theme
            || next.font_family != prev.font_family
            || next.font_scale != prev.font_scale;
        // Keep the appearance and draft intact if the new appearance cannot be saved.
        if personalization_changed {
            if self.settings_broken || settings::save_changes(&self.saved_settings, &next).is_err()
            {
                win.set_error_text(self.i18n.tr("notice.settings_save_failed").into());
                return false;
            }
            self.saved_settings = next.clone();
        }

        if next.output_device != prev.output_device {
            self.preferred_device = next.output_device.clone();
            if self.audio.is_some() {
                self.send(Command::SetDevice(next.output_device.clone()));
            } else {
                self.device_fallback = false;
            }
        }

        let minimap_changed = next.minimap_visible != prev.minimap_visible
            || next.minimap_height != prev.minimap_height;
        if prev.normalize != next.normalize {
            self.set_normalize(ui, next.normalize);
        }
        self.prefs = next.clone();
        if next.language != prev.language {
            self.i18n.set_language(&next.language);
            self.sync_language(ui);
            personalization::localize_colors(win, &self.i18n);
            self.filter_fonts(win, win.get_font_search().as_str());
        }
        if personalization_changed {
            self.sync_theme(ui);
        }
        if next.recent_limit != prev.recent_limit {
            let limit = next.recent_limit as usize;
            if next.recent_limit < prev.recent_limit
                && self
                    .recent()
                    .and_then(|history| history.truncate(limit))
                    .is_err()
            {
                win.set_recent_status(self.i18n.tr("status.recent_limit_failed").into());
            } else {
                win.set_recent_status("".into());
            }
        }
        if prev.hotkeys != next.hotkeys {
            update_hotkey_labels(ui, &next.hotkeys);
            self.show_repeat(ui);
        }
        if minimap_changed {
            ui.set_minimap_visible(next.minimap_visible);
            ui.set_minimap_height(next.minimap_height as f32);
        }
        if next.waves != prev.waves {
            self.set_waves(ui, next.waves);
        } else if minimap_changed {
            self.sync_minimap_layout(ui, &prev);
        }
        if minimap_changed && ui.get_waves() {
            self.refresh(ui);
        }
        if next.min_view_ms != prev.min_view_ms
            && let Some(info) = self.info
        {
            let seconds = info.frames as f64 / info.rate as f64;
            let min_view = next.min_view_ms as f64 / 1000.;
            self.view.zoom(1., seconds, min_view);
            self.refresh(ui);
        }

        if next.cache_limit_bytes < prev.cache_limit_bytes
            && let Ok(dir) = waveform::cache::cache_dir()
        {
            let _ = waveform::cache::enforce_limit(&dir, next.cache_limit_bytes, None);
            win.set_cache_usage_text(self.cache_usage_label().into());
        }
        if next.logging != prev.logging {
            self.set_logging(ui, next.logging);
        }

        let applied = self.current_settings(ui);
        win.set_logging(applied.logging);
        if self.settings_broken {
            win.set_error_text(self.i18n.tr("notice.settings_syntax_apply_only").into());
        } else if settings::save_changes(&self.saved_settings, &applied).is_ok() {
            self.saved_settings = applied;
            win.set_error_text("".into());
        } else {
            win.set_error_text(self.i18n.tr("notice.settings_save_failed").into());
            return false;
        }
        win.set_dirty(false);
        true
    }

    fn hide_settings(&self) {
        if let Some(win) = &self.settings_win {
            let _ = win.hide();
        }
    }

    fn ensure_device_watcher(&mut self, ui: &Player) {
        if self.device_watcher.is_some() {
            return;
        }
        let weak = ui.as_weak();
        let tx = self.updates.clone();
        self.device_watcher = audio::DeviceWatcher::start(move || {
            notify(&weak, &tx, Update::SystemDeviceChanged);
        });
    }

    fn refresh_devices(&mut self, ui: &Player) {
        let available = audio::list_devices();
        let dev_labels = self.i18n.device_labels();
        let entries = audio::menu_entries(
            &self.preferred_device,
            &available,
            self.device_fallback,
            &dev_labels,
        );
        let labels: Vec<SharedString> = entries
            .iter()
            .map(|entry| entry.label.as_str().into())
            .collect();
        self.device_entries = entries;
        ui.set_device_labels(ModelRc::new(VecModel::from(labels)));
    }

    fn select_device(&mut self, ui: &Player, index: i32) {
        let Ok(idx) = usize::try_from(index) else {
            return;
        };
        let Some(entry) = self.device_entries.get(idx).cloned() else {
            return;
        };
        self.preferred_device = entry.id.clone();
        if self.audio.is_some() {
            self.send(Command::SetDevice(entry.id));
        } else {
            self.device_fallback = false;
            ui.set_notice("".into());
        }
    }

    fn mark(&self, stage: &'static str, when: Instant) {
        if let Some(log) = &self.logger {
            log.mark(self.track, stage, self.opened, when);
        }
    }

    fn set_logging(&mut self, ui: &Player, enabled: bool) {
        if let Some(log) = self.logger.take() {
            log.close();
        }
        if enabled {
            match Logger::start(ui.as_weak()) {
                Ok(log) => self.logger = Some(log),
                Err(_) => ui.set_notice(self.i18n.tr("notice.log_create_failed").into()),
            }
        }
        ui.set_logging(self.logger.is_some());
    }

    fn selected(&mut self, ui: &Player, start: Instant, selection: dialog::Selection) {
        if let Some(log) = &self.logger {
            let id = self.track + 1;
            log.mark(id, "picker_including_user_input", start, Instant::now());
            if let Some(confirmed) = selection.confirmed {
                log.mark(id, "picker_after_confirmation", confirmed, selection.closed);
            }
            log.mark(id, "picker_get_path", selection.closed, selection.ready);
        }
        self.open(ui, selection.path, "open_picker");
    }

    fn cancel_loop_wait(&mut self) {
        self.loop_wait_timer.stop();
        self.loop_wait_token = self.loop_wait_token.wrapping_add(1);
    }

    fn schedule_loop_wait(&mut self, ui: &Player) {
        let wait_ms = self.prefs.loop_wait_ms;
        if wait_ms == 0 {
            self.transport(ui, Some(0), true);
            return;
        }
        self.cancel_loop_wait();
        let track_id = self.track;
        let token = self.loop_wait_token;
        let weak = ui.as_weak();
        let tx = self.updates.clone();
        self.loop_wait_timer.start(
            TimerMode::SingleShot,
            Duration::from_millis(wait_ms as u64),
            move || {
                notify(&weak, &tx, Update::LoopWaitExpired(track_id, token));
            },
        );
    }

    fn set_normalize(&mut self, ui: &Player, enabled: bool) {
        self.prefs.normalize = enabled;
        ui.set_normalize(enabled);
        if let Some(win) = &self.settings_win {
            win.set_normalize(enabled);
            self.update_settings_dirty(ui, win);
        }
        if enabled && self.output_ready {
            self.start_normalization(ui);
        } else if !enabled && self.output_ready {
            self.normalization_id.fetch_add(1, Ordering::Relaxed);
            self.send(Command::Normalize(1.));
        }
    }

    fn spawn_worker(&mut self, task: impl FnOnce() + Send + 'static) {
        self.workers.retain(|t| !t.is_finished());
        self.workers.push(thread::spawn(task));
    }

    fn start_normalization(&mut self, ui: &Player) {
        let generation = self.normalization_id.clone();
        let id = generation.fetch_add(1, Ordering::Relaxed) + 1;
        let path = self.path.clone();
        let weak = ui.as_weak();
        let updates = self.updates.clone();
        let track = self.track;
        self.spawn_worker(move || {
            let cancelled = || generation.load(Ordering::Relaxed) != id;
            if let Some(gain) = audio::normalize::analyze(&path, cancelled)
                && !cancelled()
            {
                notify(&weak, &updates, Update::Normalized(track, id, gain));
            }
        });
    }

    fn open(&mut self, ui: &Player, path: PathBuf, origin: &'static str) {
        self.cancel_loop_wait();
        self.opened = Instant::now();
        self.audio_started = false;
        self.output_ready = false;
        self.normalization_id.fetch_add(1, Ordering::Relaxed);
        self.device_fallback = false;
        self.audio = None;
        self.clear_wave(ui);
        self.track += 1;
        self.mark(origin, self.opened);
        self.info = None;
        if self.repeat != Repeat::Track {
            self.repeat = Repeat::Off;
        }
        self.show_repeat(ui);
        self.path = path.clone();
        self.state = Transport {
            playing: true,
            ..Default::default()
        };
        self.view = View {
            light: self.is_light(),
            colors: self.view.colors,
            ..View::default()
        };
        self.minimap_anchor = None;
        ui.set_panning(false);
        ui.set_start(0.);
        ui.set_span(1.);
        ui.set_track(
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .as_ref()
                .into(),
        );
        ui.set_has_file(true);
        ui.set_format_ext("".into());
        ui.set_ready(false);
        ui.set_playing(false);
        ui.set_position(0.);
        ui.set_elapsed("00:00".into());
        ui.set_duration("00:00".into());
        ui.set_artist("".into());
        ui.set_kbps(0);
        ui.set_channels("".into());
        ui.set_info(self.i18n.tr("status.loading").into());
        ui.set_notice("".into());
        let (tx, rx) = mpsc::channel();
        self.audio = Some(tx);
        let id = self.track;
        let updates = self.updates.clone();
        let gain = volume(ui);
        let normalize = self.prefs.normalize;
        let speed = self.speed as f64 / 100.;
        let device = self.preferred_device.clone();
        self.ensure_device_watcher(ui);
        let weak = ui.as_weak();
        self.spawn_worker(move || {
            let cached = if normalize {
                audio::normalize::cached(&path)
            } else {
                None
            };
            audio::play(&path, rx, gain, speed, &device, cached, |msg| {
                notify(&weak, &updates, Update::Player(id, msg, Instant::now()))
            });
        });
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
        ui.set_wave_status(self.i18n.tr("status.wave_analyzing").into());
        self.wave_complete = false;
        self.mark("wave_start", Instant::now());
        let id = self.wave_id;
        let path = self.path.clone();
        let cache_config = self.cache_config();
        let cache_epoch = self.cache_epoch.clone();
        let updates = self.updates.clone();
        let weak = ui.as_weak();
        let (tx, rx) = mpsc::channel();
        self.wave = Some(tx);
        self.refresh(ui);
        self.spawn_worker(move || {
            if waveform::analyze(&path, rx, cache_config, cache_epoch, |images| {
                notify(&weak, &updates, Update::Wave(id, images, Instant::now()))
            })
            .is_err()
            {
                notify(&weak, &updates, Update::WaveError(id));
            }
        });
    }

    fn refresh(&mut self, ui: &Player) {
        let Some(info) = self.info else {
            return;
        };
        self.view.width = (ui.get_plot_width() * ui.window().scale_factor())
            .round()
            .clamp(1., 16384.) as usize;
        self.view.mini_height = (self.prefs.minimap_height as f32 * ui.window().scale_factor())
            .round()
            .clamp(8., 256.) as usize;
        ui.set_start(self.view.start as f32);
        ui.set_span(self.view.span as f32);
        let seconds = format!(
            "{:.2}",
            self.view.span * info.frames as f64 / info.rate as f64
        );
        ui.set_range_label(
            self.i18n
                .fmt("player.range_seconds", &[("seconds", &seconds)])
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
            Update::Player(id, event, when) if id == self.track => match event {
                Event::Opened(info, tags) => {
                    self.mark("source_ready", when);
                    self.info = Some(info);
                    if !tags.title.is_empty() {
                        ui.set_track(tags.title.into());
                        ui.set_format_ext(file_extension_label(&self.path).into());
                    } else {
                        ui.set_format_ext("".into());
                    }
                    ui.set_artist(tags.artist.into());
                    let seconds = info.frames / info.rate as u64;
                    ui.set_long_track(seconds >= 3600);
                    ui.set_duration(time(seconds, ui.get_long_track()).into());
                    ui.set_ready(true);
                    ui.set_playing(true);
                    ui.set_info(format!("{} Hz", info.rate).into());
                    ui.set_channels(if info.channels == 1 { "Mono" } else { "Stereo" }.into());
                    self.start_wave(ui);
                    if self.prefs.remember_recent {
                        let path = self.path.clone();
                        let limit = self.prefs.recent_limit as usize;
                        if self
                            .recent()
                            .and_then(|history| history.remember(&path, limit))
                            .is_err()
                        {
                            ui.set_notice(self.i18n.tr("status.recent_notice_save_failed").into());
                        } else if ui.get_recent_menu_open() {
                            self.refresh_recent(ui);
                        }
                    }
                }
                Event::OutputReady(cached) => {
                    self.mark("output_ready", when);
                    self.output_ready = true;
                    if !self.prefs.normalize && cached {
                        self.send(Command::Normalize(1.));
                    } else if self.prefs.normalize && !cached {
                        self.start_normalization(ui);
                    }
                }
                Event::Progress {
                    serial,
                    frame,
                    ended,
                } => {
                    let prev_frame = self.state.frame;
                    if !self.state.update(serial, frame, ended) {
                        return;
                    }
                    let follow = !ui.get_selecting()
                        && !ui.get_panning()
                        && self.info.is_some_and(|info| {
                            info.frames > 0
                                && self.view.contains(prev_frame as f64 / info.frames as f64)
                        });
                    if !self.audio_started && frame > 0 && serial == 0 {
                        self.audio_started = true;
                        self.mark("first_output_progress", when);
                    }
                    if ended && self.repeat == Repeat::Track {
                        ui.set_playing(false);
                        self.display(ui, frame, follow);
                        self.schedule_loop_wait(ui);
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
                        ui.set_notice(self.i18n.tr("notice.seek_failed").into());
                    }
                }
                Event::Error(text) => {
                    self.cancel_loop_wait();
                    self.mark("playback_error", when);
                    self.output_ready = false;
                    self.normalization_id.fetch_add(1, Ordering::Relaxed);
                    ui.set_ready(false);
                    ui.set_playing(false);
                    self.state.playing = false;
                    self.audio = None;
                    if self.info.is_none() {
                        ui.set_info("".into());
                    }
                    let reason = self.i18n.translate_or_raw(&text);
                    ui.set_notice(
                        self.i18n
                            .fmt("notice.playback_failed", &[("reason", &reason)])
                            .into(),
                    );
                }
                Event::DeviceLost(lost) => {
                    if !lost && self.preferred_device != audio::DEFAULT_DEVICE {
                        self.device_fallback = true;
                    }
                    let key = if lost {
                        "notice.device_reconnecting"
                    } else {
                        "notice.device_switched_default"
                    };
                    ui.set_notice(self.i18n.tr(key).into());
                }
                Event::DeviceFallback => {
                    self.device_fallback = true;
                    ui.set_notice(self.i18n.tr("notice.device_fallback").into());
                }
                Event::DeviceSelected => {
                    self.device_fallback = false;
                    ui.set_notice("".into());
                }
                Event::DeviceRestored => {
                    self.device_fallback = false;
                    ui.set_notice(self.i18n.tr("notice.device_restored").into());
                }
            },
            Update::Wave(id, img, when) if id == self.wave_id => {
                if ui.get_waveform().size().width == 0 && self.view == img.view {
                    self.mark("first_wave", when);
                }
                if img.complete && !self.wave_complete {
                    self.wave_complete = true;
                    if img.from_cache {
                        self.mark("wave_cache_hit", when);
                    }
                    self.mark("wave_complete", when);
                    if let Some(kbps) = img.kbps {
                        ui.set_kbps(kbps as i32);
                    }
                }
                if let Some(mini) = img.mini
                    && img.view.colors == self.view.colors
                    && img.view.light == self.view.light
                {
                    ui.set_overview(Image::from_rgb8(mini));
                }
                if self.view == img.view {
                    ui.set_waveform(Image::from_rgb8(img.main));
                    ui.set_wave_status(if img.complete {
                        "".into()
                    } else {
                        let pct = img.percent.to_string();
                        self.i18n
                            .fmt("status.wave_analyzing_percent", &[("percent", &pct)])
                            .into()
                    });
                }
            }
            Update::WaveError(id) if id == self.wave_id => {
                self.mark("wave_error", Instant::now());
                ui.set_wave_status(self.i18n.tr("status.wave_error").into())
            }
            Update::Normalized(track, id, gain)
                if track == self.track
                    && self.prefs.normalize
                    && id == self.normalization_id.load(Ordering::Relaxed) =>
            {
                self.send(Command::Normalize(gain));
            }
            Update::SystemDeviceChanged if self.audio.is_some() => {
                self.send(Command::SystemDeviceChanged);
            }
            Update::LoopWaitExpired(track_id, token)
                if track_id == self.track
                    && token == self.loop_wait_token
                    && self.repeat == Repeat::Track
                    && self.state.ended
                    && !self.state.playing
                    && !self.state.scrubbing =>
            {
                self.transport(ui, Some(0), true);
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
        self.cancel_loop_wait();
        let seek = seek.map(|at| self.repeat.limit(at));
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
            range: self.repeat.active(),
        });
    }

    fn scrub(&mut self, ui: &Player, fraction: f32, done: bool) {
        let Some(info) = self.info else {
            return;
        };
        self.cancel_loop_wait();
        let at = position_frame(fraction as f64, info.frames);
        let at = self.repeat.limit(at);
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
                    range: self.repeat.active(),
                });
            }
            self.display(ui, at, false);
        }
    }

    fn show_repeat(&self, ui: &Player) {
        let (a, b) = match self.repeat {
            Repeat::Start(a) => (Some(a), None),
            Repeat::Range(range, _) => (Some(range.start), Some(range.end)),
            _ => (None, None),
        };
        let fraction = |frame: Option<u64>| match (frame, self.info) {
            (Some(f), Some(info)) => (f as f64 / info.frames as f64) as f32,
            _ => -1.,
        };
        ui.set_loop_a(fraction(a));
        ui.set_loop_b(fraction(b));
        ui.set_looping(self.repeat == Repeat::Track);
        ui.set_range_active(self.repeat.active().is_some());
        let mut label = String::new();
        if let (Some(start), Some(info)) = (a, self.info) {
            let stamp = |f: u64| {
                let rate = info.rate as u64;
                format!(
                    "{}.{:03}",
                    time(f / rate, ui.get_long_track()),
                    (f % rate) * 1000 / rate
                )
            };
            let keys = &self.prefs.hotkeys;
            label = match b {
                Some(end) => format!("A  {}    B  {}", stamp(start), stamp(end)),
                None => format!("A  {}", stamp(start)),
            };
            let (command, caption) = if b.is_some() {
                ("loop", self.i18n.tr("player.loop_hint_toggle"))
            } else {
                ("loop-b", self.i18n.tr("player.loop_hint_set_b"))
            };
            let clear_caption = self.i18n.tr("player.loop_hint_clear");
            for (command, caption) in [(command, caption), ("loop-clear", clear_caption)] {
                let shortcut = keys.label(command);
                if !shortcut.is_empty() {
                    label.push_str(&format!("    {shortcut}  {caption}"));
                }
            }
        }
        ui.set_loop_info(label.into());
    }

    fn set_repeat(&mut self, ui: &Player, repeat: Repeat) {
        if repeat != Repeat::Track {
            self.cancel_loop_wait();
        }
        let previous = self.repeat.active();
        self.repeat = repeat;
        self.show_repeat(ui);
        if previous != repeat.active() || repeat.active().is_some() {
            let start = repeat.active().map(|r| r.start);
            self.transport(ui, start, self.state.playing);
        }
    }

    fn select_range(&mut self, ui: &Player, from: f32, to: f32) {
        let Some(info) = self.info else { return };
        let frame = |p: f32| (p.clamp(0., 1.) as f64 * info.frames as f64).round() as u64;
        if let Some(range) = LoopRange::new(frame(from.min(to)), frame(from.max(to)), info.frames) {
            ui.set_notice("".into());
            self.set_repeat(ui, Repeat::Range(range, true));
        }
    }

    fn minimap_drag(&mut self, ui: &Player, mode: i32, pos: f32, phase: i32) {
        let Some(info) = self.info else {
            self.minimap_anchor = None;
            return;
        };
        let p = pos.clamp(0., 1.) as f64;
        match phase {
            0 => {
                self.minimap_anchor = Some((mode, self.view.start, self.view.span, p));
            }
            1 => {
                let Some((anchor_mode, anchor_start, anchor_span, anchor_pos)) =
                    self.minimap_anchor
                else {
                    return;
                };
                let seconds = info.frames as f64 / info.rate as f64;
                let min_view = self.prefs.min_view_ms as f64 / 1000.;
                let delta = p - anchor_pos;
                let prev = self.view;
                match anchor_mode {
                    1 => self.view.resize_left_from(
                        anchor_start,
                        anchor_span,
                        delta,
                        seconds,
                        min_view,
                    ),
                    2 => self.view.resize_right_from(
                        anchor_start,
                        anchor_span,
                        delta,
                        seconds,
                        min_view,
                    ),
                    3 => self.view.pan_from(anchor_start, anchor_span, delta),
                    _ => return,
                }
                if self.view != prev {
                    self.refresh(ui);
                }
            }
            _ => {
                self.minimap_anchor = None;
            }
        }
    }

    fn navigate(&mut self, ui: &Player) -> Result<(), String> {
        let Some(info) = self
            .info
            .filter(|_| ui.get_ready() && !self.state.scrubbing)
        else {
            return Err(self.i18n.tr("err.nav_unavailable").to_owned());
        };
        let seconds = info.frames as f64 / info.rate as f64;
        let start = position_fraction(ui.get_nav_from().as_str(), seconds)
            .map_err(|k| self.i18n.tr(k).to_owned())?;
        if ui.get_nav_range() {
            let end = position_fraction(ui.get_nav_to().as_str(), seconds)
                .map_err(|k| self.i18n.tr(k).to_owned())?;
            self.view
                .set_interval(start, end, seconds, self.prefs.min_view_ms as f64 / 1000.)
                .map_err(|k| self.i18n.tr(k).to_owned())?;
            if ui.get_waves() {
                self.refresh(ui);
            } else {
                self.set_waves(ui, true);
            }
        } else {
            self.transport(
                ui,
                Some(position_frame(start, info.frames)),
                self.state.playing,
            );
        }
        Ok(())
    }

    fn action(&mut self, ui: &Player, cmd: &str) {
        let playing = self.state.playing;
        match cmd {
            "play" => self.transport(ui, self.state.ended.then_some(0), !playing),
            "stop" => self.transport(ui, Some(0), false),
            "home" => self.transport(ui, Some(0), playing),
            "back" | "forward" | "nudge-back" | "nudge-forward" => {
                if let Some(info) = self.info {
                    let millis = if cmd.starts_with("nudge-") {
                        self.prefs.nudge_ms as u64
                    } else {
                        self.prefs.skip_ms as u64
                    };
                    let forward = cmd.ends_with("forward");
                    let target =
                        step_frame(self.state.frame, info.frames, info.rate, millis, forward);
                    self.transport(ui, Some(target), playing);
                }
            }
            "loop" => self.set_repeat(ui, self.repeat.toggle()),
            "loop-track" => self.set_repeat(ui, Repeat::Track),
            "loop-clear" => {
                ui.set_notice("".into());
                self.set_repeat(ui, Repeat::Off);
            }
            "loop-a" | "loop-b" if ui.get_ready() && !self.state.scrubbing => {
                let Some(info) = self.info else { return };
                let frame = self.state.frame;
                ui.set_notice("".into());
                if cmd == "loop-a" {
                    self.set_repeat(ui, Repeat::Start(frame.min(info.frames - 1)));
                } else {
                    let start = match self.repeat {
                        Repeat::Start(a) => a,
                        Repeat::Range(range, _) => range.start,
                        _ => {
                            let key = self.prefs.hotkeys.label("loop-a");
                            let msg = if key.is_empty() {
                                self.i18n.tr("notice.loop_need_a_nokey").to_owned()
                            } else {
                                self.i18n.fmt("notice.loop_need_a", &[("key", key)])
                            };
                            ui.set_notice(msg.into());
                            return;
                        }
                    };
                    if let Some(range) = LoopRange::new(start, frame, info.frames) {
                        self.set_repeat(ui, Repeat::Range(range, true));
                    } else {
                        ui.set_notice(self.i18n.tr("notice.loop_b_after_a").into());
                    }
                }
            }
            "volume-up" | "volume-down" | "louder" | "quieter" | "mute" => {
                if cmd == "mute" {
                    ui.set_muted(!ui.get_muted());
                } else {
                    let wheel = self.prefs.volume_step_wheel;
                    let key = self.prefs.volume_step_key;
                    let delta = match cmd {
                        "volume-up" => wheel,
                        "volume-down" => -wheel,
                        "louder" => key,
                        _ => -key,
                    };
                    ui.set_volume((ui.get_volume() + delta).clamp(0, 100));
                    ui.set_muted(false);
                }
                self.send(Command::Volume(volume(ui)));
            }
            "faster" | "slower" | "normal" => {
                let step = self.prefs.speed_step_percent;
                self.speed = match cmd {
                    "faster" => self.speed + step,
                    "slower" => self.speed - step,
                    _ => 100,
                }
                .clamp(25, 200);
                ui.set_speed_label(format!("{:.2}x", self.speed as f64 / 100.).into());
                self.transport(ui, None, playing);
            }
            "waves" => self.set_waves(ui, !ui.get_waves()),
            "zoom-in" | "zoom-out" | "full" | "left" | "right" => {
                if let Some(info) = self.info {
                    let seconds = info.frames as f64 / info.rate as f64;
                    let scroll = self.prefs.scroll_ms as f64 / 1000.;
                    let zoom_ratio = (self.prefs.zoom_factor_x100 as f64 / 100.).max(1.1);
                    let min_view = self.prefs.min_view_ms as f64 / 1000.;
                    let pos = self.state.frame as f64 / info.frames.max(1) as f64;
                    match cmd {
                        "left" | "right" => {
                            let delta = if cmd == "left" { -scroll } else { scroll };
                            self.view.start =
                                (self.view.start + delta / seconds).clamp(0., 1. - self.view.span);
                        }
                        "zoom-in" => {
                            self.view.zoom_at(
                                1. / zoom_ratio,
                                pos,
                                ZOOM_PLAYHEAD_ANCHOR,
                                seconds,
                                min_view,
                            );
                        }
                        "zoom-out" => {
                            self.view.zoom_at(
                                zoom_ratio,
                                pos,
                                ZOOM_PLAYHEAD_ANCHOR,
                                seconds,
                                min_view,
                            );
                        }
                        _ => self.view.show_full(),
                    }
                    self.refresh(ui);
                }
            }
            "open-location" => self.open_file_location(ui),
            "open-terminal" => self.open_file_terminal(ui),
            "noop" => {}
            _ => {}
        }
    }

    fn open_file_location(&self, ui: &Player) {
        if self.path.as_os_str().is_empty() {
            return;
        }
        let result = if self.path.exists() {
            process::Command::new("explorer.exe")
                .raw_arg(explorer_select_arg(&self.path))
                .spawn()
        } else if let Some(dir) = self.path.parent().filter(|p| p.exists()) {
            process::Command::new("explorer.exe").arg(dir).spawn()
        } else {
            ui.set_notice(self.i18n.tr("notice.location_not_found").into());
            return;
        };
        if result.is_err() {
            ui.set_notice(self.i18n.tr("notice.location_open_failed").into());
        }
    }

    fn open_file_terminal(&self, ui: &Player) {
        if self.path.as_os_str().is_empty() {
            return;
        }
        let Some(dir) = self.path.parent().filter(|p| p.exists()) else {
            ui.set_notice(self.i18n.tr("notice.location_not_found").into());
            return;
        };
        let launched = process::Command::new("wt.exe")
            .current_dir(dir)
            .args(["-d", "."])
            .spawn()
            .or_else(|_| {
                process::Command::new("powershell.exe")
                    .current_dir(dir)
                    .creation_flags(CREATE_NEW_CONSOLE)
                    .spawn()
            });
        if launched.is_err() {
            ui.set_notice(self.i18n.tr("notice.terminal_open_failed").into());
        }
    }

    fn apply_window_level(&self, ui: &Player) {
        let level = if self.prefs.always_on_top {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        };
        ui.window().with_winit_window(|window| {
            window.set_window_level(level);
        });
        if let Some(settings) = &self.settings_win {
            settings.set_stay_on_top(self.prefs.always_on_top);
            settings.window().with_winit_window(|window| {
                window.set_window_level(level);
            });
        }
    }

    fn toggle_always_on_top(&mut self, ui: &Player) {
        self.prefs.always_on_top = !self.prefs.always_on_top;
        ui.set_stay_on_top(self.prefs.always_on_top);
        self.apply_window_level(ui);
    }

    fn toggle_size_locked(&mut self, ui: &Player) {
        self.size_locked = !self.size_locked;
        ui.set_size_locked(self.size_locked);
        let resizable = !self.size_locked;
        ui.window().with_winit_window(|window| {
            window.set_resizable(resizable);
        });
    }
}

fn fill_hotkey_form(win: &SettingsWindow, keys: &Hotkeys, i18n: &I18nManager) {
    win.invoke_cancel_hotkey_capture();
    let rows: Vec<crate::HotkeyRow> = ACTIONS
        .iter()
        .zip(keys.values())
        .map(|(action, binding)| crate::HotkeyRow {
            label: i18n.hotkey_label(action.id).into(),
            binding: binding.as_str().into(),
        })
        .collect();
    win.set_hotkeys(ModelRc::new(VecModel::from(rows)));
}

fn set_hotkey_draft(win: &SettingsWindow, index: usize, binding: SharedString) -> bool {
    let model = win.get_hotkeys();
    let Some(mut row) = model.row_data(index) else {
        return false;
    };
    row.binding = binding;
    model.set_row_data(index, row);
    win.invoke_edited();
    true
}

fn update_hotkey_labels(ui: &Player, keys: &Hotkeys) {
    let labels: Vec<SharedString> = ACTIONS
        .iter()
        .map(|action| keys.label(action.id).into())
        .collect();
    ui.set_hotkey_labels(ModelRc::new(VecModel::from(labels)));
}

fn open_file_picker(state: &Rc<RefCell<App>>, ui: &Player) {
    let (filter_name, logging) = {
        let mut app = state.borrow_mut();
        if app.picking {
            return;
        }
        app.picking = true;
        (
            app.i18n.tr("dialog.audio_files").to_owned(),
            app.logger.is_some(),
        )
    };
    let weak = ui.as_weak();
    let st = state.clone();
    // Defer to the next event-loop turn so no RefCell borrow or menu callback is active
    // while the modal Windows file picker runs its nested message loop on the UI thread.
    Timer::single_shot(Duration::ZERO, move || {
        let Some(ui) = weak.upgrade() else {
            st.borrow_mut().picking = false;
            return;
        };
        let start = Instant::now();
        let result = dialog::pick(ui.window(), &filter_name, logging);
        let mut app = st.borrow_mut();
        app.picking = false;
        match result {
            Ok(Some(selection)) => app.selected(&ui, start, selection),
            Ok(None) => {}
            Err(_) => ui.set_notice(app.i18n.tr("notice.file_picker_failed").into()),
        }
    });
}

fn open_settings(state: &Rc<RefCell<App>>, ui: &Player) {
    let existing = state
        .borrow()
        .settings_win
        .as_ref()
        .map(ComponentHandle::clone_strong);
    if let Some(win) = &existing
        && win.window().is_visible()
    {
        win.window().set_minimized(false);
        win.window()
            .with_winit_window(|window| window.focus_window());
        return;
    }
    let (win, created) = match existing {
        Some(win) => (win, false),
        None => {
            let Ok(win) = SettingsWindow::new() else {
                ui.set_notice(
                    state
                        .borrow()
                        .i18n
                        .tr("notice.settings_window_failed")
                        .into(),
                );
                return;
            };
            personalization::bind_color_form(&win);
            let win_weak = win.as_weak();
            let st = state.clone();
            win.on_filter_fonts(move |query| {
                if let Some(win) = win_weak.upgrade() {
                    st.borrow_mut().filter_fonts(&win, query.as_str());
                }
            });
            let ui_weak = ui.as_weak();
            let win_weak = win.as_weak();
            let st = state.clone();
            win.on_edited(move || {
                if let (Some(ui), Some(win)) = (ui_weak.upgrade(), win_weak.upgrade()) {
                    st.borrow().update_settings_dirty(&ui, &win);
                }
            });
            let win_weak = win.as_weak();
            win.on_capture_hotkey(move |index, key, wheel, modifiers| {
                let Some(win) = win_weak.upgrade() else {
                    return false;
                };
                let Some(binding) = capture_binding(key.as_str(), wheel, modifiers as u8) else {
                    return false;
                };
                set_hotkey_draft(&win, index as usize, binding.into())
            });
            let win_weak = win.as_weak();
            win.on_reset_hotkey(move |index| {
                if let (Some(win), Some(action)) = (win_weak.upgrade(), ACTIONS.get(index as usize))
                {
                    set_hotkey_draft(&win, index as usize, action.default.into());
                }
            });
            let win_weak = win.as_weak();
            win.on_clear_hotkey(move |index| {
                if let Some(win) = win_weak.upgrade() {
                    set_hotkey_draft(&win, index as usize, "".into());
                }
            });

            let win_weak = win.as_weak();
            win.window().on_winit_window_event(move |_, event| {
                if matches!(event, WindowEvent::Focused(false))
                    && let Some(win) = win_weak.upgrade()
                {
                    win.invoke_cancel_hotkey_capture();
                }
                EventResult::Propagate
            });
            let win_weak = win.as_weak();
            let st = state.clone();
            win.on_refresh_languages(move || {
                if let Some(win) = win_weak.upgrade() {
                    let mut app = st.borrow_mut();
                    let idx = usize::try_from(win.get_language_index()).unwrap_or(0);
                    let selected_code = app.settings_languages.get(idx).map_or_else(
                        || crate::i18n::SYSTEM_LANGUAGE.to_owned(),
                        |l| l.code.clone(),
                    );
                    app.refresh_settings_languages(&win, &selected_code);
                }
            });

            let win_weak = win.as_weak();
            let st = state.clone();
            win.on_refresh_devices(move || {
                if let Some(win) = win_weak.upgrade() {
                    let mut app = st.borrow_mut();
                    let idx = usize::try_from(win.get_device_index()).unwrap_or(0);
                    let selected_id = app
                        .settings_devices
                        .get(idx)
                        .map_or_else(|| audio::DEFAULT_DEVICE.to_owned(), |e| e.id.clone());
                    app.refresh_settings_devices(&win, &selected_id);
                }
            });

            let win_weak = win.as_weak();
            let st = state.clone();
            win.on_clear_cache(move || {
                if let Some(win) = win_weak.upgrade() {
                    let app = st.borrow();
                    match app.clear_waveform_cache_message() {
                        Ok(msg) => {
                            win.set_error_text("".into());
                            win.set_cache_clear_status(msg.into());
                            win.set_cache_usage_text(app.cache_usage_label().into());
                        }
                        Err(msg) => win.set_error_text(msg.into()),
                    }
                }
            });

            let ui_weak = ui.as_weak();
            let win_weak = win.as_weak();
            let st = state.clone();
            win.on_clear_recent(move || {
                if let Some(win) = win_weak.upgrade() {
                    let mut app = st.borrow_mut();
                    let result = app.recent().and_then(Recent::clear);
                    if result.is_ok()
                        && let Some(ui) = ui_weak.upgrade().filter(Player::get_recent_menu_open)
                    {
                        app.refresh_recent(&ui);
                    }
                    win.set_recent_status(
                        app.i18n
                            .tr(if result.is_ok() {
                                "status.recent_cleared"
                            } else {
                                "status.recent_clear_failed"
                            })
                            .into(),
                    );
                }
            });

            let ui_weak = ui.as_weak();
            let win_weak = win.as_weak();
            let st = state.clone();
            win.on_reset_section(move |section| {
                if let (Some(ui), Some(win)) = (ui_weak.upgrade(), win_weak.upgrade()) {
                    st.borrow_mut().reset_settings_section(&ui, &win, &section);
                }
            });

            let win_weak = win.as_weak();
            let st = state.clone();
            win.on_open_data_dir(move || {
                if let Some(win) = win_weak.upgrade() {
                    let app = st.borrow();
                    match settings::data_dir() {
                        Ok(dir) => {
                            let _ = fs::create_dir_all(&dir);
                            match process::Command::new("explorer.exe").arg(&dir).spawn() {
                                Ok(_) => win.set_tools_status("".into()),
                                Err(_) => win.set_tools_status(
                                    app.i18n.tr("status.data_dir_open_failed").into(),
                                ),
                            }
                        }
                        Err(_) => {
                            win.set_tools_status(app.i18n.tr("status.data_path_failed").into())
                        }
                    }
                }
            });

            let win_weak = win.as_weak();
            let st = state.clone();
            win.on_open_settings_file(move || {
                if let Some(win) = win_weak.upgrade() {
                    let app = st.borrow();
                    match settings::settings_path() {
                        Ok(path) if path.exists() => {
                            match process::Command::new("explorer.exe").arg(&path).spawn() {
                                Ok(_) => win.set_tools_status("".into()),
                                Err(_) => win.set_tools_status(
                                    app.i18n.tr("status.settings_open_failed").into(),
                                ),
                            }
                        }
                        Ok(_) => {
                            win.set_tools_status(app.i18n.tr("status.settings_not_created").into())
                        }
                        Err(_) => {
                            win.set_tools_status(app.i18n.tr("status.data_path_failed").into())
                        }
                    }
                }
            });

            let ui_weak = ui.as_weak();
            let win_weak = win.as_weak();
            let st = state.clone();
            win.on_reset_defaults(move || {
                if let (Some(ui), Some(win)) = (ui_weak.upgrade(), win_weak.upgrade()) {
                    let mut app = st.borrow_mut();
                    app.fill_settings_form(&win, &Settings::default());
                    app.update_settings_dirty(&ui, &win);
                }
            });

            let ui_weak = ui.as_weak();
            let win_weak = win.as_weak();
            let st = state.clone();
            win.on_apply(move || {
                if let (Some(ui), Some(win)) = (ui_weak.upgrade(), win_weak.upgrade()) {
                    win.invoke_cancel_hotkey_capture();
                    st.borrow_mut().apply_settings(&ui, &win);
                }
            });

            let ui_weak = ui.as_weak();
            let win_weak = win.as_weak();
            let st = state.clone();
            win.on_ok(move || {
                if let (Some(ui), Some(win)) = (ui_weak.upgrade(), win_weak.upgrade())
                    && (!win.get_dirty() || st.borrow_mut().apply_settings(&ui, &win))
                {
                    win.invoke_cancel_hotkey_capture();
                    let _ = win.hide();
                }
            });

            let win_weak = win.as_weak();
            win.on_cancel(move || {
                if let Some(win) = win_weak.upgrade() {
                    win.invoke_cancel_hotkey_capture();
                    let _ = win.hide();
                }
            });

            let win_weak = win.as_weak();
            win.on_drag_move(move || {
                if let Some(win) = win_weak.upgrade() {
                    win.window().with_winit_window(|w| {
                        let _ = w.drag_window();
                    });
                }
            });

            win.window()
                .on_close_requested(|| slint::CloseRequestResponse::HideWindow);

            state.borrow_mut().settings_win = Some(win.clone_strong());
            (win, true)
        }
    };

    {
        let mut app = state.borrow_mut();
        app.i18n.sync_global(&win.global::<I18n>());
        let current = app.current_settings(ui);
        app.fill_settings_form(&win, &current);
        app.sync_theme(ui);
    }
    win.set_lang_popup(false);
    win.set_device_popup(false);
    win.set_color_picker_open(false);
    win.set_error_text("".into());
    win.set_cache_clear_status("".into());
    win.set_tools_status("".into());
    win.set_dirty(false);
    win.set_stay_on_top(state.borrow().prefs.always_on_top);
    // Slint can defer creation past show(). Attach the owner to the actual HWND.
    let main = ui.as_weak();
    let _ = slint::spawn_local(async move {
        let Ok(window) = win.window().winit_window().await else {
            return;
        };
        let Some(ui) = main.upgrade() else { return };
        if created {
            crate::taskbar::install_dpi_fix(&window);
        }
        ui.window()
            .with_winit_window(|owner| crate::taskbar::own_settings_window(owner, &window));
        let _ = win.show();
        window.focus_window();
    });
}

pub fn run(path: Option<PathBuf>) -> Result<(), slint::PlatformError> {
    let ui = Player::new()?;
    let loaded = settings::load();
    let initial = loaded.settings;
    let mut i18n = I18nManager::load(&initial.language);
    i18n.sync_global(&ui.global::<I18n>());
    let startup_notice = loaded
        .notice
        .as_ref()
        .map(|n| i18n.format_load_notice(n))
        .or_else(|| {
            i18n.take_load_error_file()
                .map(|file| i18n.fmt("notice.lang_load_failed", &[("file", &file)]))
        });
    ui.on_shortcut_label(|id, labels| {
        ACTIONS
            .iter()
            .position(|action| action.id == id.as_str())
            .and_then(|index| labels.row_data(index))
            .unwrap_or_default()
    });
    update_hotkey_labels(&ui, &initial.hotkeys);
    let (init_volume, init_muted) = initial.startup_volume();
    let init_speed = initial.startup_speed();
    let initial_logging = initial.logging;
    let initial_repeat = if initial.startup_loop_track() {
        Repeat::Track
    } else {
        Repeat::Off
    };
    ui.set_stay_on_top(initial.always_on_top);
    ui.set_normalize(initial.normalize);
    ui.set_volume(init_volume);
    ui.set_muted(init_muted);
    ui.set_speed_label(format!("{:.2}x", init_speed as f64 / 100.).into());
    ui.set_waves(initial.waves);
    ui.set_range_percent(initial.range_percent);
    ui.set_minimap_visible(initial.minimap_visible);
    ui.set_minimap_height(initial.minimap_height as f32);
    ui.set_theme_mode(initial.theme.to_index());
    ui.global::<Theme>()
        .set_light(initial.theme.resolve_light(false));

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
        repeat: initial_repeat,
        view: View::default(),
        minimap_anchor: None,
        speed: init_speed,
        preferred_device: initial.output_device.clone(),
        device_fallback: false,
        device_entries: Vec::new(),
        device_watcher: None,
        prefs: initial.clone(),
        recent: None,
        cache_epoch: Arc::new(AtomicU64::new(0)),
        expanded_height: None,
        normalization_id: Arc::new(AtomicU64::new(0)),
        output_ready: false,
        size_locked: false,
        os_light: false,
        installed_fonts: None,
        i18n,
        settings_win: None,
        settings_devices: Vec::new(),
        settings_languages: Vec::new(),
        saved_settings: initial,
        settings_broken: loaded.syntax_error,
        logger: None,
        opened: Instant::now(),
        audio_started: false,
        wave_complete: false,
        picking: false,
        loop_wait_timer: Timer::default(),
        loop_wait_token: 0,
    }));
    app.borrow().show_repeat(&ui);
    if let Some(notice) = &startup_notice {
        ui.set_notice(notice.as_str().into());
    }
    if initial_logging {
        app.borrow_mut().set_logging(&ui, true);
    }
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
    let menu_timer = Rc::new(Timer::default());
    let menu_anim = Rc::new(Cell::new(MenuAnim::Idle));
    fn start_menu_timer(timer: &Rc<Timer>, anim: &Rc<Cell<MenuAnim>>, ui: &Player) {
        let weak_tick = ui.as_weak();
        let anim_tick = anim.clone();
        let timer_tick = timer.clone();
        timer.start(TimerMode::Repeated, Duration::from_millis(16), move || {
            let Some(ui) = weak_tick.upgrade() else {
                timer_tick.stop();
                return;
            };
            match anim_tick.get() {
                MenuAnim::Idle => timer_tick.stop(),
                MenuAnim::FadeIn { target, started } => {
                    if ui.get_menu() != target || ui.get_menu_ready() {
                        anim_tick.set(MenuAnim::Idle);
                        timer_tick.stop();
                        return;
                    }
                    match menu_fade_in_opacity(started.elapsed()) {
                        Some(opacity) => ui.set_menu_opacity(opacity),
                        None => {
                            anim_tick.set(MenuAnim::Idle);
                            timer_tick.stop();
                            ui.set_menu_opacity(1.0);
                            ui.set_menu_ready(true);
                        }
                    }
                }
                MenuAnim::FadeOut { started } => {
                    if ui.get_menu() < 0 || !ui.get_menu_ready() {
                        anim_tick.set(MenuAnim::Idle);
                        timer_tick.stop();
                        ui.set_menu_opacity(1.0);
                        return;
                    }
                    match menu_fade_out_opacity(started.elapsed()) {
                        Some(opacity) => ui.set_menu_opacity(opacity),
                        None => {
                            anim_tick.set(MenuAnim::Idle);
                            timer_tick.stop();
                            ui.set_menu(-1);
                            ui.set_menu_ready(false);
                            ui.set_menu_opacity(1.0);
                        }
                    }
                }
            }
        });
    }
    {
        let timer = menu_timer.clone();
        let anim = menu_anim.clone();
        let weak = ui.as_weak();
        ui.on_menu_bar_hover(move |idx| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            if idx < 0 {
                if !ui.get_menu_ready() {
                    anim.set(MenuAnim::Idle);
                    timer.stop();
                    ui.set_menu(-1);
                    ui.set_menu_opacity(1.0);
                }
                return;
            }
            if ui.get_menu_ready() {
                anim.set(MenuAnim::Idle);
                timer.stop();
                ui.set_menu_opacity(1.0);
                if ui.get_menu() != idx {
                    ui.set_menu(idx);
                }
            } else {
                if matches!(anim.get(), MenuAnim::FadeIn { target, .. } if target == idx)
                    && ui.get_menu() == idx
                {
                    return;
                }
                anim.set(MenuAnim::FadeIn {
                    target: idx,
                    started: Instant::now(),
                });
                ui.set_menu(idx);
                ui.set_menu_ready(false);
                ui.set_menu_opacity(0.0);
                start_menu_timer(&timer, &anim, &ui);
            }
        });
    }
    {
        let timer = menu_timer.clone();
        let anim = menu_anim.clone();
        let weak = ui.as_weak();
        ui.on_menu_bar_click(move |idx| {
            anim.set(MenuAnim::Idle);
            timer.stop();
            if let Some(ui) = weak.upgrade() {
                ui.set_menu(idx);
                ui.set_menu_ready(true);
                ui.set_menu_opacity(1.0);
            }
        });
    }
    {
        let timer = menu_timer.clone();
        let anim = menu_anim.clone();
        let weak = ui.as_weak();
        ui.on_menu_hover_changed(move |inside| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            if !ui.get_menu_ready() {
                return;
            }
            if inside {
                anim.set(MenuAnim::Idle);
                timer.stop();
                ui.set_menu_opacity(1.0);
            } else if ui.get_menu() >= 0 {
                anim.set(MenuAnim::FadeOut {
                    started: Instant::now(),
                });
                start_menu_timer(&timer, &anim, &ui);
            }
        });
    }
    {
        let timer = menu_timer.clone();
        let anim = menu_anim.clone();
        let weak = ui.as_weak();
        ui.on_menu_close_now(move || {
            anim.set(MenuAnim::Idle);
            timer.stop();
            if let Some(ui) = weak.upgrade() {
                ui.set_menu(-1);
                ui.set_menu_ready(false);
                ui.set_menu_opacity(1.0);
            }
        });
    }
    {
        let timer = menu_timer.clone();
        let anim = menu_anim.clone();
        let weak = ui.as_weak();
        ui.on_menu_select(move |cmd| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            if cmd == "noop" {
                return;
            }
            anim.set(MenuAnim::Idle);
            timer.stop();
            ui.set_menu(-1);
            ui.set_menu_ready(false);
            ui.set_menu_opacity(1.0);
            ui.invoke_action(cmd);
        });
    }
    {
        let timer = menu_timer.clone();
        let anim = menu_anim.clone();
        let state = app.clone();
        let weak = ui.as_weak();
        ui.on_select_device(move |index| {
            anim.set(MenuAnim::Idle);
            timer.stop();
            if let Some(ui) = weak.upgrade() {
                ui.set_menu(-1);
                ui.set_menu_ready(false);
                ui.set_menu_opacity(1.0);
                state.borrow_mut().select_device(&ui, index);
            }
        });
    }
    let state = app.clone();
    let weak = ui.as_weak();
    ui.on_navigate(move || {
        let Some(ui) = weak.upgrade().filter(|ui| ui.get_nav_open()) else {
            return;
        };
        match state.borrow_mut().navigate(&ui) {
            Ok(()) => ui.invoke_close_nav(),
            Err(message) => ui.set_nav_error(message.into()),
        }
    });
    let state = app.clone();
    let weak = ui.as_weak();
    ui.on_open_recent(move |index| {
        if let Some(ui) = weak.upgrade() {
            state.borrow_mut().open_recent(&ui, index as usize);
        }
    });
    let state = app.clone();
    let weak = ui.as_weak();
    ui.on_remove_recent(move |index| {
        if let Some(ui) = weak.upgrade() {
            state.borrow_mut().remove_recent(&ui, index as usize);
        }
    });
    let state = app.clone();
    let weak = ui.as_weak();
    ui.on_refresh_recent(move || {
        if let Some(ui) = weak.upgrade() {
            state.borrow_mut().refresh_recent(&ui);
        }
    });
    let state = app.clone();
    let weak = ui.as_weak();
    ui.on_action(move |cmd| {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        match cmd.as_str() {
            "goto" | "range" => ui.invoke_open_nav(cmd == "range"),
            "open" => open_file_picker(&state, &ui),
            "device-menu" => state.borrow_mut().refresh_devices(&ui),
            "settings" => open_settings(&state, &ui),
            "exit" => {
                state.borrow().hide_settings();
                let _ = ui.hide();
            }
            "minimize" => ui.window().set_minimized(true),
            "maximize" => {
                let locked = state.borrow().size_locked;
                ui.window().with_winit_window(|window| {
                    if window.fullscreen().is_some() {
                        window.set_fullscreen(None);
                        ui.set_is_fullscreen(false);
                        ui.set_is_maximized(window.is_maximized());
                    } else if window.is_maximized() {
                        window.set_maximized(false);
                        ui.set_is_maximized(false);
                    } else if !locked {
                        window.set_maximized(true);
                        ui.set_is_maximized(true);
                    }
                });
            }
            "fullscreen" => {
                ui.window().with_winit_window(|window| {
                    let next = window.fullscreen().is_none();
                    window.set_fullscreen(next.then_some(Fullscreen::Borderless(None)));
                    ui.set_is_fullscreen(next);
                    ui.set_is_maximized(window.is_maximized());
                });
            }
            "normalize" => state.borrow_mut().set_normalize(&ui, !ui.get_normalize()),
            "always-on-top" => state.borrow_mut().toggle_always_on_top(&ui),
            "size-locked" => state.borrow_mut().toggle_size_locked(&ui),
            "theme-light" => state.borrow_mut().set_theme_mode(&ui, ThemeMode::Light),
            "theme-dark" => state.borrow_mut().set_theme_mode(&ui, ThemeMode::Dark),
            "theme-custom" => state.borrow_mut().set_theme_mode(&ui, ThemeMode::Custom),
            "theme-system" => state.borrow_mut().set_theme_mode(&ui, ThemeMode::System),
            "move" => {
                ui.window().with_winit_window(|window| {
                    let _ = window.drag_window();
                });
            }
            other if resize_direction(other).is_some() => {
                if !state.borrow().size_locked
                    && let Some(dir) = resize_direction(other)
                {
                    ui.window().with_winit_window(|window| {
                        let _ = window.drag_resize_window(dir);
                    });
                }
            }
            "about" => dialog::about(ui.window()),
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
    let state = app.clone();
    let weak = ui.as_weak();
    ui.on_select_range(move |from, to| {
        if let Some(ui) = weak.upgrade() {
            state.borrow_mut().select_range(&ui, from, to);
        }
    });
    let state = app.clone();
    let weak = ui.as_weak();
    ui.on_minimap_drag(move |mode, pos, phase| {
        if let Some(ui) = weak.upgrade() {
            state.borrow_mut().minimap_drag(&ui, mode, pos, phase);
        }
    });
    let state = app.clone();
    ui.on_hotkey(move |key, wheel, modifiers| {
        state
            .borrow()
            .prefs
            .hotkeys
            .action(key.as_str(), wheel, modifiers as u8)
            .unwrap_or_default()
            .into()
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
    let state = app.clone();
    ui.window().on_close_requested(move || {
        state.borrow().hide_settings();
        slint::CloseRequestResponse::HideWindow
    });
    let startup_error = Rc::new(RefCell::new(None));
    let error = startup_error.clone();
    let weak = ui.as_weak();
    let state = app.clone();
    slint::spawn_local(async move {
        let Some(ui) = weak.upgrade() else { return };
        // Slint creates the native window when the event loop starts. Attach before
        // showing it so the first TaskbarButtonCreated notification is received.
        let window = ui.window().winit_window().await;
        if let Ok(window) = &window {
            crate::taskbar::install(&ui, window);
            crate::taskbar::install_dpi_fix(window);
            state
                .borrow_mut()
                .set_os_theme(&ui, window.theme() == Some(WinitTheme::Light));
            let app_ref = state.borrow();
            let target_h = base_window_height(
                ui.get_waves(),
                app_ref.prefs.minimap_visible,
                app_ref.prefs.minimap_height,
            );
            if (target_h - 214.).abs() > 0.5 {
                window.set_min_inner_size(Some(LogicalSize::new(MIN_WIDTH, target_h)));
                let scale = window.scale_factor();
                let size = window.inner_size().to_logical::<f64>(scale);
                let _ = window.request_inner_size(LogicalSize::new(size.width, target_h));
            }
        }
        if let Err(err) = ui.show() {
            *error.borrow_mut() = Some(err);
            let _ = slint::quit_event_loop();
        }
    })
    .map_err(|e| slint::PlatformError::OtherError(Box::new(e)))?;
    let state = app.clone();
    let weak = ui.as_weak();
    let mut accepted = false;
    ui.window().on_winit_window_event(move |_, event| {
        match event {
            WindowEvent::Resized(_) => {
                let weak_sync = weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_sync.upgrade() {
                        ui.window().with_winit_window(|w| {
                            ui.set_is_maximized(w.is_maximized());
                            ui.set_is_fullscreen(w.fullscreen().is_some());
                        });
                    }
                });
            }
            WindowEvent::ThemeChanged(theme) => {
                if let Some(ui) = weak.upgrade() {
                    state
                        .borrow_mut()
                        .set_os_theme(&ui, *theme == WinitTheme::Light);
                }
            }
            WindowEvent::Focused(false) => {
                if let Some(ui) = weak.upgrade() {
                    ui.invoke_menu_close_now();
                }
            }
            _ => {}
        }
        if let Some(path) = dropped_track(event, &mut accepted)
            && let Some(ui) = weak.upgrade()
        {
            let mut app = state.borrow_mut();
            if !app.picking {
                app.open(&ui, path.to_owned(), "open_drop");
            }
        }
        EventResult::Propagate
    });
    if let Some(path) = path {
        app.borrow_mut().open(&ui, path, "open_argument");
        if let Some(notice) = &startup_notice
            && ui.get_notice().is_empty()
        {
            ui.set_notice(notice.as_str().into());
        }
    }
    let result = slint::run_event_loop()
        .and_then(|()| startup_error.borrow_mut().take().map_or(Ok(()), Err));
    let mut app = app.borrow_mut();
    app.settings_win = None;
    app.device_watcher = None;
    app.normalization_id.fetch_add(1, Ordering::Relaxed);
    app.audio = None;
    app.wave = None;
    for worker in app.workers.drain(..) {
        let _ = worker.join();
    }
    if !app.settings_broken {
        let current = app.current_settings(&ui);
        let _ = settings::save_changes(&app.saved_settings, &current);
    }
    if let Some(log) = app.logger.take() {
        log.close();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use WindowEvent::{DroppedFile, HoveredFile, HoveredFileCancelled};

    #[test]
    fn drop_opens_only_the_first_supported_file_per_drag() {
        let mut accepted = false;
        let mut drop_event = |event| dropped_track(&event, &mut accepted).map(Path::to_owned);
        let track = PathBuf::from("テスト音源.MP3");
        assert_eq!(drop_event(HoveredFile(track.clone())), None);
        assert_eq!(drop_event(DroppedFile("cover.png".into())), None);
        assert_eq!(drop_event(DroppedFile("folder".into())), None);
        assert_eq!(drop_event(DroppedFile(track.clone())), Some(track));
        assert_eq!(drop_event(DroppedFile("second.wav".into())), None);
        assert_eq!(drop_event(HoveredFile("third.flac".into())), None);
        assert_eq!(
            drop_event(DroppedFile("third.flac".into())),
            Some("third.flac".into())
        );
        assert_eq!(drop_event(HoveredFileCancelled), None);
    }

    #[test]
    fn changing_minimap_preserves_only_user_added_height() {
        assert_eq!(resized_minimap_height(214., 214., 196.), 196.);
        assert_eq!(resized_minimap_height(214.3, 214., 206.), 206.);
        assert_eq!(resized_minimap_height(196., 196., 214.), 214.);
        assert_eq!(resized_minimap_height(400., 214., 196.), 400.);
    }

    #[test]
    fn compact_toggle_shrinks_and_restores_expanded_height() {
        let mut saved = None;
        assert_eq!(toggle_window_height(false, 214., 214., &mut saved), 160.);
        assert_eq!(saved, Some(214.));
        assert_eq!(toggle_window_height(true, 160., 214., &mut saved), 214.);

        assert_eq!(toggle_window_height(false, 400., 214., &mut saved), 160.);
        assert_eq!(saved, Some(400.));
        assert_eq!(toggle_window_height(true, 160., 214., &mut saved), 400.);

        // Started in compact mode without a prior expanded height.
        let mut cold = None;
        assert_eq!(toggle_window_height(true, 160., 214., &mut cold), 214.);

        // Keep user-enlarged height if expanded beyond saved height while hidden.
        let mut stretched = Some(214.);
        assert_eq!(toggle_window_height(true, 260., 214., &mut stretched), 260.);

        assert_eq!(base_window_height(true, true, 16), 214.);
        assert_eq!(base_window_height(true, true, 8), 206.);
        // Larger minimap height raises the minimum expanded height.
        assert_eq!(base_window_height(true, true, 48), 246.);
        assert_eq!(base_window_height(true, false, 16), 196.);
        assert_eq!(base_window_height(false, true, 48), 160.);
    }

    #[test]
    fn menu_fade_in_waits_briefly_then_ramps_to_full_at_200ms() {
        assert_eq!(menu_fade_in_opacity(Duration::ZERO), Some(0.0));
        assert_eq!(menu_fade_in_opacity(Duration::from_millis(60)), Some(0.0));
        let mid = menu_fade_in_opacity(Duration::from_millis(130)).unwrap();
        assert!((mid - 0.5).abs() < 1e-4);
        assert_eq!(menu_fade_in_opacity(Duration::from_millis(200)), None);
        assert_eq!(menu_fade_in_opacity(Duration::from_millis(250)), None);
    }

    #[test]
    fn menu_fade_out_decays_over_half_second() {
        assert_eq!(menu_fade_out_opacity(Duration::ZERO), Some(1.0));
        let mid = menu_fade_out_opacity(Duration::from_millis(250)).unwrap();
        assert!((mid - 0.5).abs() < 1e-4);
        assert_eq!(menu_fade_out_opacity(Duration::from_millis(500)), None);
        assert_eq!(menu_fade_out_opacity(Duration::from_millis(750)), None);
    }

    #[test]
    fn file_extension_and_explorer_select_helpers_format_paths() {
        assert_eq!(file_extension_label(Path::new("track.mp3")), "MP3");
        assert_eq!(file_extension_label(Path::new("C:/Music/曲.Flac")), "FLAC");
        assert_eq!(file_extension_label(Path::new("no_extension")), "");
        assert_eq!(
            explorer_select_arg(Path::new(r"C:\My Music\sample track.wav")),
            r#"/select,"C:\My Music\sample track.wav""#
        );
    }

    #[test]
    fn resize_direction_maps_all_eight_edges_and_corners() {
        assert_eq!(resize_direction("resize-n"), Some(ResizeDirection::North));
        assert_eq!(resize_direction("resize-s"), Some(ResizeDirection::South));
        assert_eq!(resize_direction("resize-e"), Some(ResizeDirection::East));
        assert_eq!(resize_direction("resize-w"), Some(ResizeDirection::West));
        assert_eq!(
            resize_direction("resize-nw"),
            Some(ResizeDirection::NorthWest)
        );
        assert_eq!(
            resize_direction("resize-ne"),
            Some(ResizeDirection::NorthEast)
        );
        assert_eq!(
            resize_direction("resize-sw"),
            Some(ResizeDirection::SouthWest)
        );
        assert_eq!(
            resize_direction("resize-se"),
            Some(ResizeDirection::SouthEast)
        );
        assert_eq!(resize_direction("other"), None);
    }
}
