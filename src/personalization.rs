use crate::{ColorRow, SettingsWindow};
use slint::{
    ComponentHandle, Model, ModelRc, VecModel,
    winit_030::{
        WinitWindowAccessor,
        winit::raw_window_handle::{HasWindowHandle, RawWindowHandle},
    },
};
use std::collections::{BTreeMap, BTreeSet};
use windows::Win32::{
    Foundation::{COLORREF, HWND, LPARAM},
    Graphics::Gdi::{EnumFontFamiliesExW, GetDC, LOGFONTW, ReleaseDC, TEXTMETRICW},
    UI::Controls::Dialogs::{CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, ChooseColorW},
};

pub const DEFAULT_FONT: &str = "Yu Gothic UI";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CustomTheme {
    pub light: bool,
    pub colors: BTreeMap<String, u32>,
}

pub struct ColorSpec {
    pub key: &'static str,
    pub light: u32,
    pub dark: u32,
    pub alpha: bool,
    pub group: i32,
}

include!(concat!(env!("OUT_DIR"), "/palette.rs"));

impl ColorSpec {
    pub fn base(&self, light: bool) -> u32 {
        if light { self.light } else { self.dark }
    }

    pub fn parse(&self, text: &str) -> Option<u32> {
        let hex = text.strip_prefix('#')?;
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let value = u32::from_str_radix(hex, 16).ok()?;
        match hex.len() {
            6 => Some((value << 8) | 255),
            8 if self.alpha => Some(value),
            _ => None,
        }
    }

    pub fn format(&self, value: u32) -> String {
        if self.alpha {
            format!("#{value:08X}")
        } else {
            format!("#{:06X}", value >> 8)
        }
    }
}

impl CustomTheme {
    pub fn resolve(&self, spec: &ColorSpec) -> u32 {
        self.colors
            .get(spec.key)
            .copied()
            .unwrap_or_else(|| spec.base(self.light))
    }
}

pub fn color(rgba: u32) -> slint::Color {
    let [r, g, b, a] = rgba.to_be_bytes();
    slint::Color::from_argb_u8(a, r, g, b)
}

fn spec(key: &str) -> &ColorSpec {
    COLORS
        .iter()
        .find(|spec| spec.key == key)
        .expect("defined theme color")
}

pub fn wave_colors(palette: &CustomTheme) -> [u32; 4] {
    ["wave_bg", "wave_fg", "minimap_bg", "minimap_fg"].map(|key| palette.resolve(spec(key)))
}

pub fn fill_colors(win: &SettingsWindow, palette: Option<&CustomTheme>, light: bool) {
    let fallback = CustomTheme {
        light,
        ..Default::default()
    };
    let resolved = palette.unwrap_or(&fallback);
    win.set_custom_base(palette.map_or(-1, |p| i32::from(p.light)));
    win.set_color_base_light(resolved.light);
    let mut counts = vec![0; 7];
    let rows = COLORS
        .iter()
        .map(|spec| {
            let value = resolved.resolve(spec);
            let group = spec.group - 1;
            let row = &mut counts[group as usize];
            let label = spec.key.replace('_', " ");
            let entry = ColorRow {
                label: label.into(),
                value: spec.format(value).into(),
                swatch: color(value),
                group,
                row: *row,
                valid: true,
            };
            *row += 1;
            entry
        })
        .collect::<Vec<_>>();
    win.set_color_group_counts(ModelRc::new(VecModel::from(counts)));
    let previous = win.get_color_rows();
    let rows = rows
        .into_iter()
        .enumerate()
        .map(|(i, mut row)| {
            if let Some(old) = previous.row_data(i) {
                row.label = old.label;
            }
            row
        })
        .collect::<Vec<_>>();
    win.set_color_rows(ModelRc::new(VecModel::from(rows)));
    update_preview(win);
}

pub fn localize_colors(win: &SettingsWindow, i18n: &crate::i18n::I18nManager) {
    let model = win.get_color_rows();
    for (i, spec) in COLORS.iter().enumerate() {
        if let Some(mut row) = model.row_data(i) {
            row.label = i18n.tr(&format!("colors.{}", spec.key)).into();
            model.set_row_data(i, row);
        }
    }
}

pub fn read_colors(win: &SettingsWindow, selected: bool) -> Option<Option<CustomTheme>> {
    if win.get_custom_base() < 0 && !selected {
        return Some(None);
    }
    let light = win.get_color_base_light();
    let mut colors = BTreeMap::new();
    let model = win.get_color_rows();
    for (i, spec) in COLORS.iter().enumerate() {
        let value = spec.parse(model.row_data(i)?.value.trim())?;
        if value != spec.base(light) {
            colors.insert(spec.key.to_owned(), value);
        }
    }
    Some(Some(CustomTheme { light, colors }))
}

fn luminance(color: slint::Color) -> f64 {
    let linear = |component: u8| {
        let value = f64::from(component) / 255.;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.red()) + 0.7152 * linear(color.green()) + 0.0722 * linear(color.blue())
}

pub fn light_background(palette: &CustomTheme) -> bool {
    luminance(color(palette.resolve(spec("window_bg")))) >= 0.179
}

fn update_preview(win: &SettingsWindow) {
    let model = win.get_color_rows();
    let colors = [
        "window_bg",
        "text_primary",
        "wave_bg",
        "wave_fg",
        "playhead",
        "loop_fill",
    ]
    .map(|key| {
        let i = COLORS.iter().position(|spec| spec.key == key).unwrap();
        model.row_data(i).unwrap().swatch
    });
    let a = luminance(colors[0]);
    let b = luminance(colors[1]);
    win.set_low_contrast((a.max(b) + 0.05) / (a.min(b) + 0.05) < 4.5);
    win.set_preview_palette(ModelRc::new(VecModel::from(colors.to_vec())));
}

fn edit_color(win: &SettingsWindow, i: usize, value: &str) {
    let model = win.get_color_rows();
    let (Some(spec), Some(mut row)) = (COLORS.get(i), model.row_data(i)) else {
        return;
    };
    row.value = value.into();
    let parsed = spec.parse(value.trim());
    row.valid = parsed.is_some();
    if let Some(value) = parsed {
        row.swatch = color(value);
    }
    win.set_custom_base(i32::from(win.get_color_base_light()));
    model.set_row_data(i, row);
    update_preview(win);
    win.invoke_edited();
}

pub fn bind_color_form(win: &SettingsWindow) {
    let weak = win.as_weak();
    win.on_select_custom(move || {
        let Some(win) = weak.upgrade() else { return };
        if win.get_custom_base() < 0 {
            let light = match win.get_theme_mode() {
                0 => true,
                1 => false,
                _ => win.get_color_base_light(),
            };
            let base = CustomTheme {
                light,
                ..Default::default()
            };
            fill_colors(&win, Some(&base), light);
        }
        win.set_theme_mode(3);
    });
    let weak = win.as_weak();
    win.on_color_base(move |light| {
        if let Some(win) = weak.upgrade() {
            let base = CustomTheme {
                light,
                ..Default::default()
            };
            fill_colors(&win, Some(&base), light);
            win.invoke_edited();
        }
    });
    let weak = win.as_weak();
    win.on_edit_color(move |i, value| {
        if let (Some(win), Ok(i)) = (weak.upgrade(), usize::try_from(i)) {
            edit_color(&win, i, value.as_str());
        }
    });
    let weak = win.as_weak();
    win.on_reset_color(move |i| {
        if let (Some(win), Ok(i)) = (weak.upgrade(), usize::try_from(i))
            && let Some(spec) = COLORS.get(i)
        {
            edit_color(&win, i, &spec.format(spec.base(win.get_color_base_light())));
        }
    });
    let weak = win.as_weak();
    win.on_pick_color(move |i| {
        // Finish dispatching the mouse release before Windows starts its modal loop.
        let weak = weak.clone();
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            let (Some(win), Ok(i)) = (weak.upgrade(), usize::try_from(i)) else {
                return;
            };
            if !win.window().is_visible() {
                return;
            }
            let Some(spec) = COLORS.get(i) else { return };
            let current = win
                .get_color_rows()
                .row_data(i)
                .and_then(|row| spec.parse(row.value.as_str()))
                .unwrap_or_else(|| spec.base(win.get_color_base_light()));
            let owner = win
                .window()
                .with_winit_window(|native| {
                    let handle = native.window_handle().ok()?;
                    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
                        return None;
                    };
                    Some(HWND(handle.hwnd.get() as _))
                })
                .flatten();
            if let Some(value) = owner.and_then(|owner| choose_rgb(owner, current)) {
                edit_color(&win, i, &spec.format(value));
            }
        });
    });
}

// Keep the saved choice visible even when filtered out or unavailable on this PC.
pub fn font_index(names: &mut Vec<slint::SharedString>, choice: slint::SharedString) -> i32 {
    if choice.is_empty() {
        return 0;
    }
    if let Some(index) = names
        .iter()
        .position(|name| name.eq_ignore_ascii_case(&choice))
    {
        return index as i32;
    }
    names.insert(1, choice);
    1
}

pub fn installed_fonts() -> BTreeSet<String> {
    unsafe extern "system" fn collect(
        font: *const LOGFONTW,
        _: *const TEXTMETRICW,
        _: u32,
        data: LPARAM,
    ) -> i32 {
        // The enumerator supplies a valid LOGFONTW and invokes us synchronously.
        let (name, fonts) =
            unsafe { (&(*font).lfFaceName, &mut *(data.0 as *mut BTreeSet<String>)) };
        let name = String::from_utf16_lossy(name.split(|&ch| ch == 0).next().unwrap_or_default());
        if !name.is_empty() && !name.starts_with('@') {
            fonts.insert(name);
        }
        1
    }

    let mut fonts = BTreeSet::new();
    let filter = LOGFONTW {
        lfCharSet: windows::Win32::Graphics::Gdi::DEFAULT_CHARSET,
        ..Default::default()
    };
    // The callback never retains references to the filter or output set.
    unsafe {
        let dc = GetDC(None);
        if !dc.is_invalid() {
            EnumFontFamiliesExW(
                dc,
                &filter,
                Some(collect),
                LPARAM(&mut fonts as *mut _ as isize),
                0,
            );
            ReleaseDC(None, dc);
        }
    }
    fonts
}

pub fn choose_rgb(owner: HWND, rgba: u32) -> Option<u32> {
    let [r, g, b, a] = rgba.to_be_bytes();
    let mut swatches = [COLORREF(0); 16];
    let mut dialog = CHOOSECOLORW {
        lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: owner,
        rgbResult: COLORREF(u32::from_le_bytes([r, g, b, 0])),
        lpCustColors: swatches.as_mut_ptr(),
        Flags: CC_RGBINIT | CC_FULLOPEN,
        ..Default::default()
    };
    // The owner and the swatch buffer remain valid for the synchronous dialog.
    if unsafe { ChooseColorW(&mut dialog) }.as_bool() {
        let [r, g, b, _] = dialog.rgbResult.0.to_le_bytes();
        Some(u32::from_be_bytes([r, g, b, a]))
    } else {
        None
    }
}

#[test]
fn restore_font_after_rebuilding_options() {
    let mut names = vec!["Default".into(), "Arial".into(), "Verdana".into()];
    assert_eq!(font_index(&mut names, "verdana".into()), 2);
    names.truncate(2);
    assert_eq!(font_index(&mut names, "Verdana".into()), 1);
    assert_eq!(names[1], "Verdana");
    assert_eq!(font_index(&mut names, "".into()), 0);
}
