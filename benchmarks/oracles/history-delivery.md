# 判定後に届く通知と例外

実 OSS の既知の不具合 6 件を再現する 7 入力と正常対照 7 入力を使い、判定の前に完了通知を待つ効果を測定した。
[前回の比較](history-async.md)と重なる p-queue と p-limit の 3 件は再集計し、Rust の Tokio で 3 件を追加した。

| 旧版の実バグ 6 件 | Oracles 0.0.7 | Tenkei | 両者検出 | Tenkei のみ | Oracles のみ | 両者が見逃した |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| default 両者ともドライバーの戻りを待つ | 3 | 3 | 3 | 0 | 0 | 3 |
| observe Tenkei だけが observeUntil を使う | 3 | 6 | 3 | 3 | 0 | 0 |
| joined 両者ともドライバーで完了を待つ | 6 | 6 | 6 | 0 | 0 | 0 |

**判定までの待機条件も同じにすると、片側検出は 0 件。** 追加機能で差が出た 3 件は、同じ時間枠のどこで判定するかを変えた結果である。
既定では両者とも違反の通知が判定に間に合わなかった。判定時点で見えていた違反を成功扱いした例はなかった。
修正版の誤検出は各ランナー 0/42。旧版の正常対照は各ランナー 0/21。
表は同じ修正に対応する履歴をまとめた。共通の待機では、履歴単位でも両者が 7/7 を検出した。
入力は既知の問題に合わせて選んだ。未知のバグに対する検出率は推定できない。

## 何が届いたか

| 入力 | 旧版の観測 | 修正版の観測 | 既定での旧版の通知時点 |
| --- | --- | --- | --- |
| [p-queue の同期例外](https://github.com/sindresorhus/p-queue/commit/b33dd44a2fc4abfc85f7eed8b38441f16b4272e8) | onIdle が先に解決 | onError が先に拒否 | 判定後 |
| [p-queue の最後の待機ジョブ](https://github.com/sindresorhus/p-queue/commit/1cf5b828d749e06f961fa0b2ddc081c4ef2ddff0) | onEmpty 時点の実行数 0 | 1 | 判定後 |
| [p-limit の読取失敗後の拒否](history-limit.md) | 未処理の job-0 が 1 件 | 0 件 | Vitest の afterAll 中 |
| [Tokio の OwnedPermit::release](https://github.com/tokio-rs/tokio/pull/8075) | 受信側の起床 0 回 | 1 回 | 判定前 |
| [Tokio の try_recv](https://github.com/tokio-rs/tokio/pull/8074) | Disconnected | Empty | 判定前 |
| [Tokio の RwLock::with_max_readers](https://github.com/tokio-rs/tokio/pull/8076) | 上限 0 を受理 | 指定の理由で panic | 判定前 |

[p-queue 9.3.5 と 10.0.0](history-cases/equal/queue-delivery.mjs)ではジョブ追加直後に例外とアイドル通知を競わせた。
正常対照は Promise の拒否。空キュー通知は並列数 1 と 2 を比較した。
[p-limit 7.0.0 と 7.3.3](delivery-cases.mjs)は map の入力の読み取りで例外が起き、開始済みのジョブがその後に失敗または成功する。
専用の [Node ワーカー](async-limit-worker.mjs)で未処理の拒否を観測する。Vitest 全体の例外ハンドラーは変更しない。
afterAll はテスト本体が戻った後で、プロセス終了前の時点を表す。

[Tokio 1.52.2 と 1.52.3](tokio-delivery/main.rs)は同じ Rust ソースと別の Cargo.lock を使う。
容量 1 のチャネルを予約して閉じ、受信が Pending になってから予約を返す。送信者は生かしておき、起床を数えてから再度 poll する。
正常対照は予約を drop する。別の検査では予約中に受信側を閉じて try_recv を呼び、その後に予約から 42 を送信して受信できることを確認する。正常対照では予約しない。
容量 2 でも予約を 2 件取り、1 件目を返した後と最後に返した後の累計起床回数、再 poll での終了を順に記録した。
旧版の `[0, 0, true]` と修正版の `[0, 1, true]` は終了状態が一致する。最初の差は添字 1 にあり、容量 1 と同じ #8075 として数えた。
RwLock は読み手の上限を 0 と 1 に設定する。上限 0 の拒否は panic の理由も調べ、別の例外での成功を防ぐ。
[Rust ネイティブの評価](../../tests/tokio_delivery.rs)はバイナリの生の値を独立に定めた期待値と照合する。
両 Vitest ランナーも同じバイナリを同期実行する。Rust の通知を Node の遅延として数えることはない。

## observeUntil の使い方

Tenkei の oracleProperty では、ドライバーの成功後に履歴ごとの完了 Promise を待てる。次は各履歴の処理を順に行う例。

```ts
let delivered: Promise<void>;
const callbacks = {
  driver(id: number, publish: (key: string, value: unknown) => void) {
    delivered = send(id).then(receipt => publish("receipt", receipt));
  },
  observeUntil: () => delivered,
};
```

完了 Promise の拒否はドライバーの失敗として扱う。待ち時間にはテストのタイムアウトが適用される。
並列に実行する履歴間で可変の Promise を共有しない。共有スイートでは driver から Promise を返すと両者が待てる。
このオプションは任意の未処理例外や、完了後にさらに発生する通知を自動的に収集する機能ではない。

## 再実行

Node.js 24、Rust、Wasm のビルド環境を使う。Rust だけの検証には最初の 2 コマンドを使う。

```sh
cargo test --locked --lib verification::delivery
cargo test --locked --test tokio_delivery -- --ignored
npm ci --ignore-scripts
npm run oracle:typecheck
npm ci --prefix benchmarks/oracles --ignore-scripts
npm ci --prefix benchmarks/oracles/history-cases/equal --ignore-scripts
node benchmarks/oracles/history-delivery.mjs --check
```

[比較コード](history-delivery.mjs)は各条件を独立の Vitest プロセスで実行する。14 入力 × 2 版 × 2 ランナー × 3 待機条件で 168 実行。
seed 42、path 0、縮小なし、各 1 履歴、1 判定、1〜2 ジョブ。各プロセスの上限は 30 秒。両版には対象の修正以外の変更も含まれる。
共通の Vitest を読み込むため、ビルド済みの Tenkei を比較用 node_modules 内に一時配置する。

[ドライバー](history-cases/delivery.test.mjs)は全条件で同じ完了 Promise を作る。p-queue と Tokio は Node の setImmediate 1 回、p-limit はワーカー内で拒否の後に setImmediate 1 回を使う。
いずれも afterAll で完了を確認する。ワーカーの通信には実時間がかかるため、プロセスの経過時間まで同じという意味ではない。
[Rust と Wasm](../../src/verification/delivery.rs)は入力、ジョブの開始・完了順、予算、判定の識別子を照合し、同じ版で発行した通知が両者で一致することを確認する。
両ランナーは生の観測値とケースごとの期待値を各自の `differs` で比較する。ドライバーが別に記録する合否は監査用に使う。
共通の待機では `joined` に期待する通知名を順に渡す。修正前後の両ランナーで全件の観測が必要で、双方が同じ通知を落とした場合や順序が違う場合も比較を中止する。
それ以外では判定に届いた列は発行列の先頭から一致する必要がある。修正版で違反があれば判定後の通知でも比較を中止する。

[保存結果](history-delivery.json)の baseline は Oracles、candidate は Tenkei。seen は判定時の通知数、index は最初の違反位置で 0 始まり。
late は判定後に違反が届いた場合、missed は判定前に届いた違反を検出できなかった場合を表す。
