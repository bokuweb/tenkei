# Tenkei

Tenkei は Quint の実行トレースを使い、Rust や TypeScript の実装が仕様どおりに動くかを検証します。Quint が操作と期待値を ITF と呼ばれる JSON 形式で出力します。実装のドライバーは、同じ操作を実行して観測値を返します。同じ Rust の比較関数が、ネイティブ Rust と TypeScript から呼び出す WebAssembly の両方で動きます。

## Todo の例を実行する

Rust と Cargo、Node.js 24 以上、Quint 0.33.1、wasm-bindgen-cli 0.2.128 を用意します。

```sh
npm install -g @informalsystems/quint@0.33.1
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.128 --locked
npm test
```

`npm test` は [固定の ITF](fixtures/todo-lifecycle.itf.json) を再生成し、チェックイン済みの内容と照合します。さらに Quint でシード付きの操作列を生成し、Rust と TypeScript から同じファイルを再生します。Todo の追加、完了状態の切り替え、削除、重複 ID の拒否を比較します。

最後に両方の Todo 実装で重複追加を許し、テストが同じ差分を返すことを検証します。

```json
{"law":"todo.unique_ids","step":3,"path":"/status","expected":"duplicate","actual":"added"}
```

### 個別に再生する

```sh
./scripts/generate-fixture.sh
cargo run --locked --example todo -- fixtures/todo-lifecycle.itf.json
./scripts/build-wasm.sh
node examples/replay.ts fixtures/todo-lifecycle.itf.json target/tenkei-wasm
```

どちらの再生コマンドも末尾に `--allow-duplicate` を追加すると、重複追加の差分を標準エラーに出力します。終了コードは一致が `0`、不一致が `1`、入力や環境のエラーが `2` です。

## 自分の実装に接続する

1. Quint の状態に `command` と `observation` を置きます。初期状態ではドライバーの起動やリセットに対応する操作を使います。各遷移で、実行する操作と、その直後に実装から観測できる情報を記録します。 [Todo の Quint 仕様](specs/todo.qnt)
2. 固定シナリオには `quint test` の `--match` と `--out-itf` を使います。操作の組み合わせを探索する場合は、下記のように `quint run` でトレースを生成します。
3. ドライバーでコマンドを実装の公開 API に渡し、結果コードや実際に読み出した状態を返します。観測値の形を `observation` と揃えます。

```sh
quint run specs/todo.qnt --invariant=uniqueIds --mbt --seed=1 \
  --max-samples=24 --max-steps=12 --n-traces=4 --out-itf=todo.itf.json
```

Quint はこのコマンドで `todo0.itf.json` から `todo3.itf.json` を作ります。`--n-traces` を使うときは、Quint 0.33.1 がファイル番号を挿入するため、出力先ディレクトリ名にピリオドを含まないパスを使います。

### TypeScript

Wasm をビルドしてから、読み込んだバインディングとドライバーを `replay` に渡します。Node.js では下記のように Wasm のバイト列を読み込みます。ブラウザーでは `--target web` の出力を配信し、生成されたモジュールの `init()` で読み込めます。

```ts
import { readFileSync } from "node:fs";
import init, * as bindings from "./target/tenkei-wasm/tenkei.js";
import { replay } from "./ts/index.ts";
import { TodoApp } from "./examples/todo.ts";

await init({ module_or_path: readFileSync("target/tenkei-wasm/tenkei_bg.wasm") });

const todo = new TodoApp();
const trace = readFileSync("fixtures/todo-lifecycle.itf.json", "utf8");
const result = await replay(bindings, "todo.unique_ids", trace, (command) => todo.dispatch(command));
if (result.mismatch) throw new Error(JSON.stringify(result.mismatch));
```

ドライバーは同期処理と `Promise` の両方を返せます。実行可能な Node.js の例は [examples/replay.ts](examples/replay.ts) にあります。

### Rust

`tenkei::read_trace` で ITF を `Step` の列にします。各 `command` をドライバーで実行し、観測した JSON を順番に集めます。`tenkei::compare` に法則名、期待値の配列、観測値の配列を渡します。 [examples/todo.rs](examples/todo.rs)

CLI から正規化した操作と期待値を確認できます。

```sh
cargo run --locked -- trace fixtures/todo-lifecycle.itf.json
```

### 比較の規則

手順番号 `0` は初期状態です。`path` は最初の差分の JSON Pointer です。空文字列は観測値全体を指します。配列順を比較し、オブジェクトのキー順は無視します。欠落と `null` を区別し、欠落した側は差分の `expected` または `actual` から省略します。

ITF から読むのは `command` と `observation` です。この二つは JSON の文字列・真偽値・レコード・リスト、JavaScript で安全に表現できる整数、タプルを使えます。タプルは配列に変換します。集合やマップを検証する場合は、Quint 側でドライバーと共有できる順序付きのリストに射影します。
