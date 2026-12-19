# fast-check の反例を Tenkei で再生する

TanStack Oracles の失敗ログから `ORACLE_SEED`、`ORACLE_PATH`、`ORACLE_PROPERTY`、`ORACLE_UNIT` を引き継ぐ。
元のプロジェクトと同じ fast-check の版、生成器、乱数設定を使う。Tenkei 本体は fast-check を読み込まない。

```ts
import fc from "fast-check";
import { fastCheckReplay } from "tenkei/oracles";

const orders = fc.array(fc.integer({ min: 0, max: 50 }), { maxLength: 8 });
const histories = {
  runs: 100,
  arbitrary: fastCheckReplay(params => fc.sample(orders, params)),
};
```

この `histories` を再生用の `oracleProperty` に渡す。
対象は単一の生成器を使う `random seed: generated`。通常の探索、構築履歴、固定履歴は対象外で、指定するとエラーになる。
元の生成器を変えると同じパスでも異なる値になる可能性がある。縮小候補が存在しない場合は再生を失敗として扱う。

リポジトリのルートで次の手順を実行する。

```sh
npm ci
npm ci --prefix benchmarks/oracles
./scripts/build-wasm.sh target/tenkei-wasm
node --test benchmarks/oracles/replay.test.ts examples/oracles/history.test.ts
```

[再生テスト](replay.test.ts) は注文合計が 85 未満という仮説を fast-check 4.10.2 で検査する。
TanStack Oracles 0.0.7 でも同じ生成器と仮説で、シード 1 から 2 回縮小してパス `1:1:3` と反例 `[35, 50]` を得た。
テストは fast-check で再生成したパスを Tenkei に渡し、ドライバーがその反例だけを受け取り、法則違反を報告したことを確認する。

## 縮小前の入力を再生する

`random seed: generated` の縮小パスを受け取ったら、`--root` で最初の番号が示す入力だけを再生できる。たとえば `0:0` なら `0`、`1:1:3` なら `1` を 1 回実行する。

```sh
ORACLE_SEED=19 ORACLE_PATH=0:0 ORACLE_PROPERTY=concurrency.old \
  ORACLE_UNIT='random seed: generated' \
  tenkei oracle-replay --root queue.test.mjs
```

`queue.test.mjs` は対象アプリの Node テストに置き換える。Vitest や TanStack Oracles では `ORACLE_PATH=0` のように先頭の番号だけを渡す。生成器や依存の版が変わると元の入力を復元できない場合がある。CLI はパスの構文を検査するが、子候補の存在は確かめない。

`--root` と `--siblings`、`--expect-case` は併用できない。環境変数 `TENKEI_REPLAY_SIBLINGS` と `TENKEI_EXPECT_CASE` も外す。縮小後の入力も調べるには、隔離した環境で `--root` を外してもう一度実行する。

## 後続候補の探索

既定では指定した 1 入力だけを実行する。修正後に近い入力も検査するには、再生行に `--siblings N` を追加する。N は追加でドライバーを呼ぶ回数の上限を表す正の整数。たとえば次の設定ではパス `3:1:3` が成功し、次の候補があれば `3:1:4` まで試す。

```sh
ORACLE_SEED=1 ORACLE_PATH=3:1:3 ORACLE_PROPERTY=old.filter \
  ORACLE_UNIT='random seed: generated' \
  tenkei oracle-replay --siblings 1 filter.test.js
```

Vitest では同じ再生条件に `TENKEI_REPLAY_SIBLINGS=1` を追加する。対象は `fastCheckCampaign` の通常生成で、少なくとも 1 段縮小したパスに限る。同じ親の候補を順に試し、最初の違反で止まる。失敗ログに出たパスを単独で再生するときは追加探索の指定を外す。再生記録の `path` は開始位置、`numRuns` は最初の入力を含む実行回数を示す。

CLI は上限まで成功すると、候補がまだある場合に `Next candidate: ORACLE_PATH=3:1:5` のように次のパスを表示する。シード、法則 ID、履歴名、生成器とその版を維持し、パスだけを置き換えると未実行の候補から再開できる。追加上限は実行ごとに指定する。たとえば合計 5 件を 2 件と 3 件に分けるには、初回は `--siblings 1`、再開時は `--siblings 2` を使う。

`TENKEI_ORACLE_EVENTS` に出力する `replay` イベントでは `nextPath` が同じ情報を持つ。次の 1 件を生成して存在を確かめるため、生成器には副作用を持たせない。確認だけではドライバーを実行しない。単独再生、違反による停止、候補の終端では次のパスを出力しない。パスは入出力やアプリの状態を保存しない。

追加候補ごとにドライバーの副作用も繰り返す。書き込み先はテスト用に隔離する。保存入力との照合、保存した回帰ケースの直接実行、キャリブレーションとの併用はできない。[比較結果](README.md#後続の縮小候補を探索する)では追記回数も計測した。

## 保存した入力と照合する

生成器の変更後も同じ入力を選んでいるか確認するには、失敗時の再生行に `--expect-case` を追加する。`case_file` は `verify-laws` が出力した JSON のパス。シード、パス、法則 ID、履歴名は元の失敗ログから引き継ぐ。

```sh
ORACLE_SEED=42 ORACLE_PATH=1:1:0:2:1:1 ORACLE_PROPERTY=old.months \
  ORACLE_UNIT='random seed: generated' \
  tenkei oracle-replay --expect-case "$case_file" months.test.js
```

同じプロジェクトのルートから実行する。Tenkei は保存したファイル名と法則 ID を確認し、再生成した履歴と JSON の `reduced` をドライバーの実行前に比較する。違えば `OracleModelError` で失敗する。テストファイルの読み込みと履歴の生成は行う。比較は JSON で表現できる保存入力が対象で、外部 I/O や失敗理由の一致は検査しない。

Vitest では再生用の環境変数に `TENKEI_EXPECT_CASE` を追加して対象のテストを実行する。生成器を経由せず保存入力を使う場合、Node.js 標準ランナーのプロジェクトでは `tenkei replay-case "$case_file"` を使える。[生成器を変更した実測例](README.md#生成器を変更した後の再生)も参照。

## 環境変数の接頭辞

`tenkei oracle-replay` は `_PROPERTY`、`_SEED`、`_PATH` がそろう接頭辞を自動で選ぶ。複数あれば `--env-prefix` でプロジェクトの `configureOracles({ envPrefix: "SHOP" })` に合わせる。

```sh
SHOP_PROPERTY=stock.unknown SHOP_SEED=42 SHOP_PATH=0 SHOP_UNIT='random seed: generated' \
  tenkei oracle-replay --env-prefix SHOP shop.test.js
```

設定が一致しなければドライバーを呼ぶ前に失敗する。[比較結果](README.md#接頭辞を選んで実プロジェクトの失敗を再生する)に同じ ID とシード、パスで接頭辞だけが違う例を示す。

## 再生ファイルの確認

Tenkei の `oracle-replay` には既存のテストファイルを指定する。ディレクトリと存在しないパスは実行前に拒否する。対象の法則が動かなければ `Replay never ran` と ID、ファイル、シード、パスを表示する。[同名ファイルでの比較](README.md#再生対象の選択)に実行先と終了コードを記録した。

## 同じ生成器で探索から再生まで実行する

通常の探索には次のように `fastCheckCampaign` を使う。Vitest から法則と非同期制御だけを使う場合は `tenkei/oracles/core` を読み込める。Quint、I/O 記録、Rust の検証も使う場合は従来の `tenkei/oracles` を選ぶ。

```ts
import fc from "fast-check";
import { fastCheckCampaign } from "tenkei/oracles/core";

const jobs = fc.array(fc.integer({ min: 0, max: 4 }), { minLength: 1, maxLength: 8 });
const histories = {
  runs: 32,
  fixedSeeds: [7],
  arbitrary: fastCheckCampaign(params => fc.sample(jobs, params)),
};
```

この `histories` を `oracleProperty` に渡す。各シードで指定件数をまとめて生成する。
違反が起きると候補のパスを元の生成器に渡し、法則、観測点、違反内容が同じ候補を採用する。
通常生成の縮小時には同じ親の候補を最大 8 件ずつ取得する。コールバックは `fc.sample` の結果をそのまま返す。要求数未満の応答は最後の候補として扱う。[Day.js と qs の相互再生](README.md#生成した反例の相互再生)では 2〜5 段の縮小パスが一致した。大きな履歴の探索では生成コストとメモリ使用量に注意する。
構築履歴を使う場合は同じ生成器を第 2 引数にも渡す。次の例では 4 を追加しても生成器の長さ制限を守る。

```ts
const withNested = {
  ...histories,
  arbitrary: fastCheckCampaign(params => fc.sample(jobs, params), jobs),
  constructed: [{ name: "nested", enters: [], build: (h: number[]) => [...h.slice(0, 7), 4] }],
};
```

`fastCheckCampaign` で `states` を宣言するときは、各状態を少なくとも 1 つの構築履歴の `enters` に含める。計測だけが目的の状態は `measured` に置き、構築履歴の `enters` から外す。
構築履歴は宣言順に検査し、その後に通常の生成列を検査する。構築後の値を直接縮小するため、生成器がその値を単独で縮小できる必要がある。
構築関数と宣言順も再生時に維持する。第 2 引数に生成器を渡すと、固定履歴も登録時に宣言順に検査する。生成器が縮小できない固定履歴は構築関数を呼ぶ前に拒否する。サンプリング関数だけを渡した場合は固定履歴の範囲を検査しない。
両者とも登録時に最初の固定シード（未指定時は 0）に構築の宣言位置を足し、各構築関数を 1 件ずつ試す。実行時にも構築した値を検査する。
fast-check の事前条件によるスキップや独自の乱数設定の互換性は未検証。

[実行例](campaign.test.mjs)では `p-queue` のジョブを生成し、先行ジョブが処理中のときに後続ジョブが動くかを確認する。
修正前の失敗を単独で再生するには、ビルドと依存取得の後に以下を実行する。想定どおり違反を検出すると Vitest は終了コード 1 を返す。

```sh
cd benchmarks/oracles
ENGINE=tenkei ORACLE_SEED=42 ORACLE_PROPERTY=concurrency.old \
  ORACLE_UNIT='random seed: generated' ORACLE_PATH=10:0 \
  node_modules/.bin/vitest run campaign.test.mjs
```

## 構築履歴が宣言した状態に到達しない場合

[比較例](reach.test.mjs)では `insert` が `nonempty` に到達すると宣言している。空配列を返すと、長さを保存する法則が成功しても状態の宣言を満たさない。
Tenkei は登録した法則の ID、到達しなかった状態と再生コマンドを `OracleModelError` で報告する。
`node benchmarks/oracles/reach-run.mjs` は両者の失敗ログから再生引数を取得し、単位 `random seed: insert` でそれぞれ再生する。通常実行では 1 件を追加する対照が成功することも確かめる。

| 到達しなかった履歴 | 再生シード | パス |
| --- | ---: | --- |
| 通常の構築 | 42 | `0` |
| 固定シード 7 の後に通常シードから追加抽出 | 42 | `1` |
| 固定シードからの構築 | 7 | `0` |

両者とも 3 件すべてを再生した。TanStack は追加抽出の失敗を固定シードと通常シードの両単位で報告した。再生引数が一致するため同じ失敗として数えた。Tenkei は法則ごとに最初の失敗で停止する。

## POSIX シェルでの履歴名

[再生引数のテスト](quoting-run.mjs)は空白、アポストロフィ、文字列 `$PRICE` を含む 3 種類の構築履歴を使う。
修正前の Tenkei は履歴名を JSON の二重引用符で囲み、`PRICE=42` の環境で `cost $PRICE` が `cost 42` に変わった。
法則 ID、単位名、校正名にシェル用の引用処理を適用した。テストでは既知の入力から出力した変数代入部分だけを `/bin/sh` に渡し、元の値と一致した環境変数を使って Vitest で再生する。
両ランナーとも各履歴の違反を 1 件だけ再生した。パッケージマネージャーによるコマンド実行と Windows の引用規則は対象外である。
