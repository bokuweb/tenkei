# 5 種類のアプリで Tenkei を試す

Node.js 24 以上を使い、[README](../README.md) の手順で Rust の Wasm ターゲットと wasm-bindgen を用意する。リポジトリのルートで実行する。

```sh
npm ci --ignore-scripts
./scripts/build-wasm.sh
node examples/apps/check.ts
```

[検証スクリプト](../examples/apps/check.ts) は各仕様から Quint で操作列と期待値を出力する。各アプリに操作を渡し、実測値を Wasm で比較する。同じ操作列を誤った接続方法でも再生し、最初の差分が想定したステップ、項目、値に一致することを確認する。注文と予約をそれぞれ 2 通り試すため、成功時には 7 件の結果が表示される。

| アプリ | 確認する動作 | 検出する不具合 |
| --- | --- | --- |
| [注文](../examples/apps/inventory.ts)・[仕様](../examples/apps/inventory.qnt) | 在庫 2 個を用意し、操作ごとに別のプロセスから同じ SQLite ファイルを開く。売り切れ後も既存の注文を識別する | 再送時に新しい注文 ID を採番し、在庫を二重に減らす |
| [注文の競合](../examples/apps/contention.qnt) | 3 プロセスで同じ SQLite ファイルの在庫 2 個を取り合い、全注文を再送しても成立は 2 件にとどまる | 注文ごとに別のデータベースを使い、3 件すべてを受け付ける |
| [予約](../examples/apps/booking.ts)・[仕様](../examples/apps/booking.qnt) | 同じ枠に対する非同期予約を 2 件開始し、承認が先に届いた人だけが予約できる。キャンセルできるのは予約者だけ | リクエストごとに予約枠を作り、両者の予約を受け付ける |
| [共同編集](../examples/apps/editor.ts)・[仕様](../examples/apps/editor.qnt) | 2 つのレプリカが文書タイトルを独立に変更する。論理時刻が同じ場合は編集者 ID の大きい変更を採用し、遅延や重複配信があっても同じタイトルに収束する | 受信した編集を新規のローカル編集として扱い、古い変更を優先する |
| [タスク](../examples/apps/tasks.ts)・[仕様](../examples/apps/tasks.qnt) | タスク名を楽観的に更新する。更新が却下されても後続の編集を残し、保留中の変更がなくなったら最後に確定した名前を表示する | 操作 ID を無視し、常に最後の編集に応答を適用する |
| [承認](../examples/apps/approval.ts)・[仕様](../examples/apps/approval.qnt) | 申請者に承認権限があっても自己承認を拒否する。状態遷移に成功した場合だけ履歴を追加する | 実行者を固定の管理者 ID に置き換え、自己承認を許す |

## 注文を個別に試す

[注文コマンド](../examples/apps/order.ts) で同じ ID を再送する。初回は `accepted`、再送時は `replayed` と表示される。どちらも残り在庫は 1 個となる。

```sh
dir=$(mktemp -d)
node examples/apps/order.ts "$dir/orders.sqlite" A
node examples/apps/order.ts "$dir/orders.sqlite" A
```

## 操作列を変更する

たとえば [予約の仕様](../examples/apps/booking.qnt) の `firstTest` で、最初のキャンセルの直後に次の行を追加する。

```quint
    .expect(observation == { status: "denied", owner: "A" })
```

`node examples/apps/check.ts` を再実行する。操作の順序を変える場合は、故障を最初に観測するステップも確認する。ステップ 0 が初期状態となる。

予約の承認は Promise で制御し、待機時間に依存せずに同じ応答順を再現する。検証範囲は指定した操作列と同一プロセス内の予約競合に限る。注文はテストごとに一時ファイルを使う。確認できるのは正常終了後にプロセスを再起動したときの永続性までで、プロセスの異常終了からの復旧や複数サーバー間の排他制御は対象外となる。
