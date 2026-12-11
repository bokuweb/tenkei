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

ドライバーは同期処理と `Promise` の両方を返せます。各操作の直後に比較し、最初の差分で止まります。実行可能な Node.js の例は [examples/replay.ts](examples/replay.ts) にあります。

### Rust

`tenkei::read_trace` で ITF を `Step` の列にします。各 `command` をドライバーで実行し、観測した JSON を順番に集めます。`tenkei::compare` に法則名、期待値の配列、観測値の配列を渡します。 [examples/todo.rs](examples/todo.rs)

CLI から正規化した操作と期待値を確認できます。

```sh
cargo run --locked -- trace fixtures/todo-lifecycle.itf.json
```

### 比較の規則

手順番号 `0` は初期状態です。`path` は最初の差分の JSON Pointer です。空文字列は観測値全体を指します。配列順を比較し、オブジェクトのキー順は無視します。欠落と `null` を区別し、欠落した側は差分の `expected` または `actual` から省略します。

ITF から読むのは `command` と `observation` です。この二つは JSON の文字列・真偽値・レコード・リスト、JavaScript で安全に表現できる整数、タプルを使えます。タプルは配列に変換します。集合やマップを検証する場合は、Quint 側でドライバーと共有できる順序付きのリストに射影します。

### Node.js から Quint を呼び出す

[ts/quint.ts](ts/quint.ts) の `generateQuintTraces` は、固定テストまたはシミュレーションを実行し、ITF の文字列を返します。シミュレーションでファイルを保存したい場合は、次のコマンドを使います。

```sh
node examples/generate.ts target/histories 1
node examples/replay.ts target/histories/run0.itf.json target/tenkei-wasm
```

固定テストには `{ spec: "specs/todo.qnt", test: "todoLifecycleTest" }` を使います。シミュレーションは `samples`、`maxSteps`、`count` を指定します。`seed` を保存しておくと、同じ版の Quint と仕様で操作列を再生成できます。仕様が変わった後も同じ操作と期待値を再生する場合は、元の ITF を保存してください。

## TanStack Oracles と使う

`npm ci` で固定版の TanStack Oracles、Vitest、ESLint をインストールします。[Todo の oracleProperty](examples/todo.oracle.test.ts) は Quint の ITF を履歴として使います。Wasm で期待値と観測値を比較し、重複 ID に到達したことと、誤った応答が規則違反になることを確かめます。

```sh
npm ci
npm run oracle:test
npm run oracle:lint
npm run oracle:replay -- -t "Quint lifecycle"
npm run oracle:gaps
```

Gap レポートは `target/oracle-gaps` に出力されます。互換経路と Rust ネイティブ側の対応範囲は [TanStack Oracles の対応表](docs/tanstack-compatibility.md) を参照してください。

## Rust でキャンペーンを実行する

キャンペーンでは、法則に対して複数の操作列を検査します。[Rust の Todo キャンペーン](examples/campaign.rs) は Quint の固定 ITF を入力にします。縮小候補を `quint test` で再実行して、候補の操作列に対応する期待値を取得します。Quint のプロセスが失敗した場合は、仕様違反と区別して終了します。

```sh
cargo run --locked --example campaign -- fixtures/todo-lifecycle.itf.json target/todo-replay.json
cargo run --locked --example campaign -- --replay target/todo-replay.json
```

`tenkei::quint::run_test` は渡された Quint ソースを一時ディレクトリで評価します。再実行するモジュールは一つのソースに含めます。

初回のコマンドは正常なドライバーが重複操作に到達したことを確認し、故障したドライバーの違反を検出します。縮小後の履歴には同じチェックポイントと JSON Pointer の違反が残ります。JSON には元の操作列と縮小後の操作列の両方が入ります。Todo の変換例は、Quint 0.33.1 の文字列で表現できない二重引用符を含むタイトルを拒否します。

自分の実装で使う場合は `tenkei::campaign::History` に操作列を渡し、モデルから `Checkpoint` を返します。ドライバーはファクトリーで毎回初期化します。`run_campaign` は到達数、`calibrate` は意図した違反、`shrink` と `replay` は再現性を検査します。`shrink_with` にはコマンド引数の簡略化候補を渡せます。ドライバーの異常終了は仕様違反と区別します。

`tenkei::schedule::Scheduler` は仮想時刻、同時刻の再現可能な順序変更、実行時刻の上限、ターン数の上限を提供します。実行する処理はコールバックで渡します。`tenkei::probe::WorkBound` は同じ入力に対するサイト評価回数を整数の比率で比較します。

### Rust のソース変異を調べる

cargo-mutants 27.1.0 を追加で用意します。検査する Rust ファイルと、まだ存在しない出力ディレクトリを指定します。

```sh
cargo install cargo-mutants --version 27.1.0 --locked
cargo run --locked -- gap --file src/itf.rs --output target/itf-gap
```

`--file` は複数回指定できます。Tenkei は作業ツリーをコピーして変異を実行し、集計 JSON を標準出力に書きます。`caught` は Cargo のテストが変異を検出したことを示します。`survived`、`timeout`、`unviable` は別件として扱います。終了コードは、全候補検出が `0`、生存が `1`、入力やツールの異常が `2`、時間切れが `3`、ベースライン失敗が `4`、検査できる変異がない場合が `5` です。

所有ファイルを [法則のマニフェスト](examples/laws.json) から指定することもできます。

```sh
cargo run --locked -- gap --manifest examples/laws.json --law itf.valid_projection --output target/itf-law-gap
```

テストが失敗するときに `tenkei::evidence::LawEvidence` を独立した行に出力すると、検出された変異の `evidence` に法則 ID とチェックポイントを含められます。目印のない失敗には、法則の検出証拠が付きません。`--law` は所有ファイルを選択します。検出済みの判定は Cargo の全テストから得られ、法則別の証拠は別フィールドに記録します。
