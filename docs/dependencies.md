# 外部ライブラリの比較案

[移行計画](../PLAN.md) ・ [内部設計](architecture.md) ・ [性能の比較手順](performance.md)

Windows x64 のポータブル配布を前提に、Slint、Symphonia、CPAL に加えて以下のライブラリを初期方針とする。アプリ全体の配布容量、起動時間、CPU 使用率の差はまだ測定していない。

| 導入の時期 | 第一候補 | 判断の理由 |
| --- | --- | --- |
| 最初の再生試作 | rtrb | 再生ワーカーから CPAL へ、事前に確保した領域で音声を渡せる |
| 出力周波数の変換・変速 | rubato の Sinc 256 + Linear | 変換と音程も変わる変速をまとめて扱える。等速かつ周波数が一致すれば処理を省く |
| ファイル選択 | windows、windows-core | Windows 標準の画面で選択確定の通知を受け取り、終了処理と再生開始を分離できる |
| 設定画面 | toml_edit | 手書きのコメントや並び順を保ちやすい |
| 波形キャッシュ | xxhash-rust の xxh3 機能 | 曲のパスから再起動後も同じファイル名を作る。音源全体の読み直しは不要 |

## 再生制御と出力

試作では Slint のソフトウェア描画と Winit を有効にした。タイトルバーの移動と右下のリサイズには Winit のウィンドウ操作を使うため、Slint を 1.19 系に固定した。rubato には `audioadapter-buffers` を介してステレオのバッファを渡す。これは rubato も利用している依存先で、アプリから直接使うために明記した。

Symphonia でデコードし、必要なときだけ再生ワーカーで変換する。変換した音声はリングバッファに入れ、CPAL の出力コールバックが取り出す。波形解析には変速前の音源を使う。

### リングバッファ

| 候補 | メリット | デメリット・注意点 |
| --- | --- | --- |
| [rtrb](https://docs.rs/rtrb/latest/rtrb/) | 書き手と読み手が各1つなら、固定容量で相手を待たずに読み書きできる。[通常の依存先](https://docs.rs/crate/rtrb/latest)がない | 出力先を増やす場合は分配が必要。シーク前の音声を破棄するタイミングはアプリで管理する |
| [ringbuf](https://docs.rs/ringbuf/latest/ringbuf/) | まとまったデータの転送ができ、静的領域とヒープを選べる | 今回は固定容量のヒープだけで足りる。[通常の依存先](https://docs.rs/crate/ringbuf/latest)に crossbeam-utils がある |

出力が 48 kHz、ステレオ、f32 の場合、50 ms 分は 2,400 フレーム × 2 × 4 バイトで **18.75 KiB**。20、50、100 ms を試し、波形生成中の音切れとシーク後に新しい音が出るまでの時間を比べる。これはアプリの音声領域だけの容量で、出力機器の遅延は別に測る。

空のときは不足分を無音で埋め、補った無音で曲の位置を進めない。満杯でも再生ワーカーは停止とシークを受け付ける。操作指示は低頻度なので標準のスレッドとチャネルを使う。出力コールバックでは待機、メモリ確保、ファイル操作を避ける。

### サンプリング周波数の変換と0.25〜2倍速再生

[処理時間と音質の実測結果](resampling.md)を踏まえ、案Bの Sinc 256 + Linear に固定する。音質設定の UI は設けない。

| 候補 | メリット | デメリット・注意点 |
| --- | --- | --- |
| [rubato の Sinc 補間](https://docs.rs/rubato/latest/rubato/struct.Async.html) | 高域の折り返しノイズを抑えるフィルターがある。変換比を設定できる | 多項式補間より計算量が多い。再生中に比率だけ変えてもフィルターは再計算されない |
| [rubato の多項式補間](https://docs.rs/rubato/latest/rubato/struct.Async.html) | 同じライブラリで軽い方式を試せる | 折り返しを防ぐフィルターがなく、特に高域に余分な音が生じ得る |
| [samplerate](https://docs.rs/samplerate/latest/samplerate/) | libsamplerate の複数の変換方式を利用でき、別実装で音質を比較できる | [ネイティブライブラリとの連携](https://docs.rs/crate/libsamplerate-sys/latest)が加わり、Windows ビルドの準備が増える |

- 出力フレーム数 ÷ 入力フレーム数は `出力Hz / (音源Hz × 再生倍率)`。48 kHz 同士の2倍速なら 0.5。等速で周波数が同じ場合は変換を通さない。
- [rubato の機能一覧](https://docs.rs/crate/rubato/latest/features)を確認し、可変比の変換だけを使う試作では既定の FFT 機能を外す。ここでの Async は入出力の比率を変えられる方式を指す。Tokio は不要。
- 0.25倍から2倍への切り替えでは、再生ワーカーで新しい比率に適したフィルターを準備して切り替える案を試す。変換の遅延とバッファ内の旧倍率の音声を考慮し、再生線のずれ、音飛び、高域の異音を確認する。44.1 kHz → 48 kHz と 48 kHz → 48 kHz の両方を試す。

## ファイル選択と Windows 連携

| 候補 | メリット | デメリット・注意点 |
| --- | --- | --- |
| [rfd](https://docs.rs/rfd/latest/rfd/) | 標準のファイル選択を同期・非同期の両方で呼べる | 同期呼び出し中の画面更新や親ウィンドウの扱いを Slint と組み合わせて確認する |
| [native-dialog](https://docs.rs/native-dialog/latest/native_dialog/) | ファイル選択とメッセージ表示をまとめられる | Windows の DPI 対応やマニフェスト設定を確認する。今回必要な機能は rfd と重なる |
| [windows](https://github.com/microsoft/windows-rs) から [IFileOpenDialog](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-ifileopendialog) を直接利用 | Windows 固有の動作を細かく制御できる。将来タスクバー連携にも使える | COM の初期化やエラー処理を自分で扱う。コード量が増え、配布物が小さくなる保証はない |

試作では rfd 0.15.4 を使った。選択確定後に数秒待った事例を調べるため、Slint 経由で利用していた windows と windows-core を直接使う。rfd の非同期処理はダイアログの解放と COM の終了処理を済ませてから結果を通知する。変更後は専用スレッドで Show の成功を確認してパスを取得した時点で UI に通知する。計測時だけ IFileDialogEvents の OnFileOk を監視する。バージョン表示も MessageBoxW に移し、rfd への依存を外した。

## 設定と波形キャッシュ

| 用途 | 第一候補と利点 | 注意点と代案 |
| --- | --- | --- |
| [設定](settings.md) | [toml_edit](https://docs.rs/toml_edit/latest/toml_edit/) で既存文書の変更箇所だけを編集する。[parse と display](https://docs.rs/crate/toml_edit/latest/features) から試す | 型や範囲の検査が必要。[toml と Serde](https://docs.rs/toml/latest/toml/) は構造体との変換が簡単だが、構造体から書き直すと元のコメントは残らない |
| [キャッシュのファイル名](waveform-format.md) | [xxhash-rust](https://docs.rs/xxhash-rust/latest/xxhash_rust/xxh3/index.html) の xxh3_128 でパスを固定長にする | ハッシュ衝突の可能性がある。[sha2](https://docs.rs/sha2/latest/sha2/) の SHA-256 は衝突耐性を重視する場合の候補。短いパスの処理時間差は小さいと見込み、配布サイズの差も確認する |

設定値の差し替え時は行末コメントを含む書式も引き継ぐ。前行と行末にコメントのある設定を変更・保存して比較する。履歴の形式は未決定。履歴も別の TOML にすると JSON 専用の依存追加を避けられる。

キャッシュはパスのバイト表現を固定する。ファイル名は検索用とし、音源サイズ、更新日時、形式バージョンも照合する。初版の .wfp は無圧縮で標準のバイト変換とファイル入出力を使う。圧縮ライブラリは保留する。

## 専用ライブラリを追加する条件

| 機能 | まず使うもの | 追加候補と判断基準 |
| --- | --- | --- |
| 曲名・アーティスト | [Symphonia のメタデータ](https://docs.rs/symphonia/latest/symphonia/#metadata)を利用。取得できない曲名はファイル名で代替 | [lofty](https://docs.rs/lofty/latest/lofty/) は対応タグが豊富。手持ちの音源で取りこぼしが多い場合に追加の読み取りコストと比較する |
| 波形描画 | Slint の [SharedPixelBuffer](https://docs.rs/slint/latest/slint/struct.SharedPixelBuffer.html) に縦棒や最小値から最大値までの線を描く | [tiny-skia](https://docs.rs/tiny-skia/latest/tiny_skia/) は滑らかな線や曲線に便利。描画時間と画質に差が出る場合に試す |
| [エラー処理](errors.md) | 標準の Result と用途別の列挙型で、再生を継続できるかを判断する | [thiserror](https://docs.rs/thiserror/latest/thiserror/) はエラー変換や表示の定型コードを減らせる。ビルド時にマクロを使う |
| デバッグログ | 有効な場合だけ標準の BufWriter で .log に追記。音声出力処理の外で書く | [log](https://docs.rs/log/latest/log/) は複数のライブラリからの記録をまとめる場合に便利。出力先の実装は別途必要 |

## 軽さの確認

1. [Slint の機能](https://docs.rs/slint/latest/slint/docs/cargo_features/index.html)を Winit とソフトウェア描画中心に絞る。GPU 対応を追加した構成は別に測る。Symphonia は MP3、FLAC、Ogg Vorbis、WAV PCM のデコードに必要な機能を有効にする。
2. `cargo tree --target x86_64-pc-windows-msvc -e normal,features` と `cargo tree --target x86_64-pc-windows-msvc -d` で有効な機能と重複バージョンを調べる。すでに間接的に含まれるライブラリも確認する。
3. 同じ Release 設定で候補を一つずつ入れ替え、配布 ZIP と展開後のサイズ、起動から初音までの時間、再生中の CPU・メモリ、音切れ、波形の描画時間を[比較表](performance.md)に残す。
