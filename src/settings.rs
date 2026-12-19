use crate::hotkeys::{ACTIONS, Hotkeys};
use crate::personalization::{COLORS, CustomTheme};
use crate::waveform::cache::{DEFAULT_LIMIT_BYTES, DEFAULT_THRESHOLD_MS};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use toml_edit::{DocumentMut, Item, Table, Value};

const MAX_CACHE_LIMIT_BYTES: u64 = 1024 * 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeMode {
    Light,
    Dark,
    System,
    Custom,
}

impl ThemeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::System => "system",
            Self::Custom => "custom",
        }
    }

    pub fn from_str_value(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            "system" => Some(Self::System),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }

    pub fn to_index(self) -> i32 {
        match self {
            Self::Light => 0,
            Self::Dark => 1,
            Self::System => 2,
            Self::Custom => 3,
        }
    }

    pub fn from_index(index: i32) -> Self {
        match index {
            0 => Self::Light,
            1 => Self::Dark,
            3 => Self::Custom,
            _ => Self::System,
        }
    }

    pub fn resolve_light(self, os_is_light: bool) -> bool {
        match self {
            Self::Light => true,
            Self::Dark | Self::Custom => false,
            Self::System => os_is_light,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    // [general]
    pub language: String,
    pub theme: ThemeMode,
    pub font_family: String,
    pub font_scale: i32,
    pub custom_theme: Option<CustomTheme>,
    pub always_on_top: bool,
    pub normalize: bool,
    pub restore_volume: bool,
    pub restore_speed: bool,
    pub restore_loop_track: bool,
    pub default_volume: i32,
    pub remember_recent: bool,
    pub recent_limit: i32,
    // [audio]
    pub output_device: String,
    // [playback]
    pub volume: i32,
    pub muted: bool,
    pub speed: i32,
    pub loop_track: bool,
    pub skip_ms: u32,
    pub nudge_ms: u32,
    pub volume_step_key: i32,
    pub volume_step_wheel: i32,
    pub speed_step_percent: i32,
    pub loop_wait_ms: u32,
    // [waveform]
    pub waves: bool,
    pub range_percent: bool,
    pub min_view_ms: u32,
    pub zoom_factor_x100: u32,
    pub scroll_ms: u32,
    pub minimap_visible: bool,
    pub minimap_height: i32,
    pub cache_enabled: bool,
    pub cache_threshold_ms: u32,
    pub cache_limit_bytes: u64,
    // [logging]
    pub logging: bool,
    pub hotkeys: Hotkeys,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: crate::i18n::SYSTEM_LANGUAGE.into(),
            theme: ThemeMode::System,
            font_family: String::new(),
            font_scale: 100,
            custom_theme: None,
            always_on_top: false,
            normalize: false,
            restore_volume: true,
            restore_speed: true,
            restore_loop_track: true,
            default_volume: 80,
            remember_recent: true,
            recent_limit: crate::recent::DEFAULT_LIMIT,
            output_device: "default".into(),
            volume: 80,
            muted: false,
            speed: 100,
            loop_track: false,
            skip_ms: 5_000,
            nudge_ms: 100,
            volume_step_key: 5,
            volume_step_wheel: 1,
            speed_step_percent: 5,
            loop_wait_ms: 0,
            waves: true,
            range_percent: false,
            min_view_ms: 1_000,
            zoom_factor_x100: 200,
            scroll_ms: 200,
            minimap_visible: true,
            minimap_height: 16,
            cache_enabled: true,
            cache_threshold_ms: DEFAULT_THRESHOLD_MS,
            cache_limit_bytes: DEFAULT_LIMIT_BYTES,
            logging: false,
            hotkeys: Hotkeys::default(),
        }
    }
}

impl Settings {
    pub fn startup_volume(&self) -> (i32, bool) {
        if self.restore_volume {
            (self.volume, self.muted)
        } else {
            (self.default_volume, false)
        }
    }

    pub fn startup_speed(&self) -> i32 {
        if self.restore_speed { self.speed } else { 100 }
    }

    pub fn startup_loop_track(&self) -> bool {
        self.restore_loop_track && self.loop_track
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadNotice {
    ReadFailed,
    SyntaxError { line: usize, col: usize },
    InvalidKeys(Vec<&'static str>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum FormError {
    SecondsRange {
        label_key: &'static str,
        min_sec: f64,
        max_sec: f64,
    },
    ZoomFactorRange,
    IntRange {
        label_key: &'static str,
        min: i32,
        max: i32,
    },
    CacheLimitNumber,
    CacheLimitUnit,
    CacheLimitRange,
}

pub struct LoadOutcome {
    pub settings: Settings,
    pub notice: Option<LoadNotice>,
    pub syntax_error: bool,
}

pub fn data_dir() -> io::Result<PathBuf> {
    Ok(std::env::current_exe()?.with_file_name("data"))
}

pub fn settings_path() -> io::Result<PathBuf> {
    Ok(data_dir()?.join("settings.toml"))
}

fn line_col(text: &str, offset: usize) -> (usize, usize) {
    let prefix = &text[..offset.min(text.len())];
    let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
    let col = prefix
        .rsplit('\n')
        .next()
        .map_or(1, |s| s.chars().count() + 1);
    (line, col)
}

fn section_item<'a>(
    doc: &'a DocumentMut,
    section: &'static str,
    key: &'static str,
    invalid: &mut Vec<&'static str>,
) -> Option<&'a Item> {
    let table = doc.get(section)?;
    let Some(table) = table.as_table_like() else {
        if !invalid.contains(&section) {
            invalid.push(section);
        }
        return None;
    };
    table.get(key)
}

fn item_f64(item: &Item) -> Option<f64> {
    item.as_float()
        .or_else(|| item.as_integer().map(|n| n as f64))
}

fn read_bool(
    doc: &DocumentMut,
    section: &'static str,
    key: &'static str,
    full_name: &'static str,
    target: &mut bool,
    invalid: &mut Vec<&'static str>,
) {
    if let Some(item) = section_item(doc, section, key, invalid) {
        match item.as_bool() {
            Some(v) => *target = v,
            None => invalid.push(full_name),
        }
    }
}

fn read_i32(
    doc: &DocumentMut,
    section: &'static str,
    key: &'static str,
    full_name: &'static str,
    range: std::ops::RangeInclusive<i32>,
    target: &mut i32,
    invalid: &mut Vec<&'static str>,
) {
    if let Some(item) = section_item(doc, section, key, invalid) {
        match item.as_integer() {
            Some(v) if (*range.start() as i64..=*range.end() as i64).contains(&v) => {
                *target = v as i32;
            }
            _ => invalid.push(full_name),
        }
    }
}

fn read_seconds_ms(
    doc: &DocumentMut,
    section: &'static str,
    key: &'static str,
    full_name: &'static str,
    range: std::ops::RangeInclusive<f64>,
    target: &mut u32,
    invalid: &mut Vec<&'static str>,
) {
    if let Some(item) = section_item(doc, section, key, invalid) {
        match item_f64(item) {
            Some(v) if v.is_finite() && range.contains(&v) => {
                *target = (v * 1000.)
                    .round()
                    .clamp(*range.start() * 1000., *range.end() * 1000.)
                    as u32;
            }
            _ => invalid.push(full_name),
        }
    }
}

fn read_hotkeys(doc: &DocumentMut) -> Option<Hotkeys> {
    let defaults = Hotkeys::default();
    let Some(section) = doc.get("hotkeys") else {
        return Some(defaults);
    };
    let table = section.as_table_like()?;
    let values = ACTIONS
        .iter()
        .zip(defaults.values())
        .map(|(action, default)| match table.get(action.id) {
            Some(value) => value.as_str().map(str::to_owned),
            None => Some(default.clone()),
        })
        .collect::<Option<Vec<_>>>()?;
    Hotkeys::parse(values).ok()
}

pub fn parse(text: &str) -> LoadOutcome {
    let doc = match text.parse::<DocumentMut>() {
        Ok(doc) => doc,
        Err(err) => {
            let notice = match err.span() {
                Some(span) => {
                    let (line, col) = line_col(text, span.start);
                    LoadNotice::SyntaxError { line, col }
                }
                None => LoadNotice::ReadFailed,
            };
            return LoadOutcome {
                settings: Settings::default(),
                notice: Some(notice),
                syntax_error: true,
            };
        }
    };

    let mut settings = Settings::default();
    let mut invalid = Vec::new();

    // [general]
    if let Some(item) = section_item(&doc, "general", "language", &mut invalid) {
        match item.as_str().and_then(crate::i18n::normalize_code) {
            Some(code) => settings.language = code,
            None => invalid.push("general.language"),
        }
    }
    read_bool(
        &doc,
        "general",
        "always_on_top",
        "general.always_on_top",
        &mut settings.always_on_top,
        &mut invalid,
    );
    read_bool(
        &doc,
        "audio",
        "normalize",
        "audio.normalize",
        &mut settings.normalize,
        &mut invalid,
    );
    if let Some(item) = section_item(&doc, "general", "font_family", &mut invalid) {
        if let Some(name) = item.as_str() {
            settings.font_family = name.trim().to_owned();
        } else {
            invalid.push("general.font_family");
        }
    }
    read_i32(
        &doc,
        "general",
        "font_scale_percent",
        "general.font_scale_percent",
        90..=110,
        &mut settings.font_scale,
        &mut invalid,
    );
    if doc.contains_key("custom_theme") {
        let light = match section_item(&doc, "custom_theme", "base", &mut invalid).map(Item::as_str)
        {
            Some(Some("light")) => true,
            None | Some(Some("dark")) => false,
            _ => {
                invalid.push("custom_theme.base");
                false
            }
        };
        let mut custom = CustomTheme {
            light,
            ..Default::default()
        };
        if let Some(item) = section_item(&doc, "custom_theme", "colors", &mut invalid) {
            if let Some(colors) = item.as_table_like() {
                for spec in COLORS {
                    if let Some(item) = colors.get(spec.key) {
                        match item.as_str().and_then(|text| spec.parse(text)) {
                            Some(value) if value != spec.base(light) => {
                                custom.colors.insert(spec.key.to_owned(), value);
                            }
                            Some(_) => {}
                            None => {
                                if !invalid.contains(&"custom_theme.colors") {
                                    invalid.push("custom_theme.colors");
                                }
                            }
                        }
                    }
                }
            } else {
                invalid.push("custom_theme.colors");
            }
        }
        if doc["custom_theme"].get("base").is_some() || !custom.colors.is_empty() {
            settings.custom_theme = Some(custom);
        }
    }
    if let Some(item) = section_item(&doc, "general", "theme", &mut invalid) {
        match item.as_str().and_then(ThemeMode::from_str_value) {
            Some(mode) => settings.theme = mode,
            None => invalid.push("general.theme"),
        }
    }
    read_i32(
        &doc,
        "general",
        "recent_limit",
        "general.recent_limit",
        1..=crate::recent::MAX_LIMIT,
        &mut settings.recent_limit,
        &mut invalid,
    );
    read_bool(
        &doc,
        "general",
        "remember_recent",
        "general.remember_recent",
        &mut settings.remember_recent,
        &mut invalid,
    );
    read_bool(
        &doc,
        "general",
        "restore_volume",
        "general.restore_volume",
        &mut settings.restore_volume,
        &mut invalid,
    );
    read_bool(
        &doc,
        "general",
        "restore_speed",
        "general.restore_speed",
        &mut settings.restore_speed,
        &mut invalid,
    );
    read_bool(
        &doc,
        "general",
        "restore_loop_track",
        "general.restore_loop_track",
        &mut settings.restore_loop_track,
        &mut invalid,
    );
    read_i32(
        &doc,
        "general",
        "default_volume_percent",
        "general.default_volume_percent",
        0..=100,
        &mut settings.default_volume,
        &mut invalid,
    );

    // [audio]
    if let Some(item) = section_item(&doc, "audio", "output_device", &mut invalid) {
        match item.as_str().map(str::trim) {
            Some(v) if !v.is_empty() => settings.output_device = v.to_owned(),
            _ => invalid.push("audio.output_device"),
        }
    }

    // [playback]
    read_i32(
        &doc,
        "playback",
        "volume_percent",
        "playback.volume_percent",
        0..=100,
        &mut settings.volume,
        &mut invalid,
    );
    read_bool(
        &doc,
        "playback",
        "muted",
        "playback.muted",
        &mut settings.muted,
        &mut invalid,
    );
    if let Some(item) = section_item(&doc, "playback", "speed", &mut invalid) {
        match item_f64(item) {
            Some(v) if v.is_finite() && (0.25..=2.0).contains(&v) => {
                settings.speed = (v * 100.).round().clamp(25., 200.) as i32;
            }
            _ => invalid.push("playback.speed"),
        }
    }
    read_bool(
        &doc,
        "playback",
        "loop_track",
        "playback.loop_track",
        &mut settings.loop_track,
        &mut invalid,
    );
    read_seconds_ms(
        &doc,
        "playback",
        "skip_seconds",
        "playback.skip_seconds",
        0.1..=600.0,
        &mut settings.skip_ms,
        &mut invalid,
    );
    read_seconds_ms(
        &doc,
        "playback",
        "nudge_seconds",
        "playback.nudge_seconds",
        0.01..=60.0,
        &mut settings.nudge_ms,
        &mut invalid,
    );
    read_i32(
        &doc,
        "playback",
        "volume_step_key",
        "playback.volume_step_key",
        1..=50,
        &mut settings.volume_step_key,
        &mut invalid,
    );
    read_i32(
        &doc,
        "playback",
        "volume_step_wheel",
        "playback.volume_step_wheel",
        1..=50,
        &mut settings.volume_step_wheel,
        &mut invalid,
    );
    read_i32(
        &doc,
        "playback",
        "speed_step_percent",
        "playback.speed_step_percent",
        1..=50,
        &mut settings.speed_step_percent,
        &mut invalid,
    );
    read_seconds_ms(
        &doc,
        "playback",
        "loop_wait_seconds",
        "playback.loop_wait_seconds",
        0.0..=60.0,
        &mut settings.loop_wait_ms,
        &mut invalid,
    );

    // [waveform]
    read_bool(
        &doc,
        "waveform",
        "visible",
        "waveform.visible",
        &mut settings.waves,
        &mut invalid,
    );
    read_bool(
        &doc,
        "waveform",
        "range_percent",
        "waveform.range_percent",
        &mut settings.range_percent,
        &mut invalid,
    );
    read_seconds_ms(
        &doc,
        "waveform",
        "min_view_seconds",
        "waveform.min_view_seconds",
        0.05..=60.0,
        &mut settings.min_view_ms,
        &mut invalid,
    );
    if let Some(item) = section_item(&doc, "waveform", "zoom_factor", &mut invalid) {
        match item_f64(item) {
            Some(v) if v.is_finite() && (1.1..=10.0).contains(&v) => {
                settings.zoom_factor_x100 = (v * 100.).round().clamp(110., 1000.) as u32;
            }
            _ => invalid.push("waveform.zoom_factor"),
        }
    }
    read_seconds_ms(
        &doc,
        "waveform",
        "scroll_seconds",
        "waveform.scroll_seconds",
        0.01..=60.0,
        &mut settings.scroll_ms,
        &mut invalid,
    );
    read_bool(
        &doc,
        "waveform",
        "minimap_visible",
        "waveform.minimap_visible",
        &mut settings.minimap_visible,
        &mut invalid,
    );
    read_i32(
        &doc,
        "waveform",
        "minimap_height",
        "waveform.minimap_height",
        8..=64,
        &mut settings.minimap_height,
        &mut invalid,
    );
    read_bool(
        &doc,
        "waveform",
        "cache_enabled",
        "waveform.cache_enabled",
        &mut settings.cache_enabled,
        &mut invalid,
    );
    read_seconds_ms(
        &doc,
        "waveform",
        "cache_threshold_seconds",
        "waveform.cache_threshold_seconds",
        0.0..=3600.0,
        &mut settings.cache_threshold_ms,
        &mut invalid,
    );
    if let Some(item) = section_item(&doc, "waveform", "cache_limit_bytes", &mut invalid) {
        match item.as_integer() {
            Some(v) if v >= 0 && (v as u64) <= MAX_CACHE_LIMIT_BYTES => {
                settings.cache_limit_bytes = v as u64;
            }
            _ => invalid.push("waveform.cache_limit_bytes"),
        }
    }

    // [logging]
    read_bool(
        &doc,
        "logging",
        "enabled",
        "logging.enabled",
        &mut settings.logging,
        &mut invalid,
    );

    if let Some(hotkeys) = read_hotkeys(&doc) {
        settings.hotkeys = hotkeys;
    } else {
        invalid.push("hotkeys");
    }
    let notice = if invalid.is_empty() {
        None
    } else {
        Some(LoadNotice::InvalidKeys(invalid))
    };

    LoadOutcome {
        settings,
        notice,
        syntax_error: false,
    }
}

pub fn load() -> LoadOutcome {
    let Ok(path) = settings_path() else {
        return LoadOutcome {
            settings: Settings::default(),
            notice: Some(LoadNotice::ReadFailed),
            syntax_error: false,
        };
    };
    load_from(&path)
}

fn load_from(path: &Path) -> LoadOutcome {
    match fs::read_to_string(path) {
        Ok(text) => parse(&text),
        Err(e) if e.kind() == io::ErrorKind::NotFound => LoadOutcome {
            settings: Settings::default(),
            notice: None,
            syntax_error: false,
        },
        Err(_) => LoadOutcome {
            settings: Settings::default(),
            notice: Some(LoadNotice::ReadFailed),
            syntax_error: false,
        },
    }
}

pub(crate) fn read_doc(path: &Path) -> io::Result<DocumentMut> {
    match fs::read_to_string(path) {
        Ok(s) => s.parse().map_err(io::Error::other),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(DocumentMut::new()),
        Err(e) => Err(e),
    }
}

pub(crate) fn write_doc(path: &Path, doc: &DocumentMut) -> io::Result<()> {
    let Some(dir) = path.parent() else {
        return Err(io::Error::other("Invalid settings path"));
    };
    fs::create_dir_all(dir)?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    if let Err(e) = fs::write(&tmp, doc.to_string()) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

fn set_value(doc: &mut DocumentMut, section: &str, key: &str, mut value: Value) -> io::Result<()> {
    let table = doc
        .entry(section)
        .or_insert(Item::Table(Table::new()))
        .as_table_like_mut()
        .ok_or_else(|| io::Error::other(format!("Invalid {section} table")))?;
    if let Some(old) = table.get_mut(key) {
        if let Some(old_val) = old.as_value() {
            *value.decor_mut() = old_val.decor().clone();
        }
        *old = Item::Value(value);
    } else {
        table.insert(key, Item::Value(value));
    }
    Ok(())
}

fn write_if<T: PartialEq>(
    doc: &mut DocumentMut,
    section: &str,
    key: &str,
    initial: &T,
    current: &T,
    to_value: impl FnOnce(&T) -> Value,
    changed: &mut bool,
) -> io::Result<()> {
    if current != initial {
        set_value(doc, section, key, to_value(current))?;
        *changed = true;
    }
    Ok(())
}

fn apply_diff(doc: &mut DocumentMut, initial: &Settings, current: &Settings) -> io::Result<bool> {
    let mut changed = false;
    write_if(
        doc,
        "general",
        "font_family",
        &initial.font_family,
        &current.font_family,
        |v| Value::from(v.as_str()),
        &mut changed,
    )?;
    write_if(
        doc,
        "general",
        "font_scale_percent",
        &initial.font_scale,
        &current.font_scale,
        |&v| Value::from(i64::from(v)),
        &mut changed,
    )?;
    if initial.custom_theme != current.custom_theme {
        if let Some(custom) = &current.custom_theme {
            let base = if custom.light { "light" } else { "dark" };
            if initial
                .custom_theme
                .as_ref()
                .is_none_or(|previous| previous.light != custom.light)
            {
                set_value(doc, "custom_theme", "base", Value::from(base))?;
            }
        } else if let Some(table) = doc
            .get_mut("custom_theme")
            .and_then(Item::as_table_like_mut)
        {
            table.remove("base");
        }
        for spec in COLORS {
            let before = initial
                .custom_theme
                .as_ref()
                .and_then(|p| p.colors.get(spec.key));
            let after = current
                .custom_theme
                .as_ref()
                .and_then(|p| p.colors.get(spec.key));
            if before == after {
                continue;
            }
            let theme = doc["custom_theme"]
                .as_table_like_mut()
                .ok_or_else(|| io::Error::other("Invalid custom_theme table"))?;
            if let Some(&value) = after {
                if !theme.contains_key("colors") {
                    theme.insert("colors", Item::Table(Table::new()));
                }
                let colors = theme
                    .get_mut("colors")
                    .and_then(Item::as_table_like_mut)
                    .ok_or_else(|| io::Error::other("Invalid custom_theme.colors table"))?;
                let mut value = Value::from(spec.format(value));
                if let Some(old) = colors.get(spec.key).and_then(Item::as_value) {
                    *value.decor_mut() = old.decor().clone();
                }
                colors.insert(spec.key, Item::Value(value));
            } else if let Some(colors) = theme.get_mut("colors").and_then(Item::as_table_like_mut) {
                colors.remove(spec.key);
            }
        }
        changed = true;
    }
    // [general]
    write_if(
        doc,
        "general",
        "always_on_top",
        &initial.always_on_top,
        &current.always_on_top,
        |&v| Value::from(v),
        &mut changed,
    )?;
    write_if(
        doc,
        "audio",
        "normalize",
        &initial.normalize,
        &current.normalize,
        |&v| Value::from(v),
        &mut changed,
    )?;
    write_if(
        doc,
        "general",
        "language",
        &initial.language,
        &current.language,
        |v| Value::from(v.as_str()),
        &mut changed,
    )?;
    write_if(
        doc,
        "general",
        "theme",
        &initial.theme,
        &current.theme,
        |&v| Value::from(v.as_str()),
        &mut changed,
    )?;
    write_if(
        doc,
        "general",
        "recent_limit",
        &initial.recent_limit,
        &current.recent_limit,
        |&v| Value::from(v as i64),
        &mut changed,
    )?;
    write_if(
        doc,
        "general",
        "remember_recent",
        &initial.remember_recent,
        &current.remember_recent,
        |&v| Value::from(v),
        &mut changed,
    )?;
    write_if(
        doc,
        "general",
        "restore_volume",
        &initial.restore_volume,
        &current.restore_volume,
        |&v| Value::from(v),
        &mut changed,
    )?;
    write_if(
        doc,
        "general",
        "restore_speed",
        &initial.restore_speed,
        &current.restore_speed,
        |&v| Value::from(v),
        &mut changed,
    )?;
    write_if(
        doc,
        "general",
        "restore_loop_track",
        &initial.restore_loop_track,
        &current.restore_loop_track,
        |&v| Value::from(v),
        &mut changed,
    )?;
    write_if(
        doc,
        "general",
        "default_volume_percent",
        &initial.default_volume,
        &current.default_volume,
        |&v| Value::from(v as i64),
        &mut changed,
    )?;
    // [audio]
    write_if(
        doc,
        "audio",
        "output_device",
        &initial.output_device,
        &current.output_device,
        |v| Value::from(v.as_str()),
        &mut changed,
    )?;
    // [playback]
    write_if(
        doc,
        "playback",
        "volume_percent",
        &initial.volume,
        &current.volume,
        |&v| Value::from(v as i64),
        &mut changed,
    )?;
    write_if(
        doc,
        "playback",
        "muted",
        &initial.muted,
        &current.muted,
        |&v| Value::from(v),
        &mut changed,
    )?;
    write_if(
        doc,
        "playback",
        "speed",
        &initial.speed,
        &current.speed,
        |&v| Value::from(v as f64 / 100.),
        &mut changed,
    )?;
    write_if(
        doc,
        "playback",
        "loop_track",
        &initial.loop_track,
        &current.loop_track,
        |&v| Value::from(v),
        &mut changed,
    )?;
    write_if(
        doc,
        "playback",
        "skip_seconds",
        &initial.skip_ms,
        &current.skip_ms,
        |&v| Value::from(v as f64 / 1000.),
        &mut changed,
    )?;
    write_if(
        doc,
        "playback",
        "nudge_seconds",
        &initial.nudge_ms,
        &current.nudge_ms,
        |&v| Value::from(v as f64 / 1000.),
        &mut changed,
    )?;
    write_if(
        doc,
        "playback",
        "volume_step_key",
        &initial.volume_step_key,
        &current.volume_step_key,
        |&v| Value::from(v as i64),
        &mut changed,
    )?;
    write_if(
        doc,
        "playback",
        "volume_step_wheel",
        &initial.volume_step_wheel,
        &current.volume_step_wheel,
        |&v| Value::from(v as i64),
        &mut changed,
    )?;
    write_if(
        doc,
        "playback",
        "speed_step_percent",
        &initial.speed_step_percent,
        &current.speed_step_percent,
        |&v| Value::from(v as i64),
        &mut changed,
    )?;
    write_if(
        doc,
        "playback",
        "loop_wait_seconds",
        &initial.loop_wait_ms,
        &current.loop_wait_ms,
        |&v| Value::from(v as f64 / 1000.),
        &mut changed,
    )?;
    // [waveform]
    write_if(
        doc,
        "waveform",
        "visible",
        &initial.waves,
        &current.waves,
        |&v| Value::from(v),
        &mut changed,
    )?;
    write_if(
        doc,
        "waveform",
        "range_percent",
        &initial.range_percent,
        &current.range_percent,
        |&v| Value::from(v),
        &mut changed,
    )?;
    write_if(
        doc,
        "waveform",
        "min_view_seconds",
        &initial.min_view_ms,
        &current.min_view_ms,
        |&v| Value::from(v as f64 / 1000.),
        &mut changed,
    )?;
    write_if(
        doc,
        "waveform",
        "zoom_factor",
        &initial.zoom_factor_x100,
        &current.zoom_factor_x100,
        |&v| Value::from(v as f64 / 100.),
        &mut changed,
    )?;
    write_if(
        doc,
        "waveform",
        "scroll_seconds",
        &initial.scroll_ms,
        &current.scroll_ms,
        |&v| Value::from(v as f64 / 1000.),
        &mut changed,
    )?;
    write_if(
        doc,
        "waveform",
        "minimap_visible",
        &initial.minimap_visible,
        &current.minimap_visible,
        |&v| Value::from(v),
        &mut changed,
    )?;
    write_if(
        doc,
        "waveform",
        "minimap_height",
        &initial.minimap_height,
        &current.minimap_height,
        |&v| Value::from(v as i64),
        &mut changed,
    )?;
    write_if(
        doc,
        "waveform",
        "cache_enabled",
        &initial.cache_enabled,
        &current.cache_enabled,
        |&v| Value::from(v),
        &mut changed,
    )?;
    write_if(
        doc,
        "waveform",
        "cache_threshold_seconds",
        &initial.cache_threshold_ms,
        &current.cache_threshold_ms,
        |&v| Value::from(v as f64 / 1000.),
        &mut changed,
    )?;
    write_if(
        doc,
        "waveform",
        "cache_limit_bytes",
        &initial.cache_limit_bytes,
        &current.cache_limit_bytes,
        |&v| Value::from(v as i64),
        &mut changed,
    )?;
    // [logging]
    write_if(
        doc,
        "logging",
        "enabled",
        &initial.logging,
        &current.logging,
        |&v| Value::from(v),
        &mut changed,
    )?;
    if current.hotkeys != initial.hotkeys {
        let valid_on_disk = read_hotkeys(doc).is_some();
        for ((action, before), after) in ACTIONS
            .iter()
            .zip(initial.hotkeys.values())
            .zip(current.hotkeys.values())
        {
            if before != after || !valid_on_disk {
                set_value(doc, "hotkeys", action.id, Value::from(after.as_str()))?;
                changed = true;
            }
        }
    }
    Ok(changed)
}

pub fn save_changes(initial: &Settings, current: &Settings) -> io::Result<bool> {
    if initial == current {
        return Ok(false);
    }
    let path = settings_path()?;
    save_changes_to(&path, initial, current)
}

pub fn format_seconds(ms: u32) -> String {
    if ms.is_multiple_of(1000) {
        format!("{}.0", ms / 1000)
    } else {
        let mut s = format!("{:.3}", ms as f64 / 1000.);
        while s.ends_with('0') {
            s.pop();
        }
        s
    }
}

pub fn parse_seconds(
    text: &str,
    min_sec: f64,
    max_sec: f64,
    label_key: &'static str,
) -> Result<u32, FormError> {
    let err = || FormError::SecondsRange {
        label_key,
        min_sec,
        max_sec,
    };
    let v = text.trim().parse::<f64>().map_err(|_| err())?;
    if !v.is_finite() || !(min_sec..=max_sec).contains(&v) {
        return Err(err());
    }
    Ok((v * 1000.).round().clamp(min_sec * 1000., max_sec * 1000.) as u32)
}

pub fn format_zoom_factor(x100: u32) -> String {
    if x100.is_multiple_of(100) {
        format!("{}.0", x100 / 100)
    } else {
        let mut s = format!("{:.2}", x100 as f64 / 100.);
        while s.ends_with('0') {
            s.pop();
        }
        s
    }
}

pub fn parse_zoom_factor(text: &str) -> Result<u32, FormError> {
    let v = text
        .trim()
        .parse::<f64>()
        .map_err(|_| FormError::ZoomFactorRange)?;
    if !v.is_finite() || !(1.1..=10.0).contains(&v) {
        return Err(FormError::ZoomFactorRange);
    }
    Ok((v * 100.).round().clamp(110., 1000.) as u32)
}

pub fn parse_int_range(
    text: &str,
    min: i32,
    max: i32,
    label_key: &'static str,
) -> Result<i32, FormError> {
    let err = || FormError::IntRange {
        label_key,
        min,
        max,
    };
    let v = text.trim().parse::<i32>().map_err(|_| err())?;
    if !(min..=max).contains(&v) {
        return Err(err());
    }
    Ok(v)
}

pub fn split_cache_limit(bytes: u64) -> (String, i32) {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * 1024;
    const GIB: u64 = 1024 * 1024 * 1024;
    if bytes == 0 {
        return ("0".into(), 1);
    }
    if bytes.is_multiple_of(GIB) {
        return ((bytes / GIB).to_string(), 2);
    }
    if bytes.is_multiple_of(MIB) {
        return ((bytes / MIB).to_string(), 1);
    }
    if bytes.is_multiple_of(KIB) {
        return ((bytes / KIB).to_string(), 0);
    }
    (format!("{:.1}", bytes as f64 / KIB as f64), 0)
}

pub fn parse_cache_limit(text: &str, unit: i32) -> Result<u64, FormError> {
    let v = text
        .trim()
        .parse::<f64>()
        .map_err(|_| FormError::CacheLimitNumber)?;
    let scale = match unit {
        0 => 1024.0,
        1 => 1024.0 * 1024.0,
        2 => 1024.0 * 1024.0 * 1024.0,
        _ => return Err(FormError::CacheLimitUnit),
    };
    let bytes = v * scale;
    if !v.is_finite() || v < 0.0 || !bytes.is_finite() || bytes > MAX_CACHE_LIMIT_BYTES as f64 {
        return Err(FormError::CacheLimitRange);
    }
    Ok(bytes.round() as u64)
}

fn save_changes_to(path: &Path, initial: &Settings, current: &Settings) -> io::Result<bool> {
    if initial == current {
        return Ok(false);
    }
    let mut doc = read_doc(path)?;
    if !apply_diff(&mut doc, initial, current)? {
        return Ok(false);
    }
    write_doc(path, &doc)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_settings_path(tag: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir()
            .join(format!(
                "rusty-potato-settings-{tag}-{}-{stamp}",
                std::process::id()
            ))
            .join("settings.toml")
    }

    #[test]
    fn toggle_keeps_comments_and_other_sections() {
        let text =
            "# preferences\n[logging]\n# timings\nenabled = false  # local\n[other]\nvolume = 42\n";
        let mut doc: DocumentMut = text.parse().unwrap();
        set_value(&mut doc, "logging", "enabled", Value::from(true)).unwrap();
        assert_eq!(doc.to_string(), text.replace("false", "true"));
    }

    #[test]
    fn speed_update_preserves_comments_order_and_untouched_values() {
        let text = "\
# user header
[playback]
# startup volume
volume_percent = 65  # favorite
speed = 1.0  # normal speed
loop_track = true

[waveform]
visible = false  # compact

[custom]
note = \"keep\"
";
        let loaded = parse(text);
        assert!(loaded.notice.is_none());
        assert!(!loaded.syntax_error);
        assert_eq!(
            loaded.settings,
            Settings {
                volume: 65,
                speed: 100,
                loop_track: true,
                waves: false,
                ..Settings::default()
            }
        );

        let mut updated = loaded.settings.clone();
        updated.speed = 125;
        let mut doc: DocumentMut = text.parse().unwrap();
        assert!(apply_diff(&mut doc, &loaded.settings, &updated).unwrap());
        assert_eq!(doc.to_string(), text.replace("1.0", "1.25"));
    }

    #[test]
    fn unchanged_settings_do_not_modify_document_or_create_file() {
        let path = temp_settings_path("unchanged");
        let defaults = Settings::default();
        assert!(!save_changes_to(&path, &defaults, &defaults).unwrap());
        assert!(!path.exists());
    }

    #[test]
    fn syntax_error_reports_line_and_refuses_overwrite() {
        let path = temp_settings_path("syntax");
        let broken = "[playback]\nvolume_percent = 50\nspeed = [invalid\n";
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, broken).unwrap();

        let loaded = load_from(&path);
        assert!(loaded.syntax_error);
        assert_eq!(loaded.settings, Settings::default());
        assert!(matches!(
            loaded.notice,
            Some(LoadNotice::SyntaxError { line: 3, .. })
        ));

        let modified = Settings {
            volume: 40,
            ..Settings::default()
        };
        assert!(save_changes_to(&path, &Settings::default(), &modified).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), broken);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn out_of_range_values_fall_back_per_field_without_losing_valid_ones() {
        let text = "\
[general]
default_volume_percent = 120

[audio]
output_device = \"   \"

[playback]
volume_percent = 150
muted = true
speed = 2.5
loop_track = \"yes\"
skip_seconds = 0
volume_step_key = 99

[waveform]
visible = false
minimap_height = 4
zoom_factor = 1.0
cache_enabled = \"on\"
cache_threshold_seconds = -0.5
cache_limit_bytes = -1
";
        let loaded = parse(text);
        assert!(!loaded.syntax_error);
        assert_eq!(loaded.settings.default_volume, 80);
        assert_eq!(loaded.settings.output_device, "default");
        assert_eq!(loaded.settings.volume, 80);
        assert!(loaded.settings.muted);
        assert_eq!(loaded.settings.speed, 100);
        assert!(!loaded.settings.loop_track);
        assert_eq!(loaded.settings.skip_ms, 5_000);
        assert_eq!(loaded.settings.volume_step_key, 5);
        assert!(!loaded.settings.waves);
        assert_eq!(loaded.settings.minimap_height, 16);
        assert_eq!(loaded.settings.zoom_factor_x100, 200);
        assert!(loaded.settings.cache_enabled);
        assert_eq!(loaded.settings.cache_threshold_ms, DEFAULT_THRESHOLD_MS);
        assert_eq!(loaded.settings.cache_limit_bytes, DEFAULT_LIMIT_BYTES);
        let Some(LoadNotice::InvalidKeys(keys)) = loaded.notice else {
            panic!("expected InvalidKeys notice, got {:?}", loaded.notice);
        };
        for key in [
            "general.default_volume_percent",
            "audio.output_device",
            "playback.volume_percent",
            "playback.speed",
            "playback.loop_track",
            "playback.skip_seconds",
            "playback.volume_step_key",
            "waveform.minimap_height",
            "waveform.zoom_factor",
            "waveform.cache_enabled",
            "waveform.cache_threshold_seconds",
            "waveform.cache_limit_bytes",
        ] {
            assert!(keys.contains(&key), "missing {key} in {keys:?}");
        }
    }

    #[test]
    fn startup_restore_flags_control_initial_runtime_values() {
        let s = Settings {
            restore_volume: false,
            restore_speed: false,
            restore_loop_track: false,
            default_volume: 57,
            volume: 30,
            muted: true,
            speed: 150,
            loop_track: true,
            ..Settings::default()
        };
        assert_eq!(s.startup_volume(), (57, false));
        assert_eq!(s.startup_speed(), 100);
        assert!(!s.startup_loop_track());

        let restored = Settings {
            restore_volume: true,
            restore_speed: true,
            restore_loop_track: true,
            ..s
        };
        assert_eq!(restored.startup_volume(), (30, true));
        assert_eq!(restored.startup_speed(), 150);
        assert!(restored.startup_loop_track());
    }

    #[test]
    fn boundary_and_extended_values_round_trip_on_disk() {
        let path = temp_settings_path("roundtrip");
        let loaded = parse("[playback]\nvolume_percent = 0\nspeed = 2\n");
        assert!(loaded.notice.is_none());
        assert_eq!(loaded.settings.volume, 0);
        assert_eq!(loaded.settings.speed, 200);

        let initial = Settings::default();
        assert_eq!(initial.cache_limit_bytes, 3 * 1024 * 1024);
        let next = Settings {
            language: "en_us".into(),
            theme: ThemeMode::Custom,
            font_family: "Arial".into(),
            font_scale: 110,
            custom_theme: Some(CustomTheme {
                light: true,
                colors: [("wave_fg".into(), 0x123456ff)].into(),
            }),
            always_on_top: true,
            normalize: true,
            restore_volume: false,
            restore_speed: false,
            restore_loop_track: false,
            default_volume: 55,
            remember_recent: false,
            recent_limit: 12,
            output_device: "USB DAC (Audio)".into(),
            volume: 48,
            muted: true,
            speed: 25,
            loop_track: true,
            skip_ms: 10_000,
            nudge_ms: 50,
            volume_step_key: 10,
            volume_step_wheel: 2,
            speed_step_percent: 10,
            loop_wait_ms: 3_000,
            waves: false,
            range_percent: true,
            min_view_ms: 500,
            zoom_factor_x100: 150,
            scroll_ms: 500,
            minimap_visible: false,
            minimap_height: 32,
            cache_enabled: false,
            cache_threshold_ms: 2500,
            cache_limit_bytes: 10 * 1024 * 1024,
            logging: false,
            hotkeys: parse("[hotkeys]\nplay = \"Shift+Space\"\nmute = \"\"")
                .settings
                .hotkeys,
        };
        assert!(save_changes_to(&path, &initial, &next).unwrap());
        let reloaded = load_from(&path);
        assert!(reloaded.notice.is_none());
        assert_eq!(reloaded.settings, next);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn hotkey_conflicts_use_defaults_and_valid_edits_repair_the_table() {
        let mut doc: DocumentMut = "[hotkeys]\nplay = \"M\" # custom\nunknown = \"value\"\n"
            .parse()
            .unwrap();
        let loaded = parse(&doc.to_string());
        assert_eq!(
            loaded.notice,
            Some(LoadNotice::InvalidKeys(vec!["hotkeys"]))
        );
        let initial = loaded.settings;
        assert_eq!(initial.hotkeys, Hotkeys::default());
        let mut current = initial.clone();
        current.hotkeys = parse("[hotkeys]\nstop = \"F5\"").settings.hotkeys;
        assert!(apply_diff(&mut doc, &initial, &current).unwrap());
        assert_eq!(read_hotkeys(&doc), Some(current.hotkeys));
        assert!(doc.to_string().contains("play = \"Space\" # custom"));
        assert!(doc.to_string().contains("unknown = \"value\""));
    }

    #[test]
    fn normalization_and_window_level_are_opt_in() {
        for input in ["", "[audio]\nnormalize=1\n[general]\nalways_on_top='yes'"] {
            let loaded = parse(input);
            assert!(!loaded.settings.normalize && !loaded.settings.always_on_top);
            assert_eq!(loaded.notice.is_some(), !input.is_empty());
        }
    }

    #[test]
    fn custom_theme_updates_only_edited_colors_and_can_reset() {
        let text = "[general]\ntheme = 'custom'\n[custom_theme]\nbase = 'light'\n[custom_theme.colors]\nwave_fg = '#123456' # keep this\nfuture_color = '#111111'\nloop_fill = '#ABCDEF40'\n";
        let mut doc = text.parse::<DocumentMut>().unwrap();
        let before = parse(text).settings;
        let mut after = before.clone();
        let palette = after.custom_theme.as_mut().unwrap();
        palette.colors.insert("wave_fg".into(), 0x334455ff);
        palette.colors.remove("loop_fill");
        assert!(apply_diff(&mut doc, &before, &after).unwrap());
        let serialized = doc.to_string();
        assert!(serialized.contains("# keep this"));
        assert!(serialized.contains("future_color"));
        assert!(!serialized.contains("loop_fill"));
        assert_eq!(parse(&serialized).settings, after);

        let restored = Settings {
            custom_theme: None,
            theme: ThemeMode::System,
            ..after.clone()
        };
        assert!(apply_diff(&mut doc, &after, &restored).unwrap());
        assert_eq!(parse(&doc.to_string()).settings, restored);
        assert!(doc.to_string().contains("future_color"));
    }

    #[test]
    fn invalid_custom_values_fall_back_individually() {
        let loaded = parse(
            "[general]\ntheme = 'custom'\n[custom_theme]\nbase = 'broken'\n[custom_theme.colors]\nwave_fg = '#ABCDEF12'\nloop_fill = '#ABCDEF12'\n",
        );
        let theme = loaded.settings.custom_theme.unwrap();
        assert!(!theme.light);
        assert!(!theme.colors.contains_key("wave_fg"));
        assert_eq!(theme.colors["loop_fill"], 0xabcdef12);
        assert!(loaded.notice.is_some());
    }

    #[test]
    fn theme_mode_parses_resolves_and_falls_back_to_system() {
        assert_eq!(Settings::default().theme, ThemeMode::System);
        assert_eq!(
            parse("[general]\ntheme = \"light\"").settings.theme,
            ThemeMode::Light
        );
        assert_eq!(
            parse("[general]\ntheme = \"DARK\"").settings.theme,
            ThemeMode::Dark
        );
        assert_eq!(
            parse("[general]\ntheme = \"system\"").settings.theme,
            ThemeMode::System
        );

        let invalid = parse("[general]\ntheme = \"sepia\"");
        assert_eq!(invalid.settings.theme, ThemeMode::System);
        assert_eq!(
            invalid.notice,
            Some(LoadNotice::InvalidKeys(vec!["general.theme"]))
        );

        assert!(ThemeMode::Light.resolve_light(false));
        assert!(!ThemeMode::Dark.resolve_light(true));
        assert!(ThemeMode::System.resolve_light(true));
        assert!(!ThemeMode::System.resolve_light(false));

        for mode in [ThemeMode::Light, ThemeMode::Dark, ThemeMode::System] {
            assert_eq!(ThemeMode::from_index(mode.to_index()), mode);
        }
    }

    #[test]
    fn language_setting_normalizes_and_rejects_invalid_values() {
        assert_eq!(Settings::default().language, "system");
        assert_eq!(
            parse("[general]\nlanguage = \"en-US\"").settings.language,
            "en_us"
        );
        assert_eq!(
            parse("[general]\nlanguage = \"ja_jp\"").settings.language,
            "ja_jp"
        );
        for invalid in ["\"\"", "\"ja/jp\"", "123"] {
            let loaded = parse(&format!("[general]\nlanguage = {invalid}"));
            assert_eq!(loaded.settings.language, "system");
            assert_eq!(
                loaded.notice,
                Some(LoadNotice::InvalidKeys(vec!["general.language"]))
            );
        }
    }

    #[test]
    fn invalid_recent_limits_keep_the_default() {
        for invalid in ["0", "501", "\"50\""] {
            let loaded = parse(&format!("[general]\nrecent_limit = {invalid}"));
            assert_eq!(loaded.settings.recent_limit, crate::recent::DEFAULT_LIMIT);
            assert_eq!(
                loaded.notice,
                Some(LoadNotice::InvalidKeys(vec!["general.recent_limit"]))
            );
        }
    }

    #[test]
    fn loop_wait_seconds_parses_boundaries_and_rejects_out_of_range() {
        assert_eq!(Settings::default().loop_wait_ms, 0);
        let zero = parse("[playback]\nloop_wait_seconds = 0");
        assert!(zero.notice.is_none());
        assert_eq!(zero.settings.loop_wait_ms, 0);

        let max = parse("[playback]\nloop_wait_seconds = 60.0");
        assert!(max.notice.is_none());
        assert_eq!(max.settings.loop_wait_ms, 60_000);

        for invalid in ["-0.1", "60.1", "\"1.0\""] {
            let loaded = parse(&format!("[playback]\nloop_wait_seconds = {invalid}"));
            assert_eq!(loaded.settings.loop_wait_ms, 0);
            assert_eq!(
                loaded.notice,
                Some(LoadNotice::InvalidKeys(vec!["playback.loop_wait_seconds"]))
            );
        }
    }

    #[test]
    fn form_helpers_convert_and_validate_units_and_ranges() {
        assert_eq!(format_seconds(1000), "1.0");
        assert_eq!(format_seconds(500), "0.5");
        assert_eq!(format_seconds(250), "0.25");
        assert_eq!(
            parse_seconds("1.0", 0.0, 3600.0, "settings.cache_threshold"),
            Ok(1000)
        );
        assert_eq!(
            parse_seconds("0.1", 0.01, 60.0, "settings.nudge_seconds"),
            Ok(100)
        );
        assert!(parse_seconds("-0.1", 0.0, 3600.0, "settings.cache_threshold").is_err());

        assert_eq!(format_zoom_factor(200), "2.0");
        assert_eq!(format_zoom_factor(150), "1.5");
        assert_eq!(parse_zoom_factor("2.5"), Ok(250));
        assert!(parse_zoom_factor("1.0").is_err());
        assert!(parse_zoom_factor("11").is_err());

        assert_eq!(split_cache_limit(3 * 1024 * 1024), ("3".into(), 1));
        assert_eq!(split_cache_limit(2 * 1024 * 1024 * 1024), ("2".into(), 2));
        assert_eq!(split_cache_limit(256 * 1024), ("256".into(), 0));
        assert_eq!(split_cache_limit(0), ("0".into(), 1));
        assert_eq!(parse_cache_limit("3", 1), Ok(3 * 1024 * 1024));
        assert!(parse_cache_limit("-1", 1).is_err());

        assert_eq!(
            parse_int_range("16", 8, 64, "settings.minimap_height"),
            Ok(16)
        );
        assert!(parse_int_range("7", 8, 64, "settings.minimap_height").is_err());
        assert!(parse_int_range("65", 8, 64, "settings.minimap_height").is_err());
    }
}
