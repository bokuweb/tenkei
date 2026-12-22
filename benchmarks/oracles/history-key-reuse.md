# 同じキーを使う 3 履歴での古い書き込み

TanStack Oracles 0.0.7 と Tenkei の単独検出はどちらも 0 件だった。
両者とも最終値だけでは 4 再現例中 2 例を見逃し、キーごとの書き込み元と値を順番に照合すると 4 例とも検出した。
原因は 2 件。p-queue の 3 例は同じキャンセル処理の不具合に由来する。

| 旧版での実バグの再現例 | 最終値で検出したランナー | 書き込み列で検出したランナー |
| --- | --- | --- |
| quick_cache で無効化後に古い値が復活 | 双方 | 双方 |
| p-queue で最後に古い値が残る | 双方 | 双方 |
| p-queue で古い値を書いた直後に正しい値に戻る | なし | 双方 |
| p-queue で同じ値を古い処理が書き直す | なし | 双方 |

修正後の各 7 条件と旧版の正常対照 3 条件で、各ランナー、各判定とも誤検出は 0/10。
[保存結果](history-key-reuse.json)は、選んだ既知の再現手順での測定である。

## Rust の実例

[quick_cache #143](https://github.com/arthurprs/quick-cache/pull/143) の
[修正直前](https://github.com/arthurprs/quick-cache/commit/9b96c116e7c3bc47a202997cb97c53ff45e49e86) と
[修正直後](https://github.com/arthurprs/quick-cache/commit/e7209f1031b0d43b542d07a3d92f2dfd4590a524) を Cargo.lock に固定した。
[同じ Rust プログラム](cache-invalidation/main.rs) が 3 履歴の間、同じキャッシュを保持する。

1. A がキー 1 の読み込みガードを取得する。
2. B が同じキーを非同期に読み、Pending になる。
3. C が容量 64 に対して重さ 1000 の値を入れる。キーの無効化後、A が古い値 7 を保存しようとする。

修正前はキャッシュにも B にも 7 が返った。修正後はガードが書き込みを拒否し、キーは空のまま B が再取得用のガードを得た。
通常の重さ 2 では両版とも 2 を保持した。B の結果は Rust テストと比較スクリプトで別途検査する。
Vitest の検出数は最終値または書き込み列の判定に基づく。

別に [quick_cache 0.6.24 のアプリ例](key-cache/main.rs) で、B と C が 1、2 と更新した後に A を完了させた。
無条件に insert する例だけが 0 に戻った。ガード経由、破棄、別キーへの保存では 2 を保持した。
無条件の更新は呼び出し側に入れた人工例であり、実バグの集計から除いた。

## p-queue と監査の範囲

[開始時キャンセル](history-isolation.md)の 9.3.0 と 9.3.5 を使った。
A を起動中にキャンセルし、B の書き込み後に C が A を解放する。
旧版では A の成功ハンドラーが動き、書き込み元の順序が B → C → A または B → A → C になる。
最終値が同じでも古い世代からの更新を禁止する契約で検査した。
既存値があるときの更新を抑止する場合と、起動直後に外からキャンセルする場合を正常対照にした。

[Rust の audit](../../src/verification/isolation.rs) と Wasm の auditIsolation は、履歴番号を世代として扱う。
`write` と `invalidate` の対象キーごとに確定済みの最大世代を記憶する。
例えば次の入力で、添字 6 の書き込みを staleWrite と判定する。

```json
[
  {"start":0},{"end":0},{"start":1},{"end":1},{"start":2},
  {"invalidate":{"owner":2,"key":"1"}},
  {"write":{"owner":0,"key":"1"}},{"end":2}
]
```

キャンセルされた履歴の更新には afterCancel も返す。未確定の試行は記録しない。
ドライバーが記録したイベントを両者に共通の監査に渡すため、この検出は Tenkei 単独の成績に含めない。
履歴番号と更新の優先順位が異なるアプリには、このまま適用できない。

## 再実行

```sh
cargo test --locked --lib verification::isolation
cargo test --locked --test key_cache -- --ignored
npm ci --ignore-scripts
npm run oracle:typecheck
npm ci --prefix benchmarks/oracles --ignore-scripts
CI=true node benchmarks/oracles/history-key-reuse.mjs --check
```

[比較コード](history-key-reuse.mjs)は OSS 7 条件 × 2 版とアプリ 4 条件を、2 判定 × 2 ランナーで実行する。
計 72 プロセス、216 履歴。各プロセスの上限は 30 秒で、固定列を各 1 回実行し、生成と縮小は行わない。
[ドライバー](history-cases/key-reuse.test.mjs)は各履歴で同じ完了合図を待つ。Rust では標準入出力、JS では Promise を使う。
実測した行、イベント、判定時に見えた値の一致を両者間で検査し、判定方法を変えても書き込み順が変わらないことを確認する。
Rust の単体テストでは 3 世代の完了順を全 6 通り検査する。実 OSS の実行順は表の条件に限定した。
