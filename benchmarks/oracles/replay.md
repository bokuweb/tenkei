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
