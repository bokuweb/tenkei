# 削除と再作成をまたぐ更新

[実測結果](history-db-version.json)では、同じ入力、待機、判定、予算で片側だけが検出した実バグは 0 件だった。
Fjall の競合検出漏れ 1 件を 3 通りで再現した。TanStack Oracles 0.0.7 と Tenkei はともに最終値では 2/3 例、更新の試行結果も含めると 3/3 例を検出した。
修正版の 4 条件と修正前の通常の get は両判定で誤検出 0/5。SQLite のアプリ例は別集計とした。

## Fjall の競合と再試行

[Fjall #346](https://github.com/fjall-rs/fjall/pull/346) の
[修正前](https://github.com/fjall-rs/fjall/commit/f133f08f639380da4eb2c7013feaf1012e508520) と
[修正後](https://github.com/fjall-rs/fjall/commit/75afff379c8466541d112f59a18d0e091f9652c3) はともに 3.1.13 のため、Git のコミットを固定した。

[ドライバー](fjall-version/main.rs)は楽観的トランザクションで item の長さを読み、別キー result に書く準備をする。
そのトランザクションを開いたまま、別の処理で item を削除してから作り直す。
元の処理がコミットを試み、競合したときだけ新しいトランザクションで読み直して 1 回再試行する。
missing では最初からキーがなく、削除を省いて作成だけを行う。

| ケース | 読み取り時 → 再作成後の長さ | 修正前の保存値 | 修正前の試行 | 修正後の試行 |
| --- | --- | --- | --- | --- |
| size_of | 3 → 5 | 3 | [1] | [0, 1] |
| 同じ長さの別データ | 3 → 3 | 3 | [1] | [0, 1] |
| missing | なし → 5 | null | [1] | [0, 1] |
| get による正常対照 | 3 → 5 | 5 | [0, 1] | [0, 1] |

0 は競合、1 は成功。修正後はすべて最新の長さが保存された。
長さが同じときも item への書き込みと競合するのが、ここで検査した Fjall の契約である。
[Rust 単独のテスト](../../tests/fjall_version.rs)でも更新の試行結果を検査する。

## SQLite で履歴の開始順と DB の版を比較する

[rusqlite 0.43.0 のアプリ](version-db/main.rs)は毎回新規のインメモリ DB を使う。
値 10 を版 [1,1] で作成し、論理削除で [1,2]、値 20 で再作成して [2,1] にする。
最後に、最初の値を使って計算した 11 の書き込みを試す。試行欄は UPDATE ごとの更新行数を示す。

| ケース | 試行 | 最終値 | 履歴番号による監査 | DB 版による監査 |
| --- | --- | ---: | --- | --- |
| 世代と版番号で条件更新 | [0] | 20 | 正常 | 正常 |
| 最初の処理が再読込して再試行 | [0, 1] | 21 | 誤検出 | 正常 |
| 版番号だけで更新 | [1] | 11 | 検出 | 検出 |
| 後発の処理が古い値を引き継いで版番号だけで更新 | [1] | 11 | 見逃し | 検出 |

下 2 行はアプリに入れた故障で、SQLite 自体の不具合には数えない。両ランナーとも 2/2 例を検出した。
[Rust のテスト](../../tests/version_db.rs)は実際の SQL 更新結果を検査する。

## Rust と Wasm の監査 API

[isolation::audit](../../src/verification/isolation.rs) と auditIsolation は、確定した変更をコミット順に受け取る。
同じキーには履歴番号を使う write と、DB 版を使う commit のどちらか一方を使う。
以下は古い処理が再作成後の最新版を読み直し、値を更新した場合に相当する。

```json
[
  {"start":0},
  {"commit":{"owner":0,"key":"item","base":null,"version":[1,1],"deleted":false}},
  {"end":0},{"start":1},
  {"commit":{"owner":1,"key":"item","base":[1,1],"version":[1,2],"deleted":true}},
  {"end":1},{"start":2},
  {"commit":{"owner":2,"key":"item","base":[1,2],"version":[2,1],"deleted":false}},
  {"commit":{"owner":0,"key":"item","base":[2,1],"version":[2,2],"deleted":false}},
  {"end":2}
]
```

最後の base だけを [1,1] に戻すと、添字 8 に staleWrite が出る。失敗して更新がなかった試行は commit に含めない。
削除済みの版を保持し、再作成時に世代を増やす。初回作成だけ base に null を指定する。
JavaScript で安全な整数の範囲を超える版は、数値に変換する前に `[1,"9007199254740993"]` のような 10 進文字列で渡す。
別キーに依存する計算では、成功した試行が読んだ版を `"reads":[["item",[1,1]]]` の形で記録する。
読み取り時に一度も存在していなかったキーは版を null とする。確定時に版が異なると staleRead になる。
対象は依存先の版が確定まで変わらないことを要求する処理に限る。複数キーを一括更新するトランザクション全体の直列化可能性は保証しない。

[比較ドライバー](history-cases/db-version.test.mjs)では SQLite の版は SQL で取得する。
Fjall の世代は固定した変更順と成功した試行から付けた論理ラベルで、DB 内部のシーケンス番号ではない。
追加監査は両者の記録に適用でき、ランナーの検出数から除外した。

## 再実行

```sh
cargo test --locked --lib verification::isolation
cargo test --locked --test version_db --test fjall_version -- --ignored
npm ci --ignore-scripts
npm run oracle:typecheck
npm ci --prefix benchmarks/oracles --ignore-scripts
CI=true node benchmarks/oracles/history-db-version.mjs --check
```

[比較コード](history-db-version.mjs)は Fjall 4 条件 × 2 版と SQLite 4 条件を、2 判定 × 2 ランナーで実行する。
計 48 プロセス、192 履歴。各プロセスの上限は 30 秒。乱数と縮小は使わない。
同じ実行ファイルに標準入力から次の履歴の開始を伝え、各履歴で 1 行ずつ結果を読む。
実測値、発行イベント、判定時の観測を照合し、判定方法を替えても同じ変更列であることを確認する。
