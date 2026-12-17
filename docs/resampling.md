# rubato の処理時間と音質の比較

[外部ライブラリ](dependencies.md) ・ [内部設計](architecture.md) ・ [比較プログラム](reference/rubato-compare/src/main.rs)

**案Bの Sinc 256 + Linear を採用する。** 音質設定の UI は設けない。フィルター長は256、補間は Linear、オーバーサンプリング係数は128、窓関数は BlackmanHarris2、カットオフは自動とする。等速かつ音源と出力のサンプリング周波数が同じ場合は変換を省く。

今回の2倍速の単体測定では、高音の折り返しを抑えながら、既定設定の Sinc 256 + Cubic と比べて計算時間を約44%削減できた。

## 方式の違い

[Async の多項式補間](https://docs.rs/rubato/latest/rubato/struct.Async.html)は、近くの音声サンプルから次の値を求める。Sinc は先にフィルターで不要な高域を抑え、[中間点を Linear や Cubic で補間](https://docs.rs/rubato/latest/rubato/enum.SincInterpolationType.html)する。Sinc の Linear でもフィルターは有効。

[フィルター長](https://docs.rs/rubato/latest/rubato/struct.SincInterpolationParameters.html)を128に短縮した場合と256のまま中間点の補間だけを軽くした場合を比較した。Sinc はいずれも窓関数 BlackmanHarris2、オーバーサンプリング係数128、カットオフ自動。256 + Cubic が rubato 5.1.1 の既定値。

## 出力1秒分の変換時間

単位はミリ秒。出力はすべて 48 kHz。小さいほど負荷が低い。

| 入力と再生倍率 | 多項式3次 | Sinc 128 + Linear | Sinc 256 + Linear | Sinc 256 + Cubic |
| --- | ---: | ---: | ---: | ---: |
| 44.1 kHz 等速 | 0.30 | 1.50 | 2.41 | 3.81 |
| 48 kHz 0.25倍 | 0.31 | 1.45 | 2.26 | 3.66 |
| 48 kHz 0.5倍 | 0.30 | 1.43 | 2.33 | 4.09 |
| 48 kHz 2倍 | 0.31 | 1.40 | 2.22 | 3.97 |

2倍速でも出力側が毎秒必要とするのは48,000フレーム。音源を読む速さは倍になる。デコードと波形生成はこの表に含まない。

## 正弦波での確認

値は入力の振幅を基準とした dB。目的の音は0に近いほど原音の強さを保ち、不要な音は負の値が大きいほど抑えられている。

| 測定対象 | 多項式3次 | Sinc 128 + Linear | Sinc 256 + Linear | Sinc 256 + Cubic |
| --- | ---: | ---: | ---: | ---: |
| 44.1 kHz 等速で 10 kHz の音の強さ | −0.459 | −0.0001 | −0.0001 | 約0 |
| 同条件で 10 kHz 成分を除いた残りの実効値、入力実効値比 | −31 | −105 | −105 | −127 |
| 44.1 kHz 等速で 20 kHz の音の強さ | −5.24 | −10.31 | −0.002 | −0.002 |
| 48 kHz 2倍で 9 kHz から生じる目的の 18 kHz | 約0 | −0.007 | 約0 | 約0 |
| 48 kHz 2倍で 18 kHz から生じる不要な 12 kHz | 約0 | −141 | −133 | −133 |
| 48 kHz 0.5倍で 10 kHz から生じる不要な 19 kHz | −31 | −149 | −137 | −137 |

2倍速では 18 kHz が計算上 36 kHz になる。48 kHz 出力で表現できる上限は 24 kHz なので、フィルターがないと 48 − 36 = 12 kHz に折り返す。実際の曲での聞こえ方は原音に含まれる高音の量や聴取環境で変わる。測定した周波数での結果であり、全帯域の保証や試聴結果ではない。

## 再現方法と制約

Windows x64、AMD Ryzen 7 7840HS、rubato 5.1.1、Release、FFT 機能なし。アプリ本体から独立した[比較用プロジェクト](reference/rubato-compare/Cargo.toml)をリポジトリのルートから実行する。

```powershell
cargo run --release --locked --manifest-path docs/reference/rubato-compare/Cargo.toml --target-dir target/rubato-compare/target
```

- ステレオ f32、出力固定480フレーム（10 ms）。変換比ごとに初期化してバッファを再利用。出力20秒分を1回慣らし、その後9回の経過時間の中央値を出力1秒分に換算した。CPU 占有率や最悪時の遅延は測定していない。
- 音質測定は振幅0.5の正弦波を使い、先頭100 msを除く1秒間について左チャンネルの対象周波数の振幅を求めた。残差は全体の平均電力から目的の周波数の電力を引いて計算する。丸め誤差で残差が0以下になると表示は -inf になる。
- 本番では変速時の初期化、切り替えの音飛び、シーク、変換遅延、音楽の試聴を別途確認する。[変換比の変更だけではフィルターが再計算されない](https://docs.rs/rubato/latest/rubato/struct.Async.html)ため、大幅な加速時は変換先に適したフィルターを再生ワーカーで準備する。
