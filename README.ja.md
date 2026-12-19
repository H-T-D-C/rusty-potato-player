# Rusty Potato Player

[English](README.md) | **日本語**

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-dark.svg)](https://slint.dev)

Rusty Potato Player（`v1.4.0`）は、Rust と Slint で開発した軽量・ポータブルな Windows x64 向け音楽プレーヤーです。[PotatoMusicPlayer](https://github.com/H-T-D-C/PotatoMusicPlayer)（`v1.3.0-beta`、WPF / LibVLC 版）の後継として、1曲をじっくり聴き込むための高速起動・省メモリ・滑らかな拡大波形操作を目指して設計しています。

## 主な機能

- **ローカル音源の再生**: WAV（PCM）、MP3、FLAC、Ogg Vorbis（モノラル／ステレオ）に対応。メタデータの曲名・アーティスト、平均ビットレート、サンプリングレート、チャンネル数を表示します。
- **波形表示とミニマップ**: 左流再生、再生位置を左から 1/4 に保ったズーム、ミニマップの左右ハンドルによる幅変更と枠内ドラッグ移動、表示範囲の秒／% 切替、波形を隠した小型表示、選択的 `.wfp` 波形キャッシュ（既定: 解析 1.0 秒以上の曲のみ保存、上限 3 MiB）を備えています。
- **細かな再生制御**: 0.25〜2.0 倍速再生（Sinc 256 + Linear リサンプリングによる音程追従）、1曲ループ再開時の待機時間設定（0〜60 秒）、A–B 範囲ループ、秒または `%` での指定時刻移動・指定範囲表示に対応します。
- **Windows 連携とポータブル設計**: 実行ファイル単体で動作し、設定・履歴・任意ログ・波形キャッシュを隣の `data/` に保存します。Windows 既定出力への自動追従と指定機器の再接続復帰、タスクバーサムネイル操作、常に最前面、ウィンドウサイズ固定、全画面表示、ライト／ダーク／システムテーマ（OS 追従）、カスタマイズ可能なホットキーに対応します。
- **TOML による言語切替・拡張**: `ja_jp` と `en_us` を内蔵し、既定では OS の表示言語に自動で合わせます。実行ファイル横の `data/lang/` に `<locale>.toml` を置くだけで新しい言語の追加や文言の上書きができます。

## 旧版（WPF `1.3.0-beta`）からの改善結果

旧版（WPF / LibVLC 版 `1.3.0-beta`）と同一 PC・同一条件で比較した実測結果の要点です。

- **応答性**: 空起動から操作可能になるまで **約 11 倍高速化**（`733.98 ms → 65.22 ms`、**-91.1%**）、終了時間も **-88.2%**（`163.74 ms → 19.24 ms`）。
- **メモリ使用量**: 60秒再生中の Private Working Set を **約 1/20** へ削減（`103.76 MiB → 5.08 MiB`、**-95.1%**）、1時間 MP3 解析時のピークも **-96.6%**（`158.63 MiB → 5.36 MiB`）。
- **CPU 使用率・配布サイズ**: 60秒再生中の CPU 使用率を **約 1/26** へ低減（`4.44% → 0.17%`、**-4.27 pt**、待機時は `0.00%`）、ポータブル ZIP / 展開後サイズも **-95.9%**（`186.77 / 424.27 MiB → 7.74 / 17.20 MiB`）。

測定条件: Windows 11 10.0.26300、Ryzen 7 7840HS（16論理CPU）、96 DPI、可視 `900 × 230`、左流、波形・ミニマップオン（3分 MP3 交互 10 組／1時間 MP3 交互 3 組／60秒連続計測、Rust 版はリリース前 `cc24867` で計測）。詳細条件と全試行データは [docs/performance.md](docs/performance.md) および [docs/reference/benchmark-wpf-vs-rust-20261219.csv](docs/reference/benchmark-wpf-vs-rust-20261219.csv) を参照してください。

| 指標（中央値） | 旧版 WPF `1.3.0-beta` | Rust 版（`cc24867`） | 差・削減率 |
| --- | ---: | ---: | ---: |
| 配布 ZIP / 展開後サイズ | 186.77 / 424.27 MiB | 7.74 / 17.20 MiB | -95.9% / -95.9% |
| 空起動 → ウィンドウ応答 | 733.98 ms | 65.22 ms | -91.1% |
| 60秒待機中 CPU / Private Working Set | 0.0277% / 88.66 MiB | 0.0000% / 3.83 MiB | -0.0277 pt / -95.7% |
| 60秒再生中 CPU / Private Working Set | 4.4384% / 103.76 MiB | 0.1676% / 5.08 MiB | -4.2708 pt / -95.1% |
| 1時間 MP3 解析完了 / ピーク Private WS | 5,463.52 ms / 158.63 MiB | 2,132.93 ms / 5.36 MiB | -61.0% / -96.6% |
| 終了要求 → プロセス終了 | 163.74 ms | 19.24 ms | -88.2% |

## 使い方と既定のショートカット

ポータブル ZIP を任意のフォルダーに展開し、`rusty-potato-player.exe` を起動します。**ファイル → 開く…**（`Ctrl+O`）、ウィンドウへのドラッグ＆ドロップ、**ファイル → 最近再生した曲**、または起動引数から曲を開けます。

| 操作 | 既定の動作 |
| --- | --- |
| `Space`、`Home`、`End` | 再生／一時停止、先頭へ戻る、停止 |
| `←` / `→`、`,` / `.` | 5秒スキップ／0.1秒微調整 |
| `A` / `D`、`S` | 再生速度を下げる／上げる、等速（1.00×）に戻す |
| `↑` / `↓`、`M` | 音量を上げる／下げる、ミュート切替 |
| `Ctrl+G` | 指定時刻へ移動（秒または `%`、例: `12.5`、`25%`） |
| `Ctrl+R` | 再生位置を変えずに指定範囲を表示 |
| `Ctrl` ＋ ホイール / `Ctrl` ＋ `+`、`-`、`0` | 再生位置を左から 1/4 に保って拡大・縮小／曲全体を表示 |
| ミニマップの左右ハンドル／枠ドラッグ | 表示幅の変更／表示範囲の移動（枠外ドラッグでシーク） |
| 主波形の `Shift` ＋ ドラッグ | 左右どちらからでも A–B ループ範囲を指定 |
| `I`、`O`、`L`、`X` | 始点 A 設定、終点 B 設定、ループ切替（A–B／1曲）、ループ解除 |
| `W` | 波形の表示／非表示と小型ウィンドウ切替 |

すべてのショートカットは **ファイル → 設定… → ホットキー** から変更できます。設定は実行ファイルと同じフォルダーの `data/settings.toml` にコメントを保ったまま保存されます。アップデート時は既存の `data/` を上書きせず `rusty-potato-player.exe` を差し替えてください。

## ソースからのビルド

Windows x64 環境で Rust MSVC ツールチェーンと Visual Studio C++ Build Tools を用意し、以下を実行します。

```powershell
cargo build --release
cargo run --release -- "C:\Music\track.flac"
```

## 設計資料

- [移行計画](PLAN.md)
- [内部設計](docs/architecture.md) ・ [画面仕様](docs/ui.md) ・ [設定仕様](docs/settings.md)
- [性能比較](docs/performance.md) ・ [リサンプリング比較](docs/resampling.md)

## ライセンス

本体は [MIT License](LICENSE) で公開しています。Slint（Slint Royalty-free Desktop, Mobile, and Web Applications License v2.0 に基づき利用）や Symphonia（MPL-2.0）をはじめとするサードパーティライセンス表記は [THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt) を参照してください。
