# Rusty Potato Player

Rusty Potato Player is a lightweight Windows music player in development, built with Rust and Slint for close listening to one track at a time.

このルールはリポジトリ全体で作業するエージェントに適用する。

## ブランチ運用

- 日常の開発は `dev` で行う。変更がひと段落したら、公開用の `master` に取り込む。
- `master` にはアプリのビルドに必要な最小限のファイルとドキュメント類を含める。開発専用の `AGENTS.md`、`docs/reference/rubato-compare/`、`docs/reference/screenshot/`、`docs/tweaks-plan.md` は `dev` に置き、`master` には含めない（ローカルメモの `docs/tweaks.md` は `.gitignore` 対象）。比較結果の資料は `master` にも含める。
- `master` への取り込みは `git merge --no-ff --no-commit dev` で開始し、必要な競合を解消してから開発専用ファイルを除く。コミット前にステージ済みの差分を確認する。`master` の変更を `dev` に取り込む場合は、開発専用ファイルが `dev` に残ることを確認する。

## 作業の進め方

- 最初に `git status --short` と [PLAN.md](PLAN.md) を確認し、変更箇所に関連する設計資料を `docs/` から読む。既存の作業は保持し、変更を依頼の範囲に絞る。
- ユーザーへの説明と設計資料は原則日本語、README とコミットメッセージは英語で書く。
- 決定済みの仕様を優先する。再生操作の未決定部分は必要になった時点で Cakewalk の挙動を確認し、提案と決定事項を区別する。
- 仕様を変更したら、対応する設計資料と回帰試験も更新する。README では実装済みの機能と計画中の機能を区別する。

## 設計と実装

- Windows x64 向けのポータブル配布を前提にする。判断に迷ったら、起動時間、描画負荷、メモリ使用量、配布サイズを抑えられるシンプルな実装を選ぶ。
- 依存を追加する前に標準ライブラリと採用済みのクレートで実現できるか確認する。追加する場合は必要な機能に絞り、理由を説明する。
- [内部設計](docs/architecture.md) に従い、UI、再生制御、波形生成を分離する。波形解析の完了を待たずに再生できるようにする。
- CPAL の音声出力コールバックでは、メモリ確保、ロック待ち、ファイル操作、ログ出力、UI 更新を行わない。
- 性能改善を報告するときは [計測手順](docs/performance.md) に沿って条件と実測値を示す。未測定の効果は見込みと明記する。

## 変更の確認

- Rust コードを変更したら、対象パッケージで次の確認を行う。動作を変更する場合は、対応するテストを追加または更新する。

  ```powershell
  cargo fmt --check
  cargo clippy --all-targets -- -D warnings
  cargo test
  ```

- 比較プログラムは独立したパッケージ。変更時は `docs/reference/rubato-compare/` で同じ確認を行う。
- ドキュメントのみの変更では、相対リンクと記載内容の整合性を確認する。実行できなかった確認は理由とともに報告する。

## コミット

- 件名は `type(scope): summary` 形式とする。先頭に変更の主目的を表す小文字のカテゴリを置く。`(scope)` は任意。
- 件名の説明部分は英語の動詞の原形で始め、末尾にピリオドを付けない。本文を書く場合も英語で、変更理由や影響を簡潔に説明する。
- 目的ごとに変更をまとめる。コミット前に `git diff --cached` と `git diff --cached --check` で差分を確認する。ビルド生成物、個人設定、ログ、キャッシュは含めない。

| カテゴリ | 用途 |
| --- | --- |
| `feat` | 新機能 |
| `fix` | 不具合修正 |
| `perf` | 性能改善 |
| `refactor` | 挙動を維持したコード整理 |
| `docs` | 設計資料、README、開発ルール |
| `test` | テストの追加・修正 |
| `build` / `ci` | ビルド・依存関係の変更 / CI の変更 |
| `chore` | その他の保守作業 |

### 件名の例

```text
feat(playback): add A-B loop controls
fix(audio): preserve playback position when switching devices
perf(waveform): reuse the waveform image during playback
docs: add repository guidelines for agents
```
