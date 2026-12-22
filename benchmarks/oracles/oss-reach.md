# 未到達だった変異に公開メソッドから到達する

[最初の比較](oss-mutations.md)で未到達だった 153 件に対し、18 本の履歴で 151 件に到達した。
TanStack Oracles 0.0.7 と Tenkei はともに 143 件を検出した。片方だけが検出した例はなかった。
[履歴](oss-reach-histories.mjs)は変異箇所を見てから選んだ。最初の 561 件の得点は変更していない。
これは配布コードへの故障注入で、実際の不具合の発見数は示さない。

| 対象 | 初回未到達 | 履歴数 | 今回到達 | 両方検出 | 到達して両方未検出 | なお未到達 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| yocto-queue 1.2.2 | 0 | 0 | 0 | 0 | 0 | 0 |
| p-queue 9.3.5 | 7 | 2 | 7 | 4 | 3 | 0 |
| eventemitter3 5.0.4 | 69 | 5 | 67 | 63 | 4 | 2 |
| qs 6.13.1 | 77 | 11 | 77 | 76 | 1 | 0 |
| 合計 | 153 | 18 | 151 | 143 | 8 | 2 |

## 動作の差が出る入力

eventemitter3 の `once` だけを登録して 2 回通知すると、M67 では 2 回目もコールバックが走る。
`payloads` では 1 人と 2 人のリスナーに引数の個数を変えて通知する。この履歴で検出した 30 件のうち 20 件は通知履歴だけが変わった。

qs の `filtered-dates` は日付 2 件のうち先頭だけを指定する。M80 と M82 ではクエリ文字列が一致しても、除外した日付までシリアライザーが受け取る。
`cycle` は循環参照の RangeError、`unknown-format` は不明な書式の TypeError を期待する。この 2 本では例外が消えても検出になる。

## 両方が見逃した 10 件

| 対象 | 変異番号 | 今回の観測範囲 |
| --- | --- | --- |
| p-queue | 31 | 取り出し済みの要素の検索で false と undefined は共に不一致になる。 |
| p-queue | 54, 55 | 内部配列を詰める条件や処理が変わっても、残数と実行順は同じだった。 |
| eventemitter3 | 29, 34 | イベント名は自身のプロパティで、Node.js ではシンボルの列挙も使える。条件を true に固定しても差が出ない。 |
| eventemitter3 | 68, 102 | 単独の once の解除条件、複数通知の引数配列の再作成は今回の通知に影響しなかった。 |
| eventemitter3 | 33, 39 | 未到達。Node.js ではイベント名の接頭辞を除く分岐と、シンボル列挙機能がない場合の戻り値を通らない。 |
| qs | 273 | フィルター未指定時に配列用の分岐を通っても、キーを再取得するため結果は同じだった。 |

## 再実行と集計

[初回と同じ準備](oss-mutations.md#再実行)の後、リポジトリのルートで実行する。

```sh
node benchmarks/oracles/oss-mutations.mjs --check
node benchmarks/oracles/oss-reach.mjs --check
```

[比較コード](oss-reach.mjs)は原版と変異を無効にした版を独立に書いた期待値と照合する。
[実測結果](oss-reach.json)の `reached` は変異無効時に Oracles が通過を記録した番号、`oracles` と `tenkei` は各履歴で検出した番号。
表ではファイル内で番号の重複を除く。`exceptions` は期待した例外も含む。`--check` は計時欄を除いて結果を照合する。
省略すると JSON を出力する。

各履歴でそのファイルの初回未到達分をすべて実行した。各方式で 1 周 1,206 組、1 組の上限は 500 ms。
Node.js v24.24.0、macOS arm64、TypeScript 5.9.3 で先行側を交替して 5 回測定し、全回の観測値が一致した。
同じ回の合計時間の中央値は Oracles が 1,440.37 ms（1,359.99〜1,630.80 ms）、Tenkei が 1,103.80 ms（1,080.07〜1,320.55 ms）だった。
計時範囲は[初回](oss-mutations.md#実行時間)と同じ。各組で VM を作り直す費用を含む。CLI 全体の速さは判断できない。
別実行の Node.js CPU プロファイルでは、`execute` 配下の 9,593 サンプル中 3,448 が `createContext`、3,203 が `runInContext` に集中した。

## 旧環境の分岐を切り分ける

[別の実験](oss-legacy.mjs)では `tick` の登録後に `eventNames()` が `["tick"]` を返すか調べた。
通常の Node.js では M33 と M39 のどちらも未到達だった。新しい VM の内部だけで
`Object.create` と `Object.getOwnPropertySymbols` を削除して同じ操作をすると、
接頭辞を取り除く処理と最後の戻り値に到達し、両者とも 2 件を検出した。
実ブラウザーでの検証は行っていない。上表の集計は通常の Node.js に限定した。

## 再生する組を選ぶ

Rust の `MutationCoverage::replay_plan` は同じソースの変異番号と検出したランナーの集合を組にして、
各組を一度ずつ再生する。履歴に含まれない変異は未到達、空の検出集合は到達したが見逃した変異を表す。
未選択の組が最も多い履歴から選ぶ。同数なら履歴 ID 順とする。履歴数が最小になる保証はない。

```ts
import { loadTenkei, planMutationReplays } from "tenkei";

const plan = planMutationReplays(await loadTenkei(), {
  targets: [1, 2],
  histories: [
    { id: "first", outcomes: [{ site: 1, detectedBy: [] }] },
    { id: "second", outcomes: [{ site: 1, detectedBy: ["tenkei"] }] },
  ],
});
```

この例では変異 1 の見逃しと片側の検出を再現するために両履歴を残す。変異 2 は `unreached` に残る。

```sh
node benchmarks/oracles/oss-legacy.mjs
node benchmarks/oracles/oss-plan.mjs --check
```

[選択結果](oss-plan.json)では 18 本すべてに固有の観測があった。履歴ごとに変異を選ぶと、
1 周あたり 1,206 組から 179 組になった。151 件のうち 28 件は履歴によって検出と見逃しの両方があったため、2 回ずつ再生した。
[検査コード](oss-plan.mjs)は選んだ組を再実行し、変異番号と検出集合の全組が元の結果と一致することを確かめる。
同じ検出集合でも例外の種類や戻り値が違う場合がある。新しい差を探すときは全組を実行する。

選択後の 5 回の合計時間の中央値は Oracles 254.11 ms（210.37〜277.74 ms）、Tenkei 212.61 ms（161.72〜290.34 ms）。
全組と同じ計時範囲で、履歴の選択や事前準備の時間は含まない。全組の計測とは別に実行した。

### 選択処理の負荷

[合成履歴での計測](oss-plan-profile.mjs)は 1 履歴につき固有の変異を 1 件だけ割り当て、全履歴が必要な場合を調べる。
従来の試作は選択のたびに全履歴を走査した。現在は未選択の組の数で履歴を並べ、同じ組を持つ履歴だけ順位を更新する。
Node.js 24.24.0、macOS arm64、release Wasm で 1 回ウォームアップ後、先行側を交替して 5 回測った。
表は TypeScript と Wasm 間の JSON 変換を含む中央値。実際の変異の実行は含まない。

| 履歴数 | 全走査 (ms) | 順位更新 (ms) |
| ---: | ---: | ---: |
| 18 | 0.139 | 0.141 |
| 1,000 | 12.776 | 4.189 |
| 5,000 | 312.599 | 23.881 |
| 10,000 | 1,228.422 | 24.862 |

`node benchmarks/oracles/oss-plan-profile.mjs` で現在のビルドを測れる。
複数のビルドを比較する場合は `tenkei.js` と `tenkei_bg.wasm` のある各ディレクトリを引数に渡す。
18 履歴での短縮は確認できず、変異が重なる履歴での改善幅は未測定。

## 検出の理由を残す

`planMutationReplays` の各 outcome に任意の `observations` を渡すと、
同じ変異を同じランナーが検出してもラベルの異なる履歴を別々に残す。
例えば `observations: { oracles: "effects", tenkei: "effects" }` は両者とも通知だけが変わったことを示す。
ラベルは呼び出し側が定義する。省略時は従来通り検出集合だけを比較する。

[詳細な選択結果](oss-plan-observations.json)では、1,206 組の全実行から、例外名、戻り値の変化、通知の変化を区別して 190 組を選び直した。
検出集合だけの 179 組より 11 組多い。例えば eventemitter3 M36 では `listeners` が TypeError になり、
`remove-all` では戻り値だけが変わった。選んだ組を再実行して全ラベルを照合した。
異なる値への変化でもラベルが同じなら統合される。全トレースを保持する設定ではない。

## 到達しても見逃した 8 件の再検査

[追加実験](oss-misses.mjs)は 8 件を初回の結果から照合する。両者の判定は一致した。

- eventemitter3 M29 と M34 は旧環境を模した VM に列挙可能な継承プロパティを追加すると、列挙結果や例外に差が出た。
- M68 はリスナー解除に渡す引数、M102 は複数リスナーへの引数配列の同一性に差が出た。
- p-queue M54 と M55 は 202 件登録して 102 件取り出し、VM 内で配列を詰めるタイミングを観測すると差が出た。
- p-queue M31 の検索条件では false と undefined はどちらも偽として扱われる。qs M273 は 6 種類のフィルター入力でも差が出なかった。

内部動作の差 4 件は公開 API の不具合として集計しない。最後の 2 件の等価性は証明していない。

```sh
node benchmarks/oracles/oss-plan.mjs --observations --check
node benchmarks/oracles/oss-misses.mjs
```

## 通知の順序と回数を区別する

[通知の差を含む再生結果](oss-plan-effects.json)では 1,206 組から 191 組を選んだ。
例外名や値・通知の変化だけを見ると 190 組だった。増えた 1 組は qs の M77。
`filtered-dates` は 1 回、`encoder` は 2 回の通知が失われる。どちらも TypeError を報告するため従来は区別できなかった。

Rust の `EffectDifference::between` と TypeScript の `mutationEffectDifference` は、
期待する通知列と実際の通知列から最初の相違位置、欠落数、余分な回数を返す。
位置は 0 始まりで、同一の通知が繰り返されても各回を数える。要素の置換は欠落と追加を 1 件ずつ数える。
差があるのに両方の件数が 0 なら順序だけが異なる。完全に一致すれば Rust は `None`、TypeScript は `null` を返す。

```ts
import { loadTenkei, mutationEffectDifference } from "tenkei";

const wasm = await loadTenkei();
const diff = mutationEffectDifference(wasm, ["open", "read", "close"], ["open", "close", "read"]);
// { first: 1, missing: 0, extra: 0 }
```

```sh
node benchmarks/oracles/oss-plan.mjs --effects --check
```

最初の相違位置と件数が同じ変化は統合され得る。変更後の通知列そのものを保存する場合は各履歴の全実行が必要になる。
