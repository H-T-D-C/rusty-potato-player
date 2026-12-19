use slint::platform::Key;

pub struct Action {
    pub id: &'static str,
    pub label: &'static str,
    pub default: &'static str,
}

macro_rules! actions {
    ($($id:literal, $label:literal, $default:literal);+ $(;)?) => {
        pub const ACTIONS: &[Action] = &[$(Action { id: $id, label: $label, default: $default }),+];
    };
}

actions! {
    "open", "ファイルを開く", "Ctrl+O";
    "play", "再生／一時停止", "Space";
    "stop", "停止", "End";
    "home", "先頭へ戻る", "Home";
    "back", "戻る", "Left";
    "forward", "進む", "Right";
    "nudge-back", "微調整で戻る", "Comma";
    "nudge-forward", "微調整で進む", "Period";
    "goto", "指定時刻へ移動", "Ctrl+G";
    "louder", "音量を上げる", "Up";
    "quieter", "音量を下げる", "Down";
    "mute", "ミュート切替", "M";
    "faster", "速度を上げる", "D";
    "slower", "速度を下げる", "A";
    "normal", "等速に戻す", "S";
    "loop", "ループ切替", "L";
    "loop-a", "始点 A を設定", "I";
    "loop-b", "終点 B を設定", "O";
    "loop-clear", "ループ解除", "X";
    "waves", "波形を表示／非表示", "W";
    "zoom-in", "波形を拡大", "Ctrl+Plus / Ctrl+Equals / Ctrl+Semicolon / Ctrl+WheelUp";
    "zoom-out", "波形を縮小", "Ctrl+Minus / Ctrl+WheelDown";
    "full", "曲全体を表示", "Ctrl+0";
    "range", "指定範囲を表示", "Ctrl+R";
    "left", "波形を左へスクロール", "WheelUp";
    "right", "波形を右へスクロール", "WheelDown";
}

pub const CTRL: u8 = 1;
pub const SHIFT: u8 = 2;
pub const ALT: u8 = 4;
pub const META: u8 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Input {
    Key(char),
    WheelUp,
    WheelDown,
}

const NAMED_KEYS: &[(&str, Key)] = &[
    ("Left", Key::LeftArrow),
    ("Right", Key::RightArrow),
    ("Up", Key::UpArrow),
    ("Down", Key::DownArrow),
    ("Home", Key::Home),
    ("End", Key::End),
    ("PageUp", Key::PageUp),
    ("PageDown", Key::PageDown),
    ("F1", Key::F1),
    ("F2", Key::F2),
    ("F3", Key::F3),
    ("F4", Key::F4),
    ("F5", Key::F5),
    ("F6", Key::F6),
    ("F7", Key::F7),
    ("F8", Key::F8),
    ("F9", Key::F9),
    ("F10", Key::F10),
    ("F11", Key::F11),
    ("F12", Key::F12),
];

const NAMED_CHARACTERS: &[(&str, char)] = &[
    ("Space", ' '),
    ("Comma", ','),
    ("Period", '.'),
    ("Plus", '+'),
    ("Equals", '='),
    ("Minus", '-'),
    ("Semicolon", ';'),
    ("Slash", '/'),
];

const WHEEL_INPUTS: &[(&str, Input)] =
    &[("WheelUp", Input::WheelUp), ("WheelDown", Input::WheelDown)];

const MODIFIERS: &[(&str, u8)] = &[
    ("Ctrl", CTRL),
    ("Shift", SHIFT),
    ("Alt", ALT),
    ("Meta", META),
];

impl Input {
    fn named_inputs() -> impl Iterator<Item = (&'static str, Self)> {
        NAMED_KEYS
            .iter()
            .map(|&(name, key)| (name, Self::Key(key.into())))
            .chain(
                NAMED_CHARACTERS
                    .iter()
                    .map(|&(name, ch)| (name, Self::Key(ch))),
            )
            .chain(WHEEL_INPUTS.iter().copied())
    }

    fn from_name(name: &str) -> Option<Self> {
        if name.len() == 1 && name.as_bytes()[0].is_ascii_alphanumeric() {
            return Some(Self::Key(char::from(
                name.as_bytes()[0].to_ascii_lowercase(),
            )));
        }
        Self::named_inputs()
            .find_map(|(label, input)| label.eq_ignore_ascii_case(name).then_some(input))
    }

    fn name(self) -> Option<String> {
        if let Self::Key(ch) = self
            && ch.is_ascii_alphanumeric()
        {
            return Some(ch.to_ascii_uppercase().to_string());
        }
        Self::named_inputs().find_map(|(label, input)| (input == self).then(|| label.to_owned()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Binding {
    input: Input,
    modifiers: u8,
}

impl Binding {
    fn new(input: Input, mut modifiers: u8) -> Self {
        // Shift used to produce '+' is implicit on layouts that require it.
        if input == Input::Key('+') {
            modifiers &= !SHIFT;
        }
        Self { input, modifiers }
    }

    fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('+').map(str::trim);
        let name = parts.next_back()?;
        let mut modifiers = 0;
        for part in parts {
            let bit = MODIFIERS
                .iter()
                .find_map(|&(name, bit)| name.eq_ignore_ascii_case(part).then_some(bit))?;
            if modifiers & bit != 0 {
                return None;
            }
            modifiers |= bit;
        }
        Some(Self::new(Input::from_name(name)?, modifiers))
    }

    fn from_event(key: &str, wheel: i32, modifiers: u8) -> Option<Self> {
        let input = match wheel.cmp(&0) {
            std::cmp::Ordering::Greater => Input::WheelUp,
            std::cmp::Ordering::Less => Input::WheelDown,
            std::cmp::Ordering::Equal => {
                let mut chars = key.chars();
                let ch = chars.next()?;
                if chars.next().is_some() {
                    return None;
                }
                Input::Key(ch.to_ascii_lowercase())
            }
        };
        Some(Self::new(input, modifiers))
    }

    fn name(self) -> Option<String> {
        let input = self.input.name()?;
        let mut name = String::new();
        for &(label, bit) in MODIFIERS {
            if self.modifiers & bit != 0 {
                name.push_str(label);
                name.push('+');
            }
        }
        name.push_str(&input);
        Some(name)
    }
}

pub fn capture_binding(key: &str, wheel: i32, modifiers: u8) -> Option<String> {
    Binding::from_event(key, wheel, modifiers)?.name()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hotkeys {
    text: Vec<String>,
    bindings: Vec<(Binding, usize)>,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self::parse(ACTIONS.iter().map(|action| action.default.into()).collect())
            .expect("default hotkeys must be valid")
    }
}

impl Hotkeys {
    pub fn parse(mut text: Vec<String>) -> Result<Self, String> {
        assert_eq!(text.len(), ACTIONS.len());
        let mut bindings = Vec::<(Binding, usize)>::new();
        for (index, value) in text.iter_mut().enumerate() {
            let action = &ACTIONS[index];
            *value = value.trim().to_owned();
            if value.is_empty() {
                continue;
            }
            for part in value.split('/') {
                let binding = Binding::parse(part)
                    .ok_or_else(|| format!("{} の割り当てを確認してください", action.label))?;
                if let Some((_, other)) = bindings.iter().find(|(existing, _)| *existing == binding)
                {
                    return Err(format!(
                        "{} と {} で {} が重複しています",
                        ACTIONS[*other].label,
                        action.label,
                        part.trim()
                    ));
                }
                bindings.push((binding, index));
            }
        }
        Ok(Self { text, bindings })
    }

    pub fn values(&self) -> &[String] {
        &self.text
    }

    pub fn action(&self, key: &str, wheel: i32, modifiers: u8) -> Option<&'static str> {
        let binding = Binding::from_event(key, wheel, modifiers)?;
        self.bindings
            .iter()
            .find_map(|(candidate, index)| (*candidate == binding).then_some(ACTIONS[*index].id))
    }

    pub fn label(&self, id: &str) -> &str {
        ACTIONS
            .iter()
            .position(|action| action.id == id)
            .map_or("", |index| {
                self.text[index].split('/').next().unwrap_or("").trim()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captured_chords_round_trip_and_match_the_original_event() {
        let cases = [
            ("G".into(), 0, CTRL, "Ctrl+G"),
            (Key::LeftArrow.into(), 0, SHIFT, "Shift+Left"),
            (Key::F5.into(), 0, ALT, "Alt+F5"),
            ("+".into(), 0, CTRL | SHIFT, "Ctrl+Plus"),
            ("/".into(), 0, 0, "Slash"),
            ("".into(), -1, CTRL | ALT, "Ctrl+Alt+WheelDown"),
        ];
        for (key, wheel, modifiers, expected) in cases {
            let key: slint::SharedString = key;
            let captured = capture_binding(key.as_str(), wheel, modifiers).unwrap();
            assert_eq!(captured, expected);
            assert_eq!(
                Binding::parse(&captured),
                Binding::from_event(key.as_str(), wheel, modifiers)
            );
        }
    }

    #[test]
    fn unsupported_inputs_and_modifier_keys_alone_do_not_register() {
        for key in [
            Key::Escape.into(),
            Key::Control.into(),
            "あ".into(),
            "ab".into(),
            "".into(),
        ] {
            let key: slint::SharedString = key;
            assert_eq!(capture_binding(key.as_str(), 0, CTRL), None);
        }
    }

    #[test]
    fn default_inputs_preserve_playback_and_waveform_controls() {
        let keys = Hotkeys::default();
        assert_eq!(keys.action(" ", 0, 0), Some("play"));
        assert_eq!(keys.action("o", 0, CTRL), Some("open"));
        assert_eq!(keys.action("O", 0, 0), Some("loop-b"));
        assert_eq!(keys.action("+", 0, CTRL | SHIFT), Some("zoom-in"));
        assert_eq!(keys.action("", -1, CTRL), Some("zoom-out"));
        assert_eq!(keys.action("", 1, 0), Some("left"));
        assert_eq!(keys.action("a", 0, CTRL), None);
    }

    #[test]
    fn custom_and_disabled_bindings_validate_and_dispatch() {
        let mut values = Hotkeys::default().text;
        values[1] = "Shift+Space / Alt+WheelUp".into();
        let keys = Hotkeys::parse(values.clone()).unwrap();
        assert_eq!(keys.action(" ", 0, 0), None);
        assert_eq!(keys.action(" ", 0, SHIFT), Some("play"));
        assert_eq!(keys.action("", 1, ALT), Some("play"));
        values[1].clear();
        assert_eq!(Hotkeys::parse(values.clone()).unwrap().label("play"), "");
        values[1] = "o+ctrl".into();
        assert!(Hotkeys::parse(values.clone()).is_err());
        values[1] = "ctrl+o".into();
        assert!(Hotkeys::parse(values).unwrap_err().contains("重複"));
    }
}
