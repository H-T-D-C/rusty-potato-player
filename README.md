# Rusty Potato Player

Rusty Potato Player is a lightweight, portable music player for Windows x64. This Rust and Slint rewrite of [PotatoMusicPlayer](https://github.com/H-T-D-C/PotatoMusicPlayer) is designed for close listening to one track at a time.

The prototype plays local WAV (PCM), MP3, FLAC, and Ogg Vorbis files in mono or stereo. It supports waveform zoom, seeking, single-track repeat, and playback from 0.25× to 2× with a corresponding change in pitch.

## Run on Windows

With the Rust MSVC toolchain and Visual Studio C++ Build Tools installed, run `cargo run --release`. Choose **ファイル → 開く** or pass a file path to start playback immediately.

```powershell
cargo run --release -- "C:\Music\track.flac"
```

| Control | Action |
| --- | --- |
| Space, Home, End | Play or pause, return to start, stop |
| Left / Right | Seek by five seconds |
| A / D, S | Decrease or increase speed, reset to 1× |
| Up / Down, M | Adjust volume, toggle mute |
| Ctrl + wheel over the waveform | Zoom around the center of the visible range |
| L, W | Toggle single-track repeat, toggle the waveform |

A–B looping, output device selection, saved settings, and disk caching are planned. See the [design notes in Japanese](PLAN.md) and [resampling benchmark results](docs/resampling.md).
