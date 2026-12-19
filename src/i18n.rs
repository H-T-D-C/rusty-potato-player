use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
use toml_edit::{DocumentMut, Item};

pub const SYSTEM_LANGUAGE: &str = "system";
pub const JA_JP: &str = "ja_jp";
pub const EN_US: &str = "en_us";

const BUILTIN_JA_JP: &str = include_str!("../assets/lang/ja_jp.toml");
const BUILTIN_EN_US: &str = include_str!("../assets/lang/en_us.toml");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanguageOption {
    pub code: String,
    pub label: String,
}

#[derive(Clone, Debug)]
struct Catalog {
    name: String,
    strings: BTreeMap<String, String>,
}

pub struct I18nManager {
    os_locale: String,
    catalogs: BTreeMap<String, Catalog>,
    active: String,
    load_error_file: Option<String>,
}

pub fn normalize_code(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if ch == '_' || ch == '-' {
            out.push('_');
        } else {
            return None;
        }
    }
    let out = out.trim_matches('_').to_owned();
    (!out.is_empty()).then_some(out)
}

pub fn portable_lang_dir() -> std::io::Result<PathBuf> {
    Ok(crate::settings::data_dir()?.join("lang"))
}

pub fn detect_os_locale() -> String {
    use windows::Win32::Globalization::GetUserDefaultLocaleName;
    let mut buf = [0u16; 85];
    let len = unsafe { GetUserDefaultLocaleName(&mut buf) };
    if len > 1 {
        let raw = String::from_utf16_lossy(&buf[..(len as usize - 1)]);
        if let Some(code) = normalize_code(&raw) {
            return code;
        }
    }
    EN_US.to_owned()
}

fn parse_toml_catalog(text: &str) -> Result<(Option<String>, BTreeMap<String, String>), String> {
    let doc: DocumentMut = text.parse().map_err(|e| format!("{e}"))?;
    let mut name = None;
    let mut strings = BTreeMap::new();
    for (section_key, item) in doc.iter() {
        let Some(table) = item.as_table() else {
            continue;
        };
        if section_key == "meta" {
            if let Some(meta_name) = table.get("name").and_then(Item::as_str) {
                let trimmed = meta_name.trim();
                if !trimmed.is_empty() {
                    name = Some(trimmed.to_owned());
                }
            }
            continue;
        }
        for (key, value) in table.iter() {
            if let Some(val) = value.as_str() {
                strings.insert(format!("{section_key}.{key}"), val.to_owned());
            }
        }
    }
    Ok((name, strings))
}

fn builtin_catalogs() -> BTreeMap<String, Catalog> {
    let mut catalogs = BTreeMap::new();
    for (code, src) in [(JA_JP, BUILTIN_JA_JP), (EN_US, BUILTIN_EN_US)] {
        let (name, strings) =
            parse_toml_catalog(src).expect("built-in language file must be valid TOML");
        catalogs.insert(
            code.to_owned(),
            Catalog {
                name: name.unwrap_or_else(|| code.to_owned()),
                strings,
            },
        );
    }
    catalogs
}

impl I18nManager {
    pub fn load(configured: &str) -> Self {
        let dir = portable_lang_dir().ok();
        Self::load_with(configured, detect_os_locale(), dir.as_deref())
    }

    pub fn load_with(configured: &str, os_locale: String, external_dir: Option<&Path>) -> Self {
        let mut mgr = Self {
            os_locale: normalize_code(&os_locale).unwrap_or_else(|| EN_US.to_owned()),
            catalogs: BTreeMap::new(),
            active: EN_US.to_owned(),
            load_error_file: None,
        };
        mgr.reload(configured, external_dir);
        mgr
    }

    pub fn reload(&mut self, configured: &str, external_dir: Option<&Path>) {
        self.catalogs = builtin_catalogs();
        self.load_error_file = None;

        let wanted = normalize_code(configured).unwrap_or_else(|| SYSTEM_LANGUAGE.to_owned());
        let mut failed_files: BTreeMap<String, String> = BTreeMap::new();

        if let Some(dir) = external_dir
            && dir.is_dir()
            && let Ok(entries) = fs::read_dir(dir)
        {
            let mut paths: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("toml"))
                })
                .collect();
            paths.sort();

            for path in paths {
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let Some(code) = normalize_code(stem) else {
                    continue;
                };
                if code == SYSTEM_LANGUAGE {
                    continue;
                }
                let file_name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_owned();
                match fs::read_to_string(&path)
                    .and_then(|text| parse_toml_catalog(&text).map_err(std::io::Error::other))
                {
                    Ok((name, strings)) => {
                        if let Some(existing) = self.catalogs.get_mut(&code) {
                            if let Some(name) = name {
                                existing.name = name;
                            }
                            existing.strings.extend(strings);
                        } else {
                            self.catalogs.insert(
                                code.clone(),
                                Catalog {
                                    name: name.unwrap_or(code),
                                    strings,
                                },
                            );
                        }
                    }
                    Err(_) => {
                        failed_files.insert(code, file_name);
                    }
                }
            }
        }

        if let Some(file) = failed_files.get(&wanted) {
            self.load_error_file = Some(file.clone());
        } else if wanted == SYSTEM_LANGUAGE
            && let Some(file) = failed_files.get(&self.os_locale)
        {
            self.load_error_file = Some(file.clone());
        }

        self.active = self.resolve_code(&wanted);
    }

    pub fn set_language(&mut self, configured: &str) {
        let dir = portable_lang_dir().ok();
        self.reload(configured, dir.as_deref());
    }

    pub fn take_load_error_file(&mut self) -> Option<String> {
        self.load_error_file.take()
    }

    #[cfg(test)]
    pub fn active_code(&self) -> &str {
        &self.active
    }

    fn resolve_code(&self, configured: &str) -> String {
        let code = normalize_code(configured).unwrap_or_else(|| SYSTEM_LANGUAGE.to_owned());
        if code == SYSTEM_LANGUAGE {
            return self.resolve_locale(&self.os_locale);
        }
        if self.catalogs.contains_key(&code) {
            return code;
        }
        if let Some(aliased) = self.resolve_alias(&code) {
            return aliased;
        }
        self.resolve_locale(&self.os_locale)
    }

    fn resolve_alias(&self, code: &str) -> Option<String> {
        match code {
            "ja" if self.catalogs.contains_key(JA_JP) => Some(JA_JP.to_owned()),
            "en" if self.catalogs.contains_key(EN_US) => Some(EN_US.to_owned()),
            _ => {
                let prefix = format!("{code}_");
                self.catalogs
                    .keys()
                    .find(|candidate| candidate.starts_with(&prefix))
                    .cloned()
            }
        }
    }

    fn resolve_locale(&self, locale: &str) -> String {
        if self.catalogs.contains_key(locale) {
            return locale.to_owned();
        }
        let primary = locale.split('_').next().unwrap_or(locale);
        if let Some(matched) = self.resolve_alias(primary) {
            return matched;
        }
        EN_US.to_owned()
    }

    pub fn tr<'a>(&'a self, key: &'a str) -> &'a str {
        if let Some(val) = self
            .catalogs
            .get(&self.active)
            .and_then(|c| c.strings.get(key))
        {
            return val.as_str();
        }
        if let Some(val) = self.catalogs.get(EN_US).and_then(|c| c.strings.get(key)) {
            return val.as_str();
        }
        if let Some(val) = self.catalogs.get(JA_JP).and_then(|c| c.strings.get(key)) {
            return val.as_str();
        }
        key
    }

    pub fn fmt(&self, key: &str, args: &[(&str, &str)]) -> String {
        let mut out = self.tr(key).to_owned();
        for &(name, value) in args {
            let token = format!("{{{name}}}");
            out = out.replace(&token, value);
        }
        out
    }

    pub fn translate_or_raw(&self, text: &str) -> String {
        if text.starts_with("err.") {
            let translated = self.tr(text);
            if translated != text {
                return translated.to_owned();
            }
        }
        text.to_owned()
    }

    pub fn hotkey_label(&self, id: &str) -> String {
        let key = format!("hotkey.{id}");
        self.tr(&key).to_owned()
    }

    pub fn format_load_notice(&self, notice: &crate::settings::LoadNotice) -> String {
        match notice {
            crate::settings::LoadNotice::ReadFailed => {
                self.tr("notice.settings_read_failed").to_owned()
            }
            crate::settings::LoadNotice::SyntaxError { line, col } => {
                let l = line.to_string();
                let c = col.to_string();
                self.fmt("notice.settings_parse_line", &[("line", &l), ("col", &c)])
            }
            crate::settings::LoadNotice::InvalidKeys(keys) => {
                let sep = if self.active == JA_JP { "、" } else { ", " };
                let joined = keys.join(sep);
                self.fmt("notice.settings_invalid_keys", &[("keys", &joined)])
            }
        }
    }

    pub fn format_form_error(&self, err: &crate::settings::FormError) -> String {
        match err {
            crate::settings::FormError::SecondsRange {
                label_key,
                min_sec,
                max_sec,
            } => {
                let label = self.tr(label_key);
                let min = min_sec.to_string();
                let max = max_sec.to_string();
                self.fmt(
                    "err.form_seconds_range",
                    &[("label", label), ("min", &min), ("max", &max)],
                )
            }
            crate::settings::FormError::ZoomFactorRange => {
                self.tr("err.form_zoom_factor").to_owned()
            }
            crate::settings::FormError::IntRange {
                label_key,
                min,
                max,
            } => {
                let label = self.tr(label_key);
                let min = min.to_string();
                let max = max.to_string();
                self.fmt(
                    "err.form_int_range",
                    &[("label", label), ("min", &min), ("max", &max)],
                )
            }
            crate::settings::FormError::CacheLimitNumber => {
                self.tr("err.form_cache_limit_number").to_owned()
            }
            crate::settings::FormError::CacheLimitUnit => {
                self.tr("err.form_cache_limit_unit").to_owned()
            }
            crate::settings::FormError::CacheLimitRange => {
                self.tr("err.form_cache_limit_range").to_owned()
            }
        }
    }

    pub fn format_hotkey_error(&self, err: &crate::hotkeys::HotkeyError) -> String {
        match err {
            crate::hotkeys::HotkeyError::Invalid { action_id } => {
                let action = self.hotkey_label(action_id);
                self.fmt("err.hotkey_invalid", &[("action", &action)])
            }
            crate::hotkeys::HotkeyError::Conflict {
                first_id,
                second_id,
                binding,
            } => {
                let first = self.hotkey_label(first_id);
                let second = self.hotkey_label(second_id);
                self.fmt(
                    "err.hotkey_conflict",
                    &[("first", &first), ("second", &second), ("binding", binding)],
                )
            }
        }
    }

    pub fn device_labels(&self) -> crate::audio::DeviceLabels {
        crate::audio::DeviceLabels {
            windows_default: self.tr("device.windows_default").to_owned(),
            windows_default_in_use: self.tr("device.windows_default_in_use").to_owned(),
            switching_to_default: self.tr("device.switching_to_default").to_owned(),
            disconnected: self.tr("device.disconnected").to_owned(),
        }
    }

    pub fn options(&self, selected: &str) -> Vec<LanguageOption> {
        let mut list = vec![LanguageOption {
            code: SYSTEM_LANGUAGE.to_owned(),
            label: self.tr("settings.language_system").to_owned(),
        }];

        // Show built-in languages first in predictable order, then any extra external languages.
        for code in [JA_JP, EN_US] {
            if let Some(cat) = self.catalogs.get(code) {
                list.push(LanguageOption {
                    code: code.to_owned(),
                    label: cat.name.clone(),
                });
            }
        }
        for (code, cat) in &self.catalogs {
            if code != JA_JP && code != EN_US {
                list.push(LanguageOption {
                    code: code.clone(),
                    label: cat.name.clone(),
                });
            }
        }

        let normalized = normalize_code(selected).unwrap_or_else(|| SYSTEM_LANGUAGE.to_owned());
        if normalized != SYSTEM_LANGUAGE && !list.iter().any(|opt| opt.code == normalized) {
            list.push(LanguageOption {
                code: normalized.clone(),
                label: self.fmt("settings.language_missing", &[("code", &normalized)]),
            });
        }
        list
    }

    pub fn sync_global(&self, g: &crate::I18n<'_>) {
        macro_rules! set_tr {
            ($setter:ident, $key:literal) => {
                g.$setter(self.tr($key).into());
            };
        }

        set_tr!(set_menu_file, "menu.file");
        set_tr!(set_menu_playback, "menu.playback");
        set_tr!(set_menu_view, "menu.view");
        set_tr!(set_menu_other, "menu.other");

        set_tr!(set_menu_file_open, "menu.file_open");
        set_tr!(set_menu_file_recent, "menu.file_recent");
        set_tr!(set_menu_file_open_location, "menu.file_open_location");
        set_tr!(set_menu_file_open_terminal, "menu.file_open_terminal");
        set_tr!(set_menu_file_settings, "menu.file_settings");
        set_tr!(set_menu_file_exit, "menu.file_exit");

        set_tr!(set_menu_play, "menu.play");
        set_tr!(set_menu_pause, "menu.pause");
        set_tr!(set_menu_stop, "menu.stop");
        set_tr!(set_menu_home, "menu.home");
        set_tr!(set_menu_goto, "menu.goto");
        set_tr!(set_menu_faster, "menu.faster");
        set_tr!(set_menu_slower, "menu.slower");
        set_tr!(set_menu_normal_speed, "menu.normal_speed");
        set_tr!(set_menu_loop_settings, "menu.loop_settings");

        set_tr!(set_menu_loop_set_a, "menu.loop_set_a");
        set_tr!(set_menu_loop_set_b, "menu.loop_set_b");
        set_tr!(set_menu_loop_toggle, "menu.loop_toggle");
        set_tr!(set_menu_loop_track, "menu.loop_track");
        set_tr!(set_menu_loop_clear, "menu.loop_clear");

        set_tr!(set_menu_normalize, "menu.normalize");
        set_tr!(set_settings_normalize_hint, "settings.normalize_hint");
        set_tr!(set_menu_always_on_top, "menu.always_on_top");
        set_tr!(set_menu_lock_window_size, "menu.lock_window_size");
        set_tr!(set_menu_waveform, "menu.waveform");
        set_tr!(set_menu_theme_mode, "menu.theme_mode");
        set_tr!(set_menu_fullscreen, "menu.fullscreen");
        set_tr!(set_menu_show_waveform, "menu.show_waveform");
        set_tr!(set_menu_zoom_in, "menu.zoom_in");
        set_tr!(set_menu_zoom_out, "menu.zoom_out");
        set_tr!(set_menu_show_full, "menu.show_full");
        set_tr!(set_menu_show_range, "menu.show_range");
        set_tr!(set_menu_theme_light, "menu.theme_light");
        set_tr!(set_menu_theme_dark, "menu.theme_dark");
        set_tr!(set_menu_theme_custom, "menu.theme_custom");
        set_tr!(set_settings_cat_colors, "settings.cat_colors");
        set_tr!(set_settings_font, "settings.font");
        set_tr!(set_settings_font_search, "settings.font_search");
        set_tr!(set_settings_font_default, "settings.font_default");
        set_tr!(set_settings_font_sample, "settings.font_sample");
        set_tr!(set_settings_font_size, "settings.font_size");
        set_tr!(set_settings_color_edit, "settings.color_edit");
        set_tr!(set_settings_color_contrast, "settings.color_contrast");
        set_tr!(set_settings_from_light, "settings.from_light");
        set_tr!(set_settings_from_dark, "settings.from_dark");
        set_tr!(set_settings_use_colors, "settings.use_colors");
        set_tr!(set_settings_color_invalid, "settings.color_invalid");
        set_tr!(set_color_group_0, "settings.color_group_0");
        set_tr!(set_color_group_1, "settings.color_group_1");
        set_tr!(set_color_group_2, "settings.color_group_2");
        set_tr!(set_color_group_3, "settings.color_group_3");
        set_tr!(set_color_group_4, "settings.color_group_4");
        set_tr!(set_color_group_5, "settings.color_group_5");
        set_tr!(set_color_group_6, "settings.color_group_6");
        set_tr!(set_menu_theme_system, "menu.theme_system");

        set_tr!(set_menu_mute_toggle, "menu.mute_toggle");
        set_tr!(set_menu_output_device, "menu.output_device");
        set_tr!(set_menu_about, "menu.about");

        set_tr!(set_player_no_track, "player.no_track");
        set_tr!(set_player_drop_or_open, "player.drop_or_open");
        set_tr!(set_player_minimize, "player.minimize");
        set_tr!(set_player_maximize, "player.maximize");
        set_tr!(set_player_restore_window, "player.restore_window");
        set_tr!(set_player_close, "player.close");
        set_tr!(set_player_range_prefix, "player.range_prefix");
        set_tr!(set_player_loop_ab, "player.loop_ab");
        set_tr!(set_player_loop_track, "player.loop_track");
        set_tr!(set_player_loop_off, "player.loop_off");
        set_tr!(set_player_recent_empty, "player.recent_empty");

        set_tr!(set_nav_title_range, "nav.title_range");
        set_tr!(set_nav_title_goto, "nav.title_goto");
        set_tr!(set_nav_hint, "nav.hint");
        set_tr!(set_nav_label_start, "nav.label_start");
        set_tr!(set_nav_label_target, "nav.label_target");
        set_tr!(set_nav_label_end, "nav.label_end");
        set_tr!(set_nav_cancel, "nav.cancel");
        set_tr!(set_nav_confirm_range, "nav.confirm_range");
        set_tr!(set_nav_confirm_goto, "nav.confirm_goto");

        set_tr!(set_taskbar_play, "taskbar.play");
        set_tr!(set_taskbar_pause, "taskbar.pause");
        set_tr!(set_taskbar_stop, "taskbar.stop");
        set_tr!(set_taskbar_home, "taskbar.home");
        set_tr!(set_taskbar_mute, "taskbar.mute");
        set_tr!(set_taskbar_unmute, "taskbar.unmute");

        set_tr!(set_settings_window_title, "settings.window_title");
        set_tr!(set_settings_title, "settings.title");
        set_tr!(set_settings_cat_general, "settings.cat_general");
        set_tr!(set_settings_cat_audio, "settings.cat_audio");
        set_tr!(set_settings_cat_waveform, "settings.cat_waveform");
        set_tr!(set_settings_cat_advanced, "settings.cat_advanced");
        set_tr!(set_settings_cat_hotkeys, "settings.cat_hotkeys");

        set_tr!(set_settings_reset, "settings.reset");
        set_tr!(set_settings_reset_all_hotkeys, "settings.reset_all_hotkeys");
        set_tr!(set_settings_reset_defaults, "settings.reset_defaults");
        set_tr!(set_settings_clear, "settings.clear");
        set_tr!(set_settings_refresh, "settings.refresh");
        set_tr!(set_settings_cancel, "settings.cancel");
        set_tr!(set_settings_apply, "settings.apply");
        set_tr!(set_settings_ok, "settings.ok");
        set_tr!(set_settings_dirty, "settings.dirty");

        set_tr!(set_settings_general_title, "settings.general_title");
        set_tr!(set_settings_general_desc, "settings.general_desc");
        set_tr!(set_settings_language, "settings.language");
        set_tr!(set_settings_language_system, "settings.language_system");
        set_tr!(set_settings_theme, "settings.theme");
        set_tr!(set_settings_startup_restore, "settings.startup_restore");
        set_tr!(set_settings_restore_volume, "settings.restore_volume");
        set_tr!(set_settings_restore_speed, "settings.restore_speed");
        set_tr!(
            set_settings_restore_loop_track,
            "settings.restore_loop_track"
        );
        set_tr!(set_settings_default_volume, "settings.default_volume");
        set_tr!(
            set_settings_default_volume_unit,
            "settings.default_volume_unit"
        );
        set_tr!(
            set_settings_default_volume_hint,
            "settings.default_volume_hint"
        );
        set_tr!(set_settings_recent, "settings.recent");
        set_tr!(set_settings_remember_recent, "settings.remember_recent");
        set_tr!(set_settings_recent_limit, "settings.recent_limit");
        set_tr!(set_settings_recent_limit_unit, "settings.recent_limit_unit");
        set_tr!(set_settings_clear_recent, "settings.clear_recent");

        set_tr!(set_settings_audio_title, "settings.audio_title");
        set_tr!(set_settings_audio_desc, "settings.audio_desc");
        set_tr!(set_settings_output_device, "settings.output_device");
        set_tr!(set_settings_output_device_default, "device.windows_default");
        set_tr!(
            set_settings_output_device_hint,
            "settings.output_device_hint"
        );
        set_tr!(set_settings_step_section, "settings.step_section");
        set_tr!(set_settings_skip_seconds, "settings.skip_seconds");
        set_tr!(set_settings_skip_unit, "settings.skip_unit");
        set_tr!(set_settings_nudge_seconds, "settings.nudge_seconds");
        set_tr!(set_settings_nudge_unit, "settings.nudge_unit");
        set_tr!(set_settings_volume_step_key, "settings.volume_step_key");
        set_tr!(
            set_settings_volume_step_key_unit,
            "settings.volume_step_key_unit"
        );
        set_tr!(set_settings_volume_step_wheel, "settings.volume_step_wheel");
        set_tr!(
            set_settings_volume_step_wheel_unit,
            "settings.volume_step_wheel_unit"
        );
        set_tr!(set_settings_speed_step, "settings.speed_step");
        set_tr!(set_settings_speed_step_unit, "settings.speed_step_unit");
        set_tr!(set_settings_loop_wait, "settings.loop_wait");
        set_tr!(set_settings_loop_wait_unit, "settings.loop_wait_unit");

        set_tr!(set_settings_waveform_title, "settings.waveform_title");
        set_tr!(set_settings_waveform_desc, "settings.waveform_desc");
        set_tr!(set_settings_waveform_section, "settings.waveform_section");
        set_tr!(set_settings_show_waves, "settings.show_waves");
        set_tr!(set_settings_min_view, "settings.min_view");
        set_tr!(set_settings_min_view_unit, "settings.min_view_unit");
        set_tr!(set_settings_zoom_factor, "settings.zoom_factor");
        set_tr!(set_settings_zoom_factor_unit, "settings.zoom_factor_unit");
        set_tr!(set_settings_scroll_seconds, "settings.scroll_seconds");
        set_tr!(set_settings_scroll_unit, "settings.scroll_unit");
        set_tr!(set_settings_minimap_section, "settings.minimap_section");
        set_tr!(set_settings_show_minimap, "settings.show_minimap");
        set_tr!(set_settings_minimap_height, "settings.minimap_height");
        set_tr!(
            set_settings_minimap_height_unit,
            "settings.minimap_height_unit"
        );
        set_tr!(set_settings_cache_section, "settings.cache_section");
        set_tr!(set_settings_cache_enabled, "settings.cache_enabled");
        set_tr!(set_settings_cache_threshold, "settings.cache_threshold");
        set_tr!(
            set_settings_cache_threshold_unit,
            "settings.cache_threshold_unit"
        );
        set_tr!(set_settings_cache_limit, "settings.cache_limit");
        set_tr!(set_settings_cache_clear_label, "settings.cache_clear_label");
        set_tr!(
            set_settings_cache_clear_button,
            "settings.cache_clear_button"
        );
        set_tr!(set_settings_cache_hint, "settings.cache_hint");

        set_tr!(set_settings_advanced_title, "settings.advanced_title");
        set_tr!(set_settings_advanced_desc, "settings.advanced_desc");
        set_tr!(set_settings_logging, "settings.logging");
        set_tr!(set_settings_logging_hint_1, "settings.logging_hint_1");
        set_tr!(set_settings_logging_hint_2, "settings.logging_hint_2");
        set_tr!(set_settings_portable_section, "settings.portable_section");
        set_tr!(set_settings_open_data_dir, "settings.open_data_dir");
        set_tr!(
            set_settings_open_settings_file,
            "settings.open_settings_file"
        );
        set_tr!(set_settings_tools_hint, "settings.tools_hint");

        set_tr!(set_settings_hotkeys_hint_1, "settings.hotkeys_hint_1");
        set_tr!(
            set_settings_hotkeys_hint_wheel,
            "settings.hotkeys_hint_wheel"
        );
        set_tr!(
            set_settings_hotkeys_hint_cancel,
            "settings.hotkeys_hint_cancel"
        );
        set_tr!(
            set_settings_hotkeys_hint_unsupported,
            "settings.hotkeys_hint_unsupported"
        );
        set_tr!(set_settings_hotkeys_capturing, "settings.hotkeys_capturing");
        set_tr!(
            set_settings_hotkeys_unassigned,
            "settings.hotkeys_unassigned"
        );
        set_tr!(set_notice_log_write_failed, "notice.log_write_failed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_lang_dir(tag: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "rusty-potato-i18n-{tag}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn builtin_catalogs_have_identical_keys_and_non_empty_values() {
        let catalogs = builtin_catalogs();
        let ja = &catalogs[JA_JP];
        let en = &catalogs[EN_US];
        let ja_keys: BTreeSet<&String> = ja.strings.keys().collect();
        let en_keys: BTreeSet<&String> = en.strings.keys().collect();
        assert_eq!(ja_keys, en_keys, "ja_jp.toml and en_us.toml keys diverged");
        for (k, v) in &ja.strings {
            assert!(!v.is_empty(), "empty ja_jp value for {k}");
        }
        for (k, v) in &en.strings {
            assert!(!v.is_empty(), "empty en_us value for {k}");
        }
    }

    #[test]
    fn system_locale_matches_exact_primary_and_falls_back_to_en_us() {
        let ja = I18nManager::load_with(SYSTEM_LANGUAGE, "ja-JP".into(), None);
        assert_eq!(ja.active_code(), JA_JP);
        assert_eq!(ja.tr("menu.file"), "ファイル");

        let en_gb = I18nManager::load_with(SYSTEM_LANGUAGE, "en-GB".into(), None);
        assert_eq!(en_gb.active_code(), EN_US);
        assert_eq!(en_gb.tr("menu.file"), "File");

        let fr = I18nManager::load_with(SYSTEM_LANGUAGE, "fr-FR".into(), None);
        assert_eq!(fr.active_code(), EN_US);

        let short_ja = I18nManager::load_with("ja", "en-US".into(), None);
        assert_eq!(short_ja.active_code(), JA_JP);
    }

    #[test]
    fn external_lang_files_add_languages_override_builtin_and_fallback_missing_keys() {
        let dir = temp_lang_dir("ext");
        fs::write(
            dir.join("ko_kr.toml"),
            "[meta]\nname = \"한국어 (대한민국)\"\n\n[menu]\nfile = \"파일\"\n",
        )
        .unwrap();
        fs::write(dir.join("en_us.toml"), "[menu]\nfile = \"Tracks\"\n").unwrap();
        fs::write(dir.join("broken.toml"), "[menu\nfile = \"oops").unwrap();

        let ko = I18nManager::load_with(SYSTEM_LANGUAGE, "ko-KR".into(), Some(&dir));
        assert_eq!(ko.active_code(), "ko_kr");
        assert_eq!(ko.tr("menu.file"), "파일");
        // Missing key falls back to en_us (with external override)
        assert_eq!(ko.tr("menu.playback"), "Playback");

        let opts = ko.options(SYSTEM_LANGUAGE);
        assert!(
            opts.iter()
                .any(|o| o.code == "ko_kr" && o.label == "한국어 (대한민국)")
        );
        assert!(!opts.iter().any(|o| o.code == "broken"));

        let en = I18nManager::load_with(EN_US, "ja-JP".into(), Some(&dir));
        assert_eq!(en.tr("menu.file"), "Tracks");
        assert_eq!(en.tr("menu.view"), "View");

        let mut broken = I18nManager::load_with("broken", "ja-JP".into(), Some(&dir));
        assert_eq!(broken.active_code(), JA_JP);
        assert_eq!(
            broken.take_load_error_file().as_deref(),
            Some("broken.toml")
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn placeholder_formatting_replaces_named_tokens() {
        let en = I18nManager::load_with(EN_US, "en-US".into(), None);
        assert_eq!(
            en.fmt(
                "settings.cache_usage",
                &[("count", "3"), ("size", "1.5 MB")]
            ),
            "Current: 3 files (1.5 MB)"
        );
    }
}
