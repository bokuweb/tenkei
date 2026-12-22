# 履歴をまたぐ通知とキャンセル後の書き込み

同じ待機条件で Tenkei だけが検出した実バグは 0 件だった。
共有状態を照合すると Oracles 0.0.7 と Tenkei は既知の不具合をともに 2/2 件検出した。
次のジョブの戻り値だけを調べると、両者とも p-queue の不具合を見逃した。

| 対象と観測 | 旧版での Oracles / Tenkei | 修正版での Oracles / Tenkei |
| --- | --- | --- |
| Tokio の次の待機者が受け取る通知 | 2/2 履歴で双方検出 | 双方 0/2 |
| p-queue の次のジョブの戻り値 | 双方 0/1 | 双方 0/1 |
| 同じ実行手順で全書き込みを照合 | 双方 1/1 | 双方 0/1 |
| 正常対照 | 双方 0/4 | 双方 0/4 |
| 意図的な通知先の変更 | 双方 1/1 | 双方 1/1 |

最後の行は検査が働くことを確かめるための人工例で、実バグの集計から除いた。
[保存結果](history-isolation.json)の各行は、同じ Vitest プロセスで owner と successor を順に実行した結果。
1 条件ごとに新しいプロセスで、固定列 2 履歴を各 1 回判定する。乱数生成と縮小は使わない。
9 条件 × 2 版 × 2 ランナーで 36 プロセス、72 判定。各プロセスの上限は 30 秒。
入力、待機、実装、判定式は[共通のドライバー](history-cases/isolation.test.mjs)に置き、イベント列と判定時の観測が両者で一致することを確認した。
単独の successor では先行状態を再現できないため、再実行には下記の比較コマンドを使う。

## Tokio の通知が消える場合

[Tokio #7996](https://github.com/tokio-rs/tokio/pull/7996) を 1.50.0 と 1.51.0 で検証した。
[同じ Rust プロセス](tokio-notify/main.rs)で A を作り、一斉通知の後に個別通知を送る。
A を poll または enable して破棄したところで停止し、次の履歴から合図を受けて B を作る。
B の最初の poll は旧版で Pending、修正版で Ready になる。2 通りの再現を同じ不具合として数えた。
A をそのまま破棄する場合と、一斉通知前に poll する場合は両版とも B が Ready になる。
[Rust 単独のテスト](../../tests/tokio_notify.rs)でも同じ 4 通りを検査する。

## キャンセル後の書き込み

[p-queue の開始時キャンセル](history-async.md)を 9.3.0 と 9.3.5 で再生した。
A の起動中に abort し、B が開始してから A の処理を解放する。A の成功ハンドラーだけが 0 を書き込む。
B は A の完了通知、次のジョブ、キューの空き、setImmediate 1 回を待つ。
旧版では書き込みが [0, 1]、修正版では [1] になる。B の戻り値はどちらも 1 だった。
キューへの追加直後に外から abort する正常対照では、両版とも [1] になった。
A の通知が B の観測に混入した実例はなかった。通知先を意図的に B に変えると両者が違反を報告した。

[Rust の audit](../../src/verification/isolation.rs) と Wasm の auditIsolation は、0 からの連番で開始・終了する履歴を検査する。
キャンセル済みの履歴が effect を残すと afterCancel、通知の発生元と宛先が異なると crossHistory を返す。
A の終了後に A 宛ての通知が届いても違反にしない。対象はキャンセル後の書き込みと履歴間の転送を禁止したアプリに限る。
監査にはドライバーで記録したイベントを渡す。記録されない副作用は検出できない。
戻り値しか比較しない場合も追加監査は旧版のイベント 4 で afterCancel を報告した。両ランナーの記録に同じ監査を適用できる。

## 再実行

```sh
cargo test --locked --lib verification::isolation
cargo test --locked --test tokio_notify -- --ignored
npm ci --ignore-scripts
npm run oracle:typecheck
npm ci --prefix benchmarks/oracles --ignore-scripts
CI=true node benchmarks/oracles/history-isolation.mjs --check
```
