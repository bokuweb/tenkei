# date-fns の修正 3 件を生成入力で検証する

TanStack Oracles と Tenkei はともに旧版の 3 件すべてを検出した。不具合と seed の組み合わせで数えると、両者検出 14/15、Tenkei のみ 0/15、TanStack のみ 0/15、両者見逃し 1/15 だった。修正版での誤検出はどちらも 0/15。

[date-fns 3.3.0 の修正記録](https://github.com/date-fns/date-fns/releases/tag/v3.3.0)から、[固定入力で検証した 2 件](history-dates.md)と重ならない 3 件を選んだ。各行は 3.2.0 に対する結果。修正版は 3.3.0。どちらのランナーも同じ位置で最初の差を検出した。

| 対象と入力範囲 | seed 42 の旧版の値 | 修正版と期待値 | seed 42、43、44、45、46 の順で最初に差が出た位置（1 始まり） |
| --- | --- | --- | --- |
| [フランス語の `format`、2024 年 1 月の 1〜31 日を `do MMMM` で表示](https://github.com/date-fns/date-fns/pull/3662) | `31ème janvier` | `31 janvier` | 1、1、1、1、1 |
| [チェコ語の `formatDistance`、1〜31 分](https://github.com/date-fns/date-fns/pull/3269) | `minuta` | `1 minuta` | 22、4、32、7、差なし |
| [`differenceInSeconds`、−15000〜15000 ms](https://github.com/date-fns/date-fns/releases/tag/v3.3.0) | −12 ms で `-0` | `0` | 2、5、4、1、1 |

## 測定方法

[入力と全試行の結果](history-sampled.json)は Node.js 24.24.0、Vitest 4.1.12、TanStack Oracles 0.0.7、Tenkei のローカルビルド（基準コミット `73865c0`）を使用した。各条件で fast-check 4.10.2 の `fc.integer` から 32 件の配列を 1 履歴生成した。path は `0`、縮小なし。既知の不具合に合わせて関数と入力範囲を選んだため、この検出率から未知の不具合を発見する確率は推定できない。

[共通のテスト](history-cases/sampled.test.mjs)は各回とも全 32 件を実行し、最初の不一致で判定を返す。期待値は日付の表記規則、分数の語形、秒の整数部分から計算した。負のゼロは数値のまま比較し、JSON に記録するときだけ文字列 `"-0"` に変換した。JSON の `index` は 0 始まり。

[実行スクリプト](history-sampled.mjs)は両ランナーと両バージョンの入力を照合する。同じ版では出力と期待値も全件照合する。各入力で既知の不具合が発生したかをランナーの判定とは別に確認し、最初の差を `witness` に記録する。driver と check の呼び出し回数、Vitest の判定、失敗時の再生パス、終了コードを検査する。

## 見逃した履歴の対照実験

チェコ語の seed 46 は単数形の 1 分を含まなかった。[対照実験](history-boundary.json)では先頭 2 件の 2 分と 22 分だけを最小値 1 分と最大値 31 分で置き換え、残り 30 件は元の履歴と照合した。入力数は同じ 32 件。両者とも 5 回すべてで、旧版の 1 件目の誤りを検出し、修正版では通過した。見逃しを確認した後に追加したため、上の 15 組には含めない。

## 実行時間

ランナーの速度差は判断できない。各条件を新しい Vitest プロセスで 5 回繰り返し、実行順を交替した。表はランナーごとに 3 件 × 5 種類の seed × 2 バージョン × 5 回の計 150 回を集計した中央値と最小値、最大値。対照実験は除いた。プロセス全体の時間には Vitest の起動や依存関係の読み込みも含む。

| ランナー | プロセス全体 wallMs | Vitest 報告 testMs |
| --- | ---: | ---: |
| TanStack Oracles | 375.5 ms（286〜1002） | 5.65 ms（2.69〜32.25） |
| Tenkei | 402.5 ms（298〜1204） | 6.91 ms（4.58〜21.93） |

## 再実行

[ビルドと依存関係の準備](README.md)を済ませ、リポジトリのルートから順に実行する。最後のコマンドは直前に生成した `history-sampled.json` を参照する。

```sh
npm ci --prefix benchmarks/oracles/history-cases --ignore-scripts
node benchmarks/oracles/history-sampled.mjs
node benchmarks/oracles/history-sampled.mjs --boundary
```
