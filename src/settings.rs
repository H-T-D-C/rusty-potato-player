use crate::waveform::cache::{DEFAULT_LIMIT_BYTES, DEFAULT_THRESHOLD_MS};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use toml_edit::{DocumentMut, Item, Table, Value};

const MAX_CACHE_LIMIT_BYTES: u64 = 1024 * 1024 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub output_device: String,
    pub volume: i32,
    pub muted: bool,
    pub speed: i32,
    pub loop_track: bool,
    pub waves: bool,
    pub cache_enabled: bool,
    pub cache_threshold_ms: u32,
    pub cache_limit_bytes: u64,
    pub logging: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            output_device: "default".into(),
            volume: 80,
            muted: false,
            speed: 100,
            loop_track: false,
            waves: true,
            cache_enabled: true,
            cache_threshold_ms: DEFAULT_THRESHOLD_MS,
            cache_limit_bytes: DEFAULT_LIMIT_BYTES,
            logging: false,
        }
    }
}

pub struct LoadOutcome {
    pub settings: Settings,
    pub notice: Option<String>,
    pub syntax_error: bool,
}

pub fn data_dir() -> io::Result<PathBuf> {
    Ok(std::env::current_exe()?.with_file_name("data"))
}

fn settings_path() -> io::Result<PathBuf> {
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

pub fn parse(text: &str) -> LoadOutcome {
    let doc = match text.parse::<DocumentMut>() {
        Ok(doc) => doc,
        Err(err) => {
            let notice = match err.span() {
                Some(span) => {
                    let (line, col) = line_col(text, span.start);
                    format!(
                        "settings.toml の {line} 行 {col} 列目を確認してください。今回は既定値を使用します"
                    )
                }
                None => "settings.toml を読み込めません。今回は既定値を使用します".into(),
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

    if let Some(item) = section_item(&doc, "audio", "output_device", &mut invalid) {
        match item.as_str().map(str::trim) {
            Some(v) if !v.is_empty() => settings.output_device = v.to_owned(),
            _ => invalid.push("audio.output_device"),
        }
    }
    if let Some(item) = section_item(&doc, "playback", "volume_percent", &mut invalid) {
        match item.as_integer() {
            Some(v) if (0..=100).contains(&v) => settings.volume = v as i32,
            _ => invalid.push("playback.volume_percent"),
        }
    }
    if let Some(item) = section_item(&doc, "playback", "muted", &mut invalid) {
        match item.as_bool() {
            Some(v) => settings.muted = v,
            None => invalid.push("playback.muted"),
        }
    }
    if let Some(item) = section_item(&doc, "playback", "speed", &mut invalid) {
        let value = item
            .as_float()
            .or_else(|| item.as_integer().map(|n| n as f64));
        match value {
            Some(v) if v.is_finite() && (0.25..=2.0).contains(&v) => {
                settings.speed = (v * 100.).round().clamp(25., 200.) as i32;
            }
            _ => invalid.push("playback.speed"),
        }
    }
    if let Some(item) = section_item(&doc, "playback", "loop_track", &mut invalid) {
        match item.as_bool() {
            Some(v) => settings.loop_track = v,
            None => invalid.push("playback.loop_track"),
        }
    }
    if let Some(item) = section_item(&doc, "waveform", "visible", &mut invalid) {
        match item.as_bool() {
            Some(v) => settings.waves = v,
            None => invalid.push("waveform.visible"),
        }
    }
    if let Some(item) = section_item(&doc, "waveform", "cache_enabled", &mut invalid) {
        match item.as_bool() {
            Some(v) => settings.cache_enabled = v,
            None => invalid.push("waveform.cache_enabled"),
        }
    }
    if let Some(item) = section_item(&doc, "waveform", "cache_threshold_seconds", &mut invalid) {
        let value = item
            .as_float()
            .or_else(|| item.as_integer().map(|n| n as f64));
        match value {
            Some(v) if v.is_finite() && (0.0..=3600.0).contains(&v) => {
                settings.cache_threshold_ms = (v * 1000.).round().clamp(0., 3_600_000.) as u32;
            }
            _ => invalid.push("waveform.cache_threshold_seconds"),
        }
    }
    if let Some(item) = section_item(&doc, "waveform", "cache_limit_bytes", &mut invalid) {
        match item.as_integer() {
            Some(v) if v >= 0 && (v as u64) <= MAX_CACHE_LIMIT_BYTES => {
                settings.cache_limit_bytes = v as u64;
            }
            _ => invalid.push("waveform.cache_limit_bytes"),
        }
    }
    if let Some(item) = section_item(&doc, "logging", "enabled", &mut invalid) {
        match item.as_bool() {
            Some(v) => settings.logging = v,
            None => invalid.push("logging.enabled"),
        }
    }

    let notice = if invalid.is_empty() {
        None
    } else {
        Some(format!(
            "settings.toml の {} が不正なため既定値を使用します",
            invalid.join("、")
        ))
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
            notice: Some("settings.toml を読み込めません。今回は既定値を使用します".into()),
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
            notice: Some("settings.toml を読み込めません。今回は既定値を使用します".into()),
            syntax_error: false,
        },
    }
}

fn read_doc(path: &Path) -> io::Result<DocumentMut> {
    match fs::read_to_string(path) {
        Ok(s) => s.parse().map_err(io::Error::other),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(DocumentMut::new()),
        Err(e) => Err(e),
    }
}

fn write_doc(path: &Path, doc: &DocumentMut) -> io::Result<()> {
    let Some(dir) = path.parent() else {
        return Err(io::Error::other("Invalid settings path"));
    };
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("settings.{}.tmp", std::process::id()));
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

fn apply_diff(doc: &mut DocumentMut, initial: &Settings, current: &Settings) -> io::Result<bool> {
    let mut changed = false;
    if current.output_device != initial.output_device {
        set_value(
            doc,
            "audio",
            "output_device",
            Value::from(current.output_device.as_str()),
        )?;
        changed = true;
    }
    if current.volume != initial.volume {
        set_value(
            doc,
            "playback",
            "volume_percent",
            Value::from(current.volume as i64),
        )?;
        changed = true;
    }
    if current.muted != initial.muted {
        set_value(doc, "playback", "muted", Value::from(current.muted))?;
        changed = true;
    }
    if current.speed != initial.speed {
        set_value(
            doc,
            "playback",
            "speed",
            Value::from(current.speed as f64 / 100.),
        )?;
        changed = true;
    }
    if current.loop_track != initial.loop_track {
        set_value(
            doc,
            "playback",
            "loop_track",
            Value::from(current.loop_track),
        )?;
        changed = true;
    }
    if current.waves != initial.waves {
        set_value(doc, "waveform", "visible", Value::from(current.waves))?;
        changed = true;
    }
    if current.cache_enabled != initial.cache_enabled {
        set_value(
            doc,
            "waveform",
            "cache_enabled",
            Value::from(current.cache_enabled),
        )?;
        changed = true;
    }
    if current.cache_threshold_ms != initial.cache_threshold_ms {
        set_value(
            doc,
            "waveform",
            "cache_threshold_seconds",
            Value::from(current.cache_threshold_ms as f64 / 1000.),
        )?;
        changed = true;
    }
    if current.cache_limit_bytes != initial.cache_limit_bytes {
        set_value(
            doc,
            "waveform",
            "cache_limit_bytes",
            Value::from(current.cache_limit_bytes as i64),
        )?;
        changed = true;
    }
    if current.logging != initial.logging {
        set_value(doc, "logging", "enabled", Value::from(current.logging))?;
        changed = true;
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

pub fn format_threshold_seconds(ms: u32) -> String {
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

pub fn parse_threshold_seconds(text: &str) -> Result<u32, &'static str> {
    let v = text
        .trim()
        .parse::<f64>()
        .map_err(|_| "生成時間の下限は 0〜3600 秒の数値で入力してください")?;
    if !v.is_finite() || !(0.0..=3600.0).contains(&v) {
        return Err("生成時間の下限は 0〜3600 秒の数値で入力してください");
    }
    Ok((v * 1000.).round().clamp(0., 3_600_000.) as u32)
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

pub fn parse_cache_limit(text: &str, unit: i32) -> Result<u64, &'static str> {
    let v = text
        .trim()
        .parse::<f64>()
        .map_err(|_| "キャッシュ上限は 0 以上の数値で入力してください")?;
    let scale = match unit {
        0 => 1024.0,
        1 => 1024.0 * 1024.0,
        2 => 1024.0 * 1024.0 * 1024.0,
        _ => return Err("キャッシュ上限の単位が不正です"),
    };
    let bytes = v * scale;
    if !v.is_finite() || v < 0.0 || !bytes.is_finite() || bytes > MAX_CACHE_LIMIT_BYTES as f64 {
        return Err("キャッシュ上限は 0〜1024 GB の範囲で入力してください");
    }
    Ok(bytes.round() as u64)
}

pub fn parse_volume(text: &str) -> Result<i32, &'static str> {
    let v = text
        .trim()
        .parse::<i32>()
        .map_err(|_| "音量は 0〜100 の整数で入力してください")?;
    if !(0..=100).contains(&v) {
        return Err("音量は 0〜100 の整数で入力してください");
    }
    Ok(v)
}

pub fn parse_speed(text: &str) -> Result<i32, &'static str> {
    let v = text
        .trim()
        .parse::<f64>()
        .map_err(|_| "再生速度は 0.25〜2.00 の数値で入力してください")?;
    if !v.is_finite() || !(0.25..=2.0).contains(&v) {
        return Err("再生速度は 0.25〜2.00 の数値で入力してください");
    }
    Ok((v * 100.).round().clamp(25., 200.) as i32)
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
                output_device: "default".into(),
                volume: 65,
                muted: false,
                speed: 100,
                loop_track: true,
                waves: false,
                cache_enabled: true,
                cache_threshold_ms: DEFAULT_THRESHOLD_MS,
                cache_limit_bytes: DEFAULT_LIMIT_BYTES,
                logging: false,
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
        let notice = loaded.notice.unwrap();
        assert!(notice.contains("3 行"), "unexpected notice: {notice}");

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
[audio]
output_device = \"   \"

[playback]
volume_percent = 150
muted = true
speed = 2.5
loop_track = \"yes\"

[waveform]
visible = false
cache_enabled = \"on\"
cache_threshold_seconds = -0.5
cache_limit_bytes = -1
";
        let loaded = parse(text);
        assert!(!loaded.syntax_error);
        assert_eq!(loaded.settings.output_device, "default");
        assert_eq!(loaded.settings.volume, 80);
        assert!(loaded.settings.muted);
        assert_eq!(loaded.settings.speed, 100);
        assert!(!loaded.settings.loop_track);
        assert!(!loaded.settings.waves);
        assert!(loaded.settings.cache_enabled);
        assert_eq!(loaded.settings.cache_threshold_ms, DEFAULT_THRESHOLD_MS);
        assert_eq!(loaded.settings.cache_limit_bytes, DEFAULT_LIMIT_BYTES);
        let notice = loaded.notice.unwrap();
        assert!(notice.contains("audio.output_device"));
        assert!(notice.contains("playback.volume_percent"));
        assert!(notice.contains("playback.speed"));
        assert!(notice.contains("playback.loop_track"));
        assert!(notice.contains("waveform.cache_enabled"));
        assert!(notice.contains("waveform.cache_threshold_seconds"));
        assert!(notice.contains("waveform.cache_limit_bytes"));
    }

    #[test]
    fn boundary_and_integer_speed_values_round_trip_on_disk() {
        let path = temp_settings_path("roundtrip");
        let loaded = parse("[playback]\nvolume_percent = 0\nspeed = 2\n");
        assert!(loaded.notice.is_none());
        assert_eq!(loaded.settings.volume, 0);
        assert_eq!(loaded.settings.speed, 200);

        let initial = Settings::default();
        let next = Settings {
            output_device: "USB DAC (Audio)".into(),
            volume: 48,
            muted: true,
            speed: 25,
            loop_track: true,
            waves: false,
            cache_enabled: false,
            cache_threshold_ms: 2500,
            cache_limit_bytes: 64 * 1024 * 1024,
            logging: false,
        };
        assert!(save_changes_to(&path, &initial, &next).unwrap());
        let reloaded = load_from(&path);
        assert!(reloaded.notice.is_none());
        assert_eq!(reloaded.settings, next);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn form_helpers_convert_and_validate_units_and_ranges() {
        assert_eq!(format_threshold_seconds(1000), "1.0");
        assert_eq!(format_threshold_seconds(500), "0.5");
        assert_eq!(format_threshold_seconds(1250), "1.25");
        assert_eq!(parse_threshold_seconds("1.0"), Ok(1000));
        assert_eq!(parse_threshold_seconds("0"), Ok(0));
        assert!(parse_threshold_seconds("-0.1").is_err());
        assert!(parse_threshold_seconds("3601").is_err());

        assert_eq!(split_cache_limit(512 * 1024 * 1024), ("512".into(), 1));
        assert_eq!(split_cache_limit(2 * 1024 * 1024 * 1024), ("2".into(), 2));
        assert_eq!(split_cache_limit(256 * 1024), ("256".into(), 0));
        assert_eq!(split_cache_limit(0), ("0".into(), 1));
        assert_eq!(parse_cache_limit("512", 1), Ok(512 * 1024 * 1024));
        assert_eq!(parse_cache_limit("1", 2), Ok(1024 * 1024 * 1024));
        assert_eq!(parse_cache_limit("64", 0), Ok(64 * 1024));
        assert!(parse_cache_limit("-1", 1).is_err());
        assert!(parse_cache_limit("2048", 2).is_err());

        assert_eq!(parse_volume("80"), Ok(80));
        assert!(parse_volume("101").is_err());
        assert_eq!(parse_speed("1.25"), Ok(125));
        assert!(parse_speed("0.2").is_err());
        assert!(parse_speed("2.5").is_err());
    }
}
