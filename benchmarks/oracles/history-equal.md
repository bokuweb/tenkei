# p-queue の時間枠の終端で実行上限を超える例

p-queue 9.3.5 に 0、100、100 ms の順でジョブを登録すると、Tenkei core だけが実行上限の超過を再現した。最後の登録を 101 ms にすると、今度は TanStack Oracles だけが再現した。結果を分けたのは仮想時計だった。同じ時計を使うと、両ランナーは全条件で同じ開始時刻を観測し、同じ判定を返した。

[上流の修正](https://github.com/sindresorhus/p-queue/commit/6af55a7a7cd641a0826fd66b88debf948f818fec)では、キューが空になった後に時間枠の終端で次の要求が来た場合の処理を変更した。[修正版 10.0.0](https://github.com/sindresorhus/p-queue/releases/tag/v10.0.0) には他の変更もある。ここでは 2 つの公開版を比較した。[9.3.0 の遅延](history-immutable.md)とは別の、上限超過 1 件を扱う。

## 3 件のジョブを登録する

固定枠は 100 ms、各枠で開始できるのは 1 件。開始直後に完了するジョブを 3 件登録し、開始時刻が同じ枠に入ったら違反とした。最初の登録を 0 ms に固定し、2 件目を 99 または 100 ms、3 件目を 100 または 101 ms とした。[テスト](history-cases/equal/window.test.mjs)は入力も観測値も書き換えない。

表は旧版で実際に各ジョブが開始した時刻を ms で示す。太字の組では 100 ms 以上 200 ms 未満に 2 件が開始した。修正版の開始時刻は全条件で 0、100、200 ms だった。

| 登録時刻 | Oracles 0.0.7 とその Vitest 時計 | Tenkei core とその Wasm 時計 | 違反を再現した組 |
| --- | --- | --- | --- |
| 0, 99, 100 | **0, 100, 101** | **0, 100, 100** | 両者 |
| 0, 99, 101 | 0, 100, 200 | 0, 100, 200 | なし |
| 0, 100, 100 | 0, 101, 201 | **0, 100, 100** | Tenkei |
| 0, 100, 101 | **0, 101, 101** | 0, 100, 200 | Oracles |

分母は境界に合わせて選んだ 4 履歴。旧版での再現はそれぞれ 2/4、修正版での誤検出はそれぞれ 0/4。両者が通過した 2 行目では実際に上限を守った。開始が遅いことは検査していない。独立したバグ 4 件の検出率や、未知の不具合を発見できる確率は推定できない。

## 時計を入れ替える

旧版は時間枠の終端で待ち時間が 0 ms になると、タイマーで処理を再開する。[時計だけの検査](history-equal-clock.test.mjs)では、100 ms のタイマー内から続けて 2 回、待ち時間 0 ms のタイマーを登録した。Oracles と Tenkei の Vitest アダプターは 100、101、102 ms に実行した。Tenkei の `tenkei/oracles/core` は 3 回とも 100 ms に実行した。

そこで、両ランナーに両方の時計を組み合わせた。いずれもジョブの登録時刻と順序は表の左列に一致した。開始時刻は使った時計の列に一致した。違反が生じたときは両ランナーとも 3 件目で検出した。[Tenkei core に Vitest アダプターの時計を組み合わせた追加検査](history-equal-vitest.json)も 4 履歴 × 2 版で各 1 回実行した。全 8 回で Oracles の時計を使ったときと開始時刻、判定が一致した。実際の OS のタイマーがどちらの順序を取るかは調べていない。

## 再実行

[共通の準備](README.md)で Tenkei をビルドし、比較用の依存関係をインストールする。リポジトリ直下で次を実行する。

```sh
npm ci --prefix benchmarks/oracles/history-cases/equal --ignore-scripts
(cd benchmarks/oracles && MEASURE_PACKAGE=1 node_modules/.bin/vitest run history-equal-clock.test.mjs)
node benchmarks/oracles/history-equal.mjs target/history-equal.json
node benchmarks/oracles/history-equal.mjs --vitest target/history-equal-vitest.json
```

[実行スクリプト](history-equal.mjs)の出力先を省略すると、[記録済みの実測値](history-equal.json)を更新する。判定だけを確認するには `node benchmarks/oracles/history-equal.mjs --quick` を使う。交差試験を各 1 回、計 32 回実行し、記録は更新しない。親ディレクトリの別名 `queuefixed` が今回は旧版 9.3.5、追加の依存が修正版 10.0.0 である。

各条件は seed 42、path 0、固定履歴 1 件、縮小なし。仮想時計の開始時刻は 1000 ms、進める時間は 400 ms、タイマーの上限は 20 回。各回で入力、3 件の登録と開始順、開始時刻、完了件数、判定時の観測、最初の違反位置、Vitest の終了結果、違反時の再生パスを照合する。JSON の `index` は 0 始まり。

## 実行時間

Node.js 24.24.0、Vitest 4.1.12、fast-check 4.10.2、Tenkei のローカルビルド（基準コミット `cfff658`）を使用した。交差試験は 4 履歴 × 2 版 × 2 ランナー × 2 時計 × 5 回の計 160 実行。毎回別の Vitest プロセスを起動し、反復ごとに 4 組の実行順を反転した。各行は 40 回の中央値と範囲を示す。

| ランナー | 時計 | 起動込み wallMs | Vitest 報告 testMs |
| --- | --- | ---: | ---: |
| Oracles | Oracles | 831（518〜1939） | 14.33（8.97〜159.83） |
| Oracles | Tenkei core | 839.5（589〜2403） | 16.51（8.92〜101.03） |
| Tenkei core | Oracles | 887（604〜2555） | 28.70（14.35〜132.16） |
| Tenkei core | Tenkei core | 796.5（567〜2182） | 21.76（12.28〜158.89） |

単位は実時間の ms。測定の準備時に 10 コアのホストで 1 分間の平均負荷は 12.35 だった。各組でテスト本体よりもプロセス起動や依存の読み込みなどに多くの時間を費やした。測定値のばらつきが大きく、速度の優劣は判断できない。
