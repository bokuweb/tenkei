# 範囲読み取りと実時間順序

redb の修正前後で 2 件の不具合を再現した。[記録した履歴](history-range.json)では、
TanStack Oracles 0.0.7 と Tenkei は最終状態だけだと両方を見逃し、返却行を照合すると両方を検出した。
**同条件の単独検出は双方 0 件**。Rust 監査の利点は、期待行を個別に書かなくても、
記録した操作と時刻だけから説明できない履歴を見つけられる点にある。

| 観測対象 | TanStack Oracles | Tenkei |
| --- | ---: | ---: |
| 最終状態で検出した不具合 | 0/2 | 0/2 |
| 順序を含む返却行で検出した不具合 | 2/2 | 2/2 |
| 正常例の誤検出（各判定） | 0/16 | 0/16 |
| 追加の境界探索で差を報告した異常な範囲 | 20/20 | 20/20 |
| 境界探索での正常な範囲の誤検出 | 0/78 | 0/78 |

単独の 9 シナリオを修正前後で実行した。異常は修正前の reversed と peer。
追加の sweep は同じ範囲バグの探索で、reversed と重複する。別の不具合として加算しない。

## 1. 逆向きの範囲で余分な行が返る

redb 3.0.0 の[修正前](https://github.com/cberner/redb/commit/e54ec37e3a25025567fc1716d8029b758b284a6d)
と[修正後](https://github.com/cberner/redb/commit/28d63b91698894332efb555e4d2cf47260334363)を固定した。
[メモリ上の DB](redb-range/main.rs) に a、c、d、e、f、g の値を各 2,048 バイトで登録し、
先頭バイトを観測値とした。修正前の `g..a` は空のはずが `[["g",7]]` を返した。
同じキーで各 1 バイトにした single は両版とも空。順方向、同一境界、挿入と重なる読み取り、
挿入後の読み取りも両版で期待どおりだった。

sweep は未登録の b も含む a から g の 7 × 7 組を順に読む。
修正前は逆向き 21 組のうち `c..b` を除く 20 組で余分な行が出た。修正後は 0/49。
初期状態は共有し、各組で新しい読み取り取引を開く。各ランナーが全 49 組の差分を記録し、
最初の差分を Vitest に返す。1 回のテストで 20 件の差が出た。

## 2. コミット完了後も別ハンドルから挿入が見えない

redb 4.2.0 の[修正前](https://github.com/cberner/redb/commit/fedacc378bff29a62e2b04c8946e1cd74ec35dc9)
と[修正後](https://github.com/cberner/redb/commit/f3ce110893bcde70b2df2555fd79fbb5943f6ec3)を固定した。
[一時ファイル](redb-peer/main.rs)を同一プロセス内の 2 ハンドルで開き、experimental-multiprocess を使った。
時計は呼び出しと完了の順に進めた共通カウンタ。終了時は両ハンドルを閉じて再度開き、全条件で b=2 を確認した。

| シナリオ | 挿入区間 | 読み取り区間 | 修正前の a..c | 修正後の a..c |
| --- | --- | --- | --- | --- |
| peer（別ハンドル） | [1,2] | [3,4] | a | a,b |
| local（同じハンドル） | [1,2] | [3,4] | a,b | a,b |
| concurrent（先に読み取り開始） | [2,3] | [1,4] | a | a |

修正前の peer から時刻だけを外すと、監査は scan → write を返す。
時刻を入れると書き込み完了が読み取り開始より早いため、この順序は成立しない。
concurrent は先に開いたスナップショットを使える。別プロセス間や障害復旧の挙動は未検証。

## Rust と Wasm の入力

[直列化可能性監査](history-serial.md)の取引に `interval` と `ranges` を追加した。
次の例は時刻ありで直列化不能になる。

```json
{"initial":{"a":1,"b":null},"transactions":[
  {"id":"write","interval":{"start":1,"end":2},"reads":{},"writes":{"b":2}},
  {"id":"scan","interval":{"start":3,"end":4},"reads":{},"writes":{},
   "ranges":[{"start":"a","end":"c","rows":[["a",1]]}]}
],"final":{"a":1,"b":2}}
```

- 全取引に同じ単調時計の区間を付けるか、全件で省略する。終了と開始が同じ時刻なら両順序を許す。
- UTF-8 順の半開区間 `[start,end)` にある全行を昇順で記録する。範囲内の全キーを初期・最終状態に含める。
  空の結果は `rows: []`。境界が等しい場合と逆向きの場合は空として扱う。部分取得や独自の照合順序には対応しない。
- 既存 JSON はそのまま使える。Rust で `Transaction::Commit` を直接組み立てる場合は
  `interval: None` と `ranges: vec![]` を追加する。

## 再実行

```sh
npm ci --ignore-scripts
npm ci --prefix benchmarks/oracles --ignore-scripts
npm run oracle:typecheck
cargo test --locked --lib verification::serial
cargo test --locked --test serial_order
cargo test --locked --test redb_range -- --ignored
CI=true node benchmarks/oracles/history-range.mjs --check
```

[時刻のテスト](../../tests/serial_order.rs)は 3 時点で作れる 6 区間を 3 取引に割り当て、
読み取りが更新前、途中、更新後の 3 通りを照合する。6³ × 3 = 648 通りは OSS の件数から除外した。

[比較コード](history-range.mjs)は各エンジンで新しい Vitest プロセスを使う。
[共通の期待値](range-cases.mjs)と [テスト](history-cases/range.test.mjs)を使い、
seed 42、path 0、固定入力 1 回、DB の完了待ち上限 5 秒で比較する。実行順を入れ替え、
4 実行の DB 履歴が一致することを確認する。各エンジンの differs による照合とテストの成否を分けて記録する。
Wasm の監査は別に実行し、片側だけの判定に使わない。自動生成や縮小での発見率は測っていない。

## 実行時間

macOS arm64、Node 24.24.0 でビルド完了後に比較のみを連続 3 周実行した。
1 周は各ランナー 10 シナリオ × 2 版 × 2 判定、計 40 プロセス。
Vitest 起動、DB 作成と終了、判定、レポート出力を含む壁時計時間の合計を示す。
別途実行する Wasm 監査やコンパイルは含めない。

| ランナー | 1 周目 | 2 周目 | 3 周目 | 中央値 |
| --- | ---: | ---: | ---: | ---: |
| TanStack Oracles 0.0.7 | 10.804 秒 | 10.811 秒 | 10.629 秒 | 10.804 秒 |
| Tenkei | 11.813 秒 | 11.772 秒 | 11.717 秒 | 11.772 秒 |

3 周とも記録と一致した。この条件では Tenkei の合計時間が長かった。
プロセス起動を含むため、判定処理単体の差は分からない。
