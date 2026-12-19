# Rusty Potato Player

**English** | [日本語](README.ja.md)

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-dark.svg)](https://slint.dev)

Rusty Potato Player (`v1.5.0`) is a lightweight, portable Windows x64 music player built with Rust and Slint. As the successor to [PotatoMusicPlayer](https://github.com/H-T-D-C/PotatoMusicPlayer) (`v1.3.0-beta`, WPF / LibVLC), it is designed for close listening to one track at a time with fast startup, low memory usage, and smooth zoomed waveform navigation.

## Highlights

- **Local Audio Playback**: WAV (PCM), MP3, FLAC, and Ogg Vorbis (mono / stereo), with metadata title/artist display, average audio bitrate, sample rate, and channel info.
- **Optional volume normalization** — Enable it in Other or Settings → Audio & Playback. The first play starts at your chosen volume and adjusts after analysis. Measurements are cached in `data/loudness/` for subsequent plays.
- **Interactive Waveform & Minimap**: Left-flow playback, playhead-anchored zooming (keeps the playhead at 1/4 from the left), minimap resize handles and frame panning, seconds / percentage range toggle, compact waveform-hidden mode, and selective `.wfp` overview caching (default: saves scans taking 1.0 s or longer, up to 3 MiB).
- **Precision Listening Controls**: 0.25×–2.0× playback speed (with pitch shift via Sinc 256 + Linear resampling), single-track repeat with configurable restart wait time (0–60 s), A–B range looping, and numeric seek / waveform range dialogs (seconds or `%`).
- **Windows Integration & Portability**: Single standalone `.exe` with portable `data/` storage (`settings.toml`, `recent.toml`, optional debug logs, waveform cache), automatic Windows default output tracking and preferred-device reconnection, taskbar thumbnail controls, always-on-top, window size lock, fullscreen, light / dark / system theme (live OS sync), and customizable hotkeys.
- **Appearance** — Choose an installed font and text size in Settings → General. Save one custom palette in Settings → Colors and select it from the theme menu.
- **Extensible Localization (TOML)**: Built-in `ja_jp` and `en_us` (follows the OS display language by default). Place additional `<locale>.toml` files in `data/lang/` next to the executable to add or override languages.

## Performance vs. WPF `1.3.0-beta` (Measured at `v1.4.0`)

Compared with the previous WPF / LibVLC release (`1.3.0-beta`) under identical conditions on the same machine, the Rust rewrite achieves (measured as of `v1.4.0`, commit `cc24867`):

- **Responsiveness**: Empty startup **~11× faster** (`733.98 ms → 65.22 ms`, **-91.1%**) and graceful exit **-88.2%** (`163.74 ms → 19.24 ms`).
- **Memory**: 60 s playback Private Working Set **~20× lower** (`103.76 MiB → 5.08 MiB`, **-95.1%**); 1-hour MP3 analysis peak **-96.6%** (`158.63 MiB → 5.36 MiB`).
- **CPU & Footprint**: 60 s playback CPU usage **~26× lower** (`4.44% → 0.17%`, **-4.27 pt**; idle `0.00%`), and portable ZIP / extracted size **-95.9%** (`186.77 / 424.27 MiB → 7.74 / 17.20 MiB`).

Measured on Windows 11 10.0.26300, Ryzen 7 7840HS (16 logical CPUs), 96 DPI, visible `900 × 230` window, left-flow, waveform & minimap on (10 alternating pairs for 3-min MP3 / 3 pairs for 1-hour MP3 / 60 s sustained runs; Rust measured as of `v1.4.0`, commit `cc24867`). Full conditions and per-trial data are in [docs/performance.md](docs/performance.md) and [docs/reference/benchmark-wpf-vs-rust-20261219.csv](docs/reference/benchmark-wpf-vs-rust-20261219.csv).

| Metric (median) | WPF `1.3.0-beta` | Rust `v1.4.0` (`cc24867`) | Change |
| --- | ---: | ---: | ---: |
| Portable ZIP / Extracted size | 186.77 / 424.27 MiB | 7.74 / 17.20 MiB | -95.9% / -95.9% |
| Empty startup to responsive window | 733.98 ms | 65.22 ms | -91.1% |
| 60 s idle CPU / Private Working Set | 0.0277% / 88.66 MiB | 0.0000% / 3.83 MiB | -0.0277 pt / -95.7% |
| 60 s playback CPU / Private Working Set | 4.4384% / 103.76 MiB | 0.1676% / 5.08 MiB | -4.2708 pt / -95.1% |
| 1-hour MP3 scan completion / peak Private WS | 5,463.52 ms / 158.63 MiB | 2,132.93 ms / 5.36 MiB | -61.0% / -96.6% |
| Graceful exit time | 163.74 ms | 19.24 ms | -88.2% |

## Usage & Default Shortcuts

Extract the portable ZIP anywhere and run `rusty-potato-player.exe`. Open a track via **File → Open…** (`Ctrl+O`), drag and drop onto the window, **File → Recent Tracks**, or pass a file path as a command-line argument.

| Control | Default Action |
| --- | --- |
| `Space`, `Home`, `End` | Play / pause, return to start, stop |
| `Left` / `Right`, `,` / `.` | Skip by 5 s / nudge by 0.1 s |
| `A` / `D`, `S` | Slow down / speed up, reset to 1.00× |
| `Up` / `Down`, `M` | Volume up / down, toggle mute |
| `Ctrl+G` | Go to time (seconds or `%`, e.g. `12.5` or `25%`) |
| `Ctrl+R` | Show waveform range without seeking |
| `Ctrl` + wheel / `Ctrl` + `+`, `-`, `0` | Zoom keeping playhead at 1/4 from left / show full track |
| Drag minimap handles / frame | Resize or pan visible range (drag outside frame to seek) |
| `Shift` + drag on main waveform | Set an A–B loop in either direction |
| `I`, `O`, `L`, `X` | Set A, set B, toggle loop (A–B or track), clear loop |
| `W` | Toggle waveform display and compact window height |

All shortcuts can be customized under **File → Settings… → Hotkeys**. Preferences are stored in `data/settings.toml` next to the executable while preserving comments. When updating to a new release, replace `rusty-potato-player.exe` without overwriting your `data/` folder.

## Build from Source

Requires Windows x64 with the Rust MSVC toolchain and Visual Studio C++ Build Tools:

```powershell
cargo build --release
cargo run --release -- "C:\Music\track.flac"
```

## Documentation

Design notes and benchmark records (in Japanese):
- [Migration Plan](PLAN.md)
- [Architecture](docs/architecture.md) · [UI Spec](docs/ui.md) · [Settings](docs/settings.md)
- [Performance Comparison](docs/performance.md) · [Resampling Benchmark](docs/resampling.md)

## License

Licensed under the [MIT License](LICENSE). Third-party notices—including Slint (used under the Slint Royalty-free Desktop, Mobile, and Web Applications License v2.0) and Symphonia (MPL-2.0)—are listed in [THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt).
