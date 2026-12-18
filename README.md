# Rusty Potato Player

Rusty Potato Player is a lightweight, portable music player for Windows x64. This Rust and Slint rewrite of [PotatoMusicPlayer](https://github.com/H-T-D-C/PotatoMusicPlayer) is designed for close listening to one track at a time.

The prototype plays local WAV (PCM), MP3, FLAC, and Ogg Vorbis files in mono or stereo. It supports waveform zoom, seeking, single-track repeat, A–B looping, and playback from 0.25× to 2× with a corresponding change in pitch.

The player shows the track title and artist when available. If the title is missing, it keeps the file name. The average audio bitrate appears after the full waveform scan. Opening a track with the waveform hidden skips that scan.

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
| Ctrl + wheel over the waveform | Zoom around the center of the visible range |
| Drag minimap handles / frame | Resize or pan the visible range (drag outside the frame to seek) |
| Shift + drag on the main waveform | Set an A–B loop in either direction |
| I, O | Mark A at the current position, then mark B and return to A |
| L | Toggle the marked loop, or single-track repeat if no range is set |
| X | Clear loop markers and turn repeat off |
| W | Toggle the waveform and compact window height |

Loop controls are also available under **再生 → ループ設定**. While an A–B loop is active, seeks stay between A and the last frame before B. Home returns to A and End stops there. Opening a different file clears the range.

The file picker skips adding tracks to Windows Recent Items. Choose a specific output device or the Windows default under **その他 → 出力機器…**; the default output follows Windows default changes and reconnections, and a disconnected preferred device falls back to the Windows default and automatically restores when reconnected. Waveform overviews that take at least 1.0 second to scan are cached under `data/cache/waveform/` (`.wfp`, up to 512 MiB, oldest evicted first) and can be cleared manually via **その他 → 波形キャッシュをクリア**. Preferences are restored from `data/settings.toml` next to the executable; only changed fields are saved on exit while preserving comments. To diagnose slow file opening, turn on **その他 → 計測ログ** before opening a track. Timing logs are stored in `data/logs/` until you delete them.

A settings dialog is planned. See the [design notes in Japanese](PLAN.md) and [resampling benchmark results](docs/resampling.md).
