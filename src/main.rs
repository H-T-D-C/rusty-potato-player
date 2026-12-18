#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod audio;
mod playback;
mod waveform;

slint::include_modules!();

fn main() -> Result<(), slint::PlatformError> {
    app::run(std::env::args_os().nth(1).map(Into::into))
}
