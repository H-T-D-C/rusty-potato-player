use crate::{ColorRow, SettingsWindow};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgb8Pixel, SharedPixelBuffer, VecModel};
use std::collections::{BTreeMap, BTreeSet};
use windows::Win32::{
    Foundation::LPARAM,
    Graphics::Gdi::{EnumFontFamiliesExW, GetDC, LOGFONTW, ReleaseDC, TEXTMETRICW},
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
    let light = win.get_color_base_light();
    let colors = [
        "window_bg",
        "text_primary",
        "wave_bg",
        "wave_fg",
        "playhead",
        "loop_fill",
    ]
    .map(|key| {
        COLORS
            .iter()
            .position(|spec| spec.key == key)
            .and_then(|i| model.row_data(i))
            .map(|row| row.swatch)
            .unwrap_or_else(|| color(spec(key).base(light)))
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
        if let (Some(win), Ok(i)) = (weak.upgrade(), usize::try_from(i)) {
            open_color_picker(&win, i);
        }
    });
    let weak = win.as_weak();
    win.on_color_picker_hsva(move |h, s, v, a| {
        let Some(win) = weak.upgrade() else { return };
        let Ok(i) = usize::try_from(win.get_color_picker_index()) else {
            return;
        };
        let Some(spec) = COLORS.get(i) else { return };
        let h = h.clamp(0., 1.);
        let s = s.clamp(0., 1.);
        let v = v.clamp(0., 1.);
        let a = if spec.alpha { a.clamp(0., 1.) } else { 1. };
        if (h - win.get_color_picker_h()).abs() > 1e-4 {
            win.set_color_picker_sv_image(sv_plane_image(h));
        }
        let (r, g, b) = hsv_to_rgb(h, s, v);
        let alpha = (a * 255.).round() as u8;
        let rgba = u32::from_be_bytes([r, g, b, alpha]);
        win.set_color_picker_h(h);
        win.set_color_picker_s(s);
        win.set_color_picker_v(v);
        win.set_color_picker_a(a);
        win.set_color_picker_current(color(rgba));
        win.set_color_picker_opaque(color(rgba | 0xff));
        win.set_color_picker_hex(spec.format(rgba).into());
        win.set_color_picker_hex_valid(true);
    });
    let weak = win.as_weak();
    win.on_color_picker_edit_hex(move |text| {
        let Some(win) = weak.upgrade() else { return };
        let Ok(i) = usize::try_from(win.get_color_picker_index()) else {
            return;
        };
        let Some(spec) = COLORS.get(i) else { return };
        win.set_color_picker_hex(text.clone());
        let Some(rgba) = spec.parse(text.trim()) else {
            win.set_color_picker_hex_valid(false);
            return;
        };
        let [r, g, b, alpha] = rgba.to_be_bytes();
        let (h, s, v) = rgb_to_hsv(r, g, b);
        let a = if spec.alpha {
            f32::from(alpha) / 255.
        } else {
            1.
        };
        if (h - win.get_color_picker_h()).abs() > 1e-4 {
            win.set_color_picker_sv_image(sv_plane_image(h));
        }
        win.set_color_picker_h(h);
        win.set_color_picker_s(s);
        win.set_color_picker_v(v);
        win.set_color_picker_a(a);
        win.set_color_picker_current(color(rgba));
        win.set_color_picker_opaque(color(rgba | 0xff));
        win.set_color_picker_hex_valid(true);
    });
    let weak = win.as_weak();
    win.on_color_picker_confirm(move || {
        let Some(win) = weak.upgrade() else { return };
        let Ok(i) = usize::try_from(win.get_color_picker_index()) else {
            return;
        };
        let Some(spec) = COLORS.get(i) else { return };
        let hex = win.get_color_picker_hex();
        if let Some(rgba) = spec.parse(hex.trim()) {
            edit_color(&win, i, &spec.format(rgba));
            win.set_color_picker_open(false);
        }
    });
}

fn open_color_picker(win: &SettingsWindow, i: usize) {
    let Some(spec) = COLORS.get(i) else { return };
    let row = win.get_color_rows().row_data(i);
    let current = row
        .as_ref()
        .and_then(|row| spec.parse(row.value.as_str()))
        .unwrap_or_else(|| spec.base(win.get_color_base_light()));
    let label = row
        .map(|row| row.label)
        .unwrap_or_else(|| spec.key.replace('_', " ").into());
    let [r, g, b, alpha] = current.to_be_bytes();
    let (h, s, v) = rgb_to_hsv(r, g, b);
    let a = if spec.alpha {
        f32::from(alpha) / 255.
    } else {
        1.
    };
    win.set_color_picker_index(i as i32);
    win.set_color_picker_label(label);
    win.set_color_picker_has_alpha(spec.alpha);
    win.set_color_picker_h(h);
    win.set_color_picker_s(s);
    win.set_color_picker_v(v);
    win.set_color_picker_a(a);
    win.set_color_picker_original(color(current));
    win.set_color_picker_current(color(current));
    win.set_color_picker_opaque(color(current | 0xff));
    win.set_color_picker_hex(spec.format(current).into());
    win.set_color_picker_hex_valid(true);
    win.set_color_picker_hue_image(hue_bar_image());
    win.set_color_picker_sv_image(sv_plane_image(h));
    win.set_color_picker_open(true);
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

pub fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = f32::from(r) / 255.;
    let gf = f32::from(g) / 255.;
    let bf = f32::from(b) / 255.;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;
    let h = if delta == 0. {
        0.
    } else if max == rf {
        ((gf - bf) / delta).rem_euclid(6.) / 6.
    } else if max == gf {
        ((bf - rf) / delta + 2.) / 6.
    } else {
        ((rf - gf) / delta + 4.) / 6.
    };
    let s = if max == 0. { 0. } else { delta / max };
    (h.clamp(0., 1.), s.clamp(0., 1.), max.clamp(0., 1.))
}

pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let h = h.clamp(0., 1.);
    let s = s.clamp(0., 1.);
    let v = v.clamp(0., 1.);
    let sector = (h * 6.).floor();
    let f = h * 6. - sector;
    let p = v * (1. - s);
    let q = v * (1. - f * s);
    let t = v * (1. - (1. - f) * s);
    let (rf, gf, bf) = match (sector as i32).rem_euclid(6) {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    (
        (rf * 255.).round() as u8,
        (gf * 255.).round() as u8,
        (bf * 255.).round() as u8,
    )
}

fn hue_bar_image() -> Image {
    const W: u32 = 180;
    let mut buf = SharedPixelBuffer::<Rgb8Pixel>::new(W, 1);
    for (x, pixel) in buf.make_mut_slice().iter_mut().enumerate() {
        let (r, g, b) = hsv_to_rgb(x as f32 / (W - 1) as f32, 1., 1.);
        *pixel = Rgb8Pixel::new(r, g, b);
    }
    Image::from_rgb8(buf)
}

fn sv_plane_image(hue: f32) -> Image {
    const W: u32 = 140;
    const H: u32 = 96;
    let mut buf = SharedPixelBuffer::<Rgb8Pixel>::new(W, H);
    let pixels = buf.make_mut_slice();
    for y in 0..H {
        let v = 1. - y as f32 / (H - 1) as f32;
        let row = (y * W) as usize;
        for x in 0..W {
            let s = x as f32 / (W - 1) as f32;
            let (r, g, b) = hsv_to_rgb(hue, s, v);
            pixels[row + x as usize] = Rgb8Pixel::new(r, g, b);
        }
    }
    Image::from_rgb8(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_font_after_rebuilding_options() {
        let mut names = vec!["Default".into(), "Arial".into(), "Verdana".into()];
        assert_eq!(font_index(&mut names, "verdana".into()), 2);
        names.truncate(2);
        assert_eq!(font_index(&mut names, "Verdana".into()), 1);
        assert_eq!(names[1], "Verdana");
        assert_eq!(font_index(&mut names, "".into()), 0);
    }

    #[test]
    fn rgb_hsv_roundtrip_preserves_colors() {
        let samples = [
            (0, 0, 0),
            (255, 255, 255),
            (255, 0, 0),
            (0, 255, 0),
            (0, 0, 255),
            (120, 180, 255),
            (255, 191, 100),
            (42, 42, 42),
            (184, 105, 23),
        ];
        for (r, g, b) in samples {
            let (h, s, v) = rgb_to_hsv(r, g, b);
            let (rr, gg, bb) = hsv_to_rgb(h, s, v);
            assert!(
                r.abs_diff(rr) <= 1 && g.abs_diff(gg) <= 1 && b.abs_diff(bb) <= 1,
                "roundtrip ({r},{g},{b}) -> ({h},{s},{v}) -> ({rr},{gg},{bb})"
            );
        }
    }
}
