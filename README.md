# Rusty Potato Player

Rusty Potato Player is a lightweight, portable music player for Windows x64. This Rust and Slint rewrite of [PotatoMusicPlayer](https://github.com/H-T-D-C/PotatoMusicPlayer) is designed for close listening to one track at a time.

The prototype plays local WAV (PCM), MP3, FLAC, and Ogg Vorbis files in mono or stereo. It supports waveform zoom, seeking, single-track repeat, A–B looping, and playback from 0.25× to 2× with a corresponding change in pitch.

The player shows the file name with extension, or the metadata title when present (in which case the uppercase file extension is shown in the details line alongside artist, bitrate, sample rate, and channel count). New waveform caches store the average audio bitrate after the first full scan. Older caches still load without a bitrate. Opening a track with the waveform hidden skips the scan.

## Run on Windows

With the Rust MSVC toolchain and Visual Studio C++ Build Tools installed, run `cargo run --release`. Drop a track onto the player, choose **ファイル → 開く** (Ctrl+O), or pass a file path at launch. If you drop multiple files, the player opens the first one with a supported extension.

```powershell
cargo run --release -- "C:\Music\track.flac"
```

| Control | Action |
| --- | --- |
| Space, Home, End | Play or pause, return to start, stop |
| Left / Right, `,` / `.` | Seek by 5 seconds / nudge by 0.1 seconds |
| A / D, S | Decrease or increase speed, reset to 1× |
| Up / Down, M | Adjust volume, toggle mute |
| Ctrl+G | Seek by seconds or percentage of the full track (e.g. `12.5` or `25%`), respecting A–B limits |
| Ctrl+R | Show a waveform interval without seeking. Enter each endpoint in seconds or percent. Press Esc to cancel |
| Ctrl + wheel / Ctrl + `+`, `-`, `0` | Zoom keeping the playhead at 1/4 from the left / reset to full track |
| Drag minimap handles / frame | Resize or pan the visible range (drag outside the frame to seek) |
| Shift + drag on the main waveform | Set an A–B loop in either direction |
| I, O | Mark A at the current position, then mark B and return to A |
| L | Toggle the marked loop, or single-track repeat if no range is set |
| X | Clear loop markers and turn repeat off |
| W | Toggle the waveform and compact window height |

Loop controls are also available under **再生 → ループ設定**. While an A–B loop is active, seeks stay between A and the last frame before B. Home returns to A and End stops there. Opening a different file clears the range.

The file picker skips adding tracks to Windows Recent Items, and **ファイル** also offers **ファイルの場所を開く** (Explorer) and **ターミナルで開く** for the loaded track. Top-bar menus open with a 0.2 s hover fade-in (60 ms hidden + 140 ms ramp, non-interactive until complete and canceled if the pointer leaves early, or immediate on click), switch instantly while active, expand submenus (**再生 → ループ設定**, **表示 → 波形 / モード**, **その他 → 出力機器**) side by side on hover, and fade out over 0.5 s when the pointer leaves (restoring immediately if re-entered). Clicking the visible range label below the minimap switches between seconds and percentage and persists the choice across restarts. Window controls under **表示** include always on top, lock window size, waveform visibility/zoom, light/dark/system theme switching (automatically following Windows theme changes when set to **システム**), and fullscreen (`Esc` to exit), alongside 8-way window resizing and minimize/maximize/close title-bar buttons. Choose an output device under **その他 → 出力機器**, or open **ファイル → 設定…** to configure startup restore options, output device, seek/volume/speed steps, waveform zoom/minimap layout, selective `.wfp` waveform caching (default: scans taking at least 1.0 second, up to 3 MiB, oldest evicted first, with usage display and manual clear), optional timing logs (`data/logs/`), and shortcuts to open the portable `data/` folder or `settings.toml`. The default output follows Windows default changes and reconnections, and a disconnected preferred device falls back to the Windows default and automatically restores when reconnected. Preferences are saved in `data/settings.toml` next to the executable while preserving comments.

The shortcuts above are defaults. Open **ファイル → 設定… → ホットキー**, click a binding box, and press a key combination or scroll over the box to record a replacement. Press Esc to cancel recording. Use **初期化** to restore the row's defaults or **クリア** to remove its bindings.

Use the **File → Recent Tracks** (**ファイル → 最近再生した曲**) submenu to reopen or remove an individual track. Under **Settings → General**, you can switch the UI language (built-in `ja_jp` and `en_us`, following the OS language by default, or drop additional `<locale>.toml` files into `data/lang/` next to the executable), choose the theme, clear the history, and change its limit (50 tracks by default). Under **Settings → Audio & Playback**, you can also set a wait time (0–60 s) before restarting a single-track loop. Windows taskbar thumbnails provide play/pause, stop, return to start, and mute controls.

See the [design notes in Japanese](PLAN.md) and [resampling benchmark results](docs/resampling.md).
