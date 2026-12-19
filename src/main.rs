#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod audio;
mod dialog;
mod hotkeys;
mod i18n;
mod logger;
mod personalization;
mod playback;
mod recent;
mod settings;
mod taskbar;
mod waveform;

slint::include_modules!();

fn main() -> Result<(), slint::PlatformError> {
    app::run(std::env::args_os().nth(1).map(Into::into))
}
