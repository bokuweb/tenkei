<h1 align="center">
  <img src="docs/logo.png" width="144" alt="Tenkei">
</h1>

Tenkei は Quint の実行トレースを使い、Rust や TypeScript の実装が仕様どおりに動くかを検証します。Quint が操作と期待値を ITF と呼ばれる JSON 形式で出力します。実装のドライバーは、同じ操作を実行して観測値を返します。同じ Rust の比較関数が、ネイティブ Rust と TypeScript から呼び出す WebAssembly の両方で動きます。

```mermaid
flowchart LR
    A[Quint の仕様] --> B[ITF]
    B -->|操作| C[Rust の Todo]
    B -->|操作| D[TypeScript の Todo]
    C -->|観測値| E[Rust の比較関数]
    D -->|観測値| F[Wasm 版の比較関数]
    B -->|期待値| E
    B -->|期待値| F
```

## エージェントに検証を頼む

このリポジトリでは Codex と Claude Code から Tenkei のスキルを使えます。機能の追加や修正では、まず [`$tenkei-mode`](skills/tenkei-mode/SKILL.md) を使ってください。Quint での仕様化、モデル検査、実装との照合、PBT、処理順の探索、lint、Rust の証明、E2E、変異検査を順に行い、対象外にした検証は理由とともに報告します。変更で触る状態遷移に仕様がなければ先に仕様化して検証し、変更範囲の外で見つけた未仕様の遷移は報告で仕様化を提案します。

検証を1つだけ頼むときは [`$tenkei`](skills/tenkei/SKILL.md) に、確かめたい振る舞いを伝えてください。入力が `$tenkei` だけなら、作業中の差分や失敗中のテストから対象を探します。

```text
$tenkei-mode 予約のキャンセルを追加して
$tenkei 予約を再試行しても在庫が二重に減らないことを確認して
$tenkei この失敗を再現して、最初に仕様とずれた箇所を直して
```

別のプロジェクトで「Tenkei で検証して」と頼むだけで全部の検証を行うには、[この指示](skills/tenkei-setup/SKILL.md#make-full-verification-the-default)を `AGENTS.md` に加えます。登録の方法は [スキルの登録手順](README.md#agent-skills) を参照してください。Rust では Node.js なしで登録できます。初期導入だけを依頼する場合は [`$tenkei-setup`](skills/tenkei-setup/SKILL.md) を使います。

## アプリに導入する

| 目的 | 最初に読む手順 |
| --- | --- |
| Node.js、TypeScript、ブラウザーで使う | [Wasm 同梱の npm パッケージ](docs/npm.md) |
| Rust のプロジェクトを生成する。他言語の実装と接続する | [Rust CLI と配布用 crate](docs/rust.md) |
| 在庫、予約、共同編集、楽観的更新、承認を試す | [5 つのアプリの実装と故障注入](docs/apps.md) |
| 書き込み権限と再送のルールを追加する | [Playbook 開発手順](docs/development.md) |
| 既存の Vitest に組み込む | [Tenkei の検証範囲](docs/tanstack-compatibility.md) |

最初は在庫予約を試せます。Rust と Cargo をインストールし、リポジトリのルートで実行します。新規ディレクトリに小さなアプリと仕様ができます。固定トレースを使うため Quint は不要です。

```sh
cargo run --locked --bin tenkei -- init target/stock --path .
cargo run --manifest-path target/stock/Cargo.toml
```

在庫 1 に対する 2 回目の予約を拒否すると、`stock.no_oversell passed (3 observations)` と表示されます。実装は `target/stock/src/main.rs`、仕様は `target/stock/stock.qnt` です。`init` は既存のディレクトリを上書きしません。

## リポジトリ全体を検証する

macOS または Linux で Rust と Cargo、Node.js 24 以上、SQLite が使える Python 3 を用意します。Quint 0.33.1 は npm でインストールします。初回は Rust 評価器の取得に GitHub Releases への接続が必要です。

```sh
npm ci --ignore-scripts
export PATH="$PWD/node_modules/.bin:$PATH"
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.128 --locked
npm test
```

`npm test` は [固定の ITF](fixtures/todo-lifecycle.itf.json) を再生成し、チェックイン済みの内容と照合します。さらに Quint でシード付きの操作列を生成し、Rust と TypeScript から同じファイルを再生します。Todo の追加、完了状態の切り替え、削除、重複 ID の拒否を比較します。

Playbook と 5 種類のアプリも再生します。個別のコマンドは `npm run test:playbook` と `npm run test:apps` です。

両方の Todo 実装で重複追加を許し、同じ差分が返ることも検証します。[実行時の変異検査](#実行時に指定した箇所を変異させる) では、変異が検出された理由と再現経路を含むレポートが得られます。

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

## Tenkei の法則を実行する

リポジトリで `npm ci` を実行すると開発ツールが入ります。アプリの検査には Tenkei と Node.js 24 以上を使います。[Todo の oracleProperty](examples/todo.oracle.test.ts) は Quint の ITF を履歴として使います。Wasm で期待値と観測値を比較し、重複 ID に到達したことと、誤った応答が規則違反になることを確かめます。

```sh
npm ci
npm run oracle:test
npm run oracle:lint
ORACLE_SEED=42 ORACLE_PATH=0 ORACLE_PROPERTY=todo.remove_target ORACLE_UNIT='random seed: generated' npm run oracle:replay
npm run oracle:gaps
npm run oracle:check
```

`oracle:gaps` は単発の調査用です。`oracle:check` は [Todo の法則](examples/todo.oracle.test.ts) と [Wasm の動作検査](examples/oracles/compat.test.ts) を実行し、同じシードでの再生と 2 回の変異検査を行います。未検出や判定の不一致があれば失敗します。レポートは `target/oracles/check-*/` に保存されます。Node.js と Rust ネイティブ側の対応範囲は [TanStack Oracles の対応表](docs/tanstack-compatibility.md) を参照してください。

## ブラウザーで Todo の照合を実行する

```sh
npm ci
npm run oracle:browser
```

Vite が表示したローカル URL の `/examples/browser/` を開きます。正常な実装と重複を許す実装を切り替えると、同じ Quint ITF に対する期待値と観測値を確認できます。重複を許した場合は手順3の `/status` が不一致になります。

[TypeScript のブラウザー例](examples/browser/main.ts) は Wasm と ITF を HTTP で読み込み、照合をブラウザー内で実行します。Chrome または Chromium がある環境では、`npm run oracle:browser:test` で両方の結果を確認できます。実行ファイルの場所が異なる場合は `CHROME_BIN` を指定します。

## TypeScript から Wasm のキャンペーンを実行する

[Todo の TypeScript キャンペーン](examples/campaign.ts) は Quint の ITF を読み込み、正常な実装で重複操作への到達と決定性を確認します。続けて重複を許す実装を渡し、法則 `todo.unique_ids` が `/status` の不一致を検出することを確認します。

```sh
./scripts/build-wasm.sh
node examples/campaign.ts fixtures/todo-lifecycle.itf.json target/tenkei-wasm
```

自分の実装では [createCampaign](ts/campaign.ts) に初期化済みの Wasm、モデル、ドライバーのファクトリーを渡します。モデルは操作列から `{ step, name, expected }` の配列を返します。期待値を計算できない操作列には `null` を返します。ファクトリーは履歴の再実行ごとに初期状態を作り、操作を受けて `{ value, reached }` を返す関数を用意します。モデル、ドライバーの初期化と操作には Promise を使えます。

```ts
import { createCampaign } from "./ts/campaign.ts";

const campaign = createCampaign(wasm, model, async () => {
  const app = await startTestApp();
  return async (command) => app.observe(command);
});

const result = await campaign.run("todo.unique_ids", histories, { "duplicate.add": 1 });
if (!result.ok) {
  console.error(result.error);
}
```

`evaluate` は一つの履歴を調べ、`run` は複数の履歴の到達数を集計します。`calibrate` は正常なドライバーと故障させたドライバーを比較します。`verifyDeterminism` は新しいドライバーで検査を二度実行します。`shrink` は操作を削除した候補をモデルで再評価し、`replay` は保存した履歴を再実行します。固定 ITF の例で評価できるのは記録済みの操作列です。縮小を使う場合は、候補にも期待値を返せるモデルを渡します。

操作、観測値、期待値の受け渡しには JSON を使います。整数とシードは JavaScript の安全な整数の範囲で指定します。法則違反とモデル・ドライバーの失敗は `Result` で返り、JSON に変換できないリクエストは Promise が拒否されます。

### 観測値を書き換えてオラクルを校正する

`campaign.calibrateTrace` は正常なドライバーを一度実行します。同期コールバックに観測列のコピーとチェックポイントの計画を渡し、改変後の観測列が指定したチェックポイントと JSON Pointer で違反になるかを比べます。実際に観測した到達数も結果に残ります。観測列を改変できない場合は `undefined` を返します。[Todo の実行例](examples/campaign.ts) では、重複を拒否した応答を `added` に書き換えます。

Rust の `tenkei::campaign::calibrate_trace` と非同期版も同じ判定を使います。[TypeScript のプローブ API](ts/probe.ts) では `createProbes` で呼び出し回数と到達数を記録し、指定したプローブの欠落や値の強制を校正できます。`checkWorkBound(wasm, 150, baseline, observed)` は観測した処理回数が基準の1.5倍を超えたときに結果を返します。

### JavaScript 固有の観測値を比較する

Node.js では、モデルの `expected` とドライバーの `value` を両方 [encodeOracleData](ts/data.ts) に通すと、`Map` や `Set` の順序、`bigint`、`undefined`、`-0`、非有限数、Error の原因を Wasm で比較できます。たとえば `encodeOracleData(new Map([["count", 2n]]))` を期待値に使えます。通常の Quint ITF は従来どおり JSON として比較できます。

オブジェクトのキー順も比較します。Proxy、アクセサー、循環参照は値を取得する前に拒否されます。 [Wasm の比較例](ts/data.test.ts)

### 縮小候補を Quint で再評価する

Node.js では [createQuintModel](ts/quint.ts) が操作列を Quint のアクションに変換し、候補ごとにテストを実行して ITF を読みます。`spec` には既存の `.qnt` ファイルを渡します。仕様の相対インポートも解決されます。`source` を使う場合は必要なモジュールを一つの文字列に含めます。

`actions` は初期アクションを含め、操作ごとに一つのアクション式を返します。履歴を表現できなければ `null` を返します。式は入力から文字列として組み立てるので、仕様と変換関数にはテストで管理しているコードを使います。Quint の終了コードが異常な場合や、ITF に出力された操作が元の操作列と一致しない場合は、モデルの失敗として報告します。一回の Quint 実行に上限を設けるには `timeoutMs` を指定します。

[Todo の Quint キャンペーン](examples/quint-campaign.ts) は、重複を許す実装の履歴を縮小して再生ファイルを保存します。同じファイルを Rust でも再生できます。

```sh
./scripts/build-wasm.sh
node examples/quint-campaign.ts target/tenkei-wasm fixtures/todo-lifecycle.itf.json target/todo-wasm-replay.json
node examples/quint-campaign.ts target/tenkei-wasm --replay target/todo-wasm-replay.json
cargo run --locked --example campaign -- --replay target/todo-wasm-replay.json
```

## Rust でキャンペーンを実行する

キャンペーンでは、法則に対して複数の操作列を検査します。[Rust の Todo キャンペーン](examples/campaign.rs) は Quint の固定 ITF を入力にします。縮小候補を `quint test` で再実行して、候補の操作列に対応する期待値を取得します。Quint のプロセスが失敗した場合は、仕様違反と区別して終了します。

```sh
cargo run --locked --example campaign -- fixtures/todo-lifecycle.itf.json target/todo-replay.json
cargo run --locked --example campaign -- --replay target/todo-replay.json
```

Rust から既存の `.qnt` ファイルを使う場合は、`tenkei::quint::run_test_file` で名前付きテストを、`run_actions` で候補のアクション列を実行できます。どちらも相対インポートに対応します。Todo の例では Rust と TypeScript が [同じ表示モデル](specs/todo_view.qnt) をインポートする仕様から、同じ再生ファイルを生成します。文字列で仕様を渡す場合は `run_test` を使います。実行ファイルや一回の実行時間の上限を指定するには `tenkei::quint::Runner` を使います。Todo の Rust 例は一回の Quint 実行に15秒を割り当てます。タイムアウト時はモデルの実行エラーになり、それまでの診断を確認できます。

Rust で固定シードの操作列を生成するには `tenkei::quint::simulate` に `Simulation` を渡します。最大試行数、履歴あたりの最大手数、取得する履歴数を指定すると、正規化済みの操作と期待値が履歴ごとに返ります。実行例は [Quint の連携テスト](tests/quint_replay.rs) にあります。

```sh
cargo test --locked --test quint_replay -- --ignored
```

初回のコマンドは正常なドライバーが重複操作に到達したことを確認し、故障したドライバーの違反を検出します。縮小後の履歴には同じチェックポイントと JSON Pointer の違反が残ります。JSON には元の操作列と縮小後の操作列の両方が入ります。Todo の変換例は、Quint 0.33.1 の文字列で表現できない二重引用符を含むタイトルを拒否します。

自分の実装で使う場合は `tenkei::campaign::History` に操作列を渡し、モデルから `Checkpoint` を返します。ドライバーはファクトリーで毎回初期化します。`run_campaign` は到達数、`calibrate` は意図した違反、`shrink` と `replay` は再現性を検査します。`shrink_with` にはコマンド引数の簡略化候補を渡せます。ドライバーの異常終了は仕様違反と区別します。

`tenkei::schedule::Scheduler` は仮想時刻、同時刻の再現可能な順序変更、実行時刻の上限、ターン数の上限を提供します。実行する処理はコールバックで渡します。`tenkei::probe::WorkBound` は同じ入力に対するサイト評価回数を整数の比率で比較します。

### シードと試行回数を設定する

```sh
TENKEI_TODO_SEED=7 TENKEI_TODO_RUNS_MULTIPLIER=2 cargo run --locked --example todo -- --sample
```

この例は Quint でシード `7` の履歴を生成し、各操作の後に Rust の Todo 実装を比較します。試行回数と照合する履歴数は既定の2倍になります。記録済みの履歴を再生する場合は ITF ファイルをコマンドに渡します。

Rust の [tenkei::config](src/config.rs) は環境変数の接頭辞、許可する法則 ID、廃止済みの変数名を設定できます。`configure_process` を最初の読み込みより前に呼び、`read_process` でシード、試行回数の倍率、再生対象を取得します。生成器で記録した `PATH` は `SEED` と `PROPERTY` と組み合わせます。`UNIT` は同じ法則に複数の生成器がある場合の識別子です。記録されたパスの解釈は、そのパスを生成したテストアダプターが行います。

TypeScript の [readOracleConfig](ts/config.ts) は初期化済みの Wasm に設定を渡します。Node.js では `process.env`、ブラウザーでは設定画面やテストから渡した値を使えます。

```ts
import { readOracleConfig } from "./ts/config.ts";

const run = readOracleConfig(wasm, {
  TODO_SEED: "7",
  TODO_RUNS_MULTIPLIER: "2",
}, {
  prefix: "TODO",
  registry: ["todo.unique_ids"],
});
```

### Quint の不変条件を検証する

CLI から Todo の不変条件を2遷移まで検査できます。

```sh
cargo run --locked -- verify specs/todo.qnt --main todo --invariant uniqueIds --max-steps 2 --timeout-ms 120000
```

JSON の `status` が `verified` なら終了コードは `0`、`violated` なら `1` です。違反時の `counterexample` に出力された ITF が入ります。チェッカーや引数のエラーは標準エラーに出力され、終了コードは `2` です。

Node.js からは [verifyQuint](ts/quint.ts) を使います。あらかじめ `cargo build --locked --bin tenkei` でバイナリをビルドします。

```ts
import { verifyQuint } from "./ts/quint.ts";

const outcome = await verifyQuint({
  tenkei: "target/debug/tenkei",
  spec: "specs/todo.qnt",
  main: "todo",
  invariant: "uniqueIds",
  maxSteps: 2,
  timeoutMs: 120_000,
});
```

Rust の `tenkei::quint::Runner::verify` は、Quint の Apalache バックエンドで不変条件を指定した手数まで検証します。`Verification` にメインモジュール、不変条件名、最大手数を渡します。チェッカーが問題を検出すると `VerificationOutcome::Violated` が返ります。Quint が出力した反例 ITF も取得できます。反例をテストに再利用するには `Counterexample::project` で操作と観測値を読み取ります。Apalache の単位値を空タプルに戻すには、モデルで位置を指定できる場合に限り `project_with_unit_paths` を使います。Todo の単位値は各状態の `/command/value` にあります。保存した反例の JSON は、TypeScript の `replayCounterexample(wasm, law, source, drive, ["/command/value"])` にそのまま渡せます。

```rust
use std::{path::Path, time::Duration};
use tenkei::quint::{Runner, Verification, VerificationOutcome};

let runner = Runner {
    timeout: Some(Duration::from_secs(120)),
    ..Runner::default()
};
let outcome = runner.verify(Path::new("specs/todo.qnt"), Verification {
    main: Some("todo"),
    init: None,
    step: None,
    invariant: "uniqueIds",
    max_steps: 2,
})?;
if let VerificationOutcome::Violated { counterexample: Some(trace) } = outcome {
    std::fs::write("counterexample.itf.json", serde_json::to_vec_pretty(&trace.itf)?)?;
}
```

```sh
cargo test --locked --test quint_verify -- --ignored
TENKEI_VERIFY_CLI="$PWD/target/debug/tenkei" node --test ts/quint.test.ts
```

Todo の反例 ITF を保存したら、同じファイルを両方の実装で照合できます。各ドライバーが反例中の期待どおりに動くかを検査します。

```sh
./scripts/build-wasm.sh
cargo run --locked --example todo -- counterexample.itf.json --counterexample
node examples/replay.ts counterexample.itf.json target/tenkei-wasm --counterexample
```

実行には Quint と Apalache が使う Java が必要です。チェッカーの異常終了や実行時間の上限超過は、仕様の違反と区別して返ります。

### 順番に公開される状態を検査する

Rust の `forward_cut` と TypeScript の `forwardCut` は、モデルが許可した状態の列から、前回観測した位置以降で最初に一致した状態の位置を返します。実装が途中の状態を飛ばしたり同じ状態を続けて返したりする場合に使えます。観測のたびに返された位置を次の `from` に渡します。以前の位置にしかない状態が返ると、Rust は `None`、TypeScript は `null` を返します。 [Todo の検査例](ts/campaign.test.ts)

### 縮小中に起きた別の失敗を調べる

Rust の `shrink_failure` と TypeScript の `campaign.shrinkFailure` は、元の失敗を残したうえで、縮小候補で起きた別の失敗を `non_reproducing` に記録します。仕様違反は法則 ID、チェックポイント、JSON Pointer が一致する場合に再現と判定します。ドライバーの失敗は初期化・操作の区別と診断メッセージで照合します。TypeScript の詳細検査では JavaScript の例外名と値の型も照合します。`AggregateError` が加わった場合は先頭のエラーで照合します。

戻り値の `artifact` を保存し、Rust の `replay_failure` または TypeScript の `campaign.replayFailure` に渡すと、同じ種類の失敗が再現するかを確認できます。`original_failure` と `reduced_failure` には比較の詳細やドライバーの診断が残ります。

### テストランナーで記録済みの操作列を再生する

`tenkei replay` は保存した操作列を、指定したテストアダプターで再実行します。元の違反が修正されたか確認する場合に使います。

```sh
cargo build --locked --example campaign
cargo run --locked -- replay --artifact target/todo-replay.json --test todo.lifecycle \
  -- target/debug/examples/campaign --guarded
```

アダプターは [ReplayGuard::select](src/replay_guard.rs) に法則 ID とテスト名を渡し、選ばれた場合は `evaluate` または `evaluate_async` で記録済みの操作列を評価します。CLI は同じ操作列を評価し、元のチェックポイントに到達したことを確認します。レポートの `requested_path` は元の違反が起きた JSON Pointer です。今回の実行で違反が起きた場合、その実際の箇所は `verdict` に入ります。縮小後の履歴を既定で使います。`--history original` で元の履歴を選べます。テストコマンドの実行時間に上限を設けるには `--timeout-ms` を指定します。

テストコマンドが成功し、選んだ履歴を一度評価して法則を満たした場合は `0`、その評価で仕様違反が起きた場合は `1` です。対象テストが実行されなかった場合、複数の実行結果がある場合、アダプターやテストコマンドの異常終了は `2` です。アダプター内で判定を再度アサートせず、評価結果の終了コードは CLI に任せます。

### Rust のソース変異を調べる

cargo-mutants 27.1.0 を追加で用意します。検査する Rust ファイルと、まだ存在しない出力ディレクトリを指定します。

```sh
cargo install cargo-mutants --version 27.1.0 --locked
cargo run --locked -- gap --file src/itf.rs --output target/itf-gap
```

`--file` は複数回指定できます。Tenkei は作業ツリーをコピーして変異を実行し、集計 JSON を標準出力に書きます。ビルド結果もコピーごとに分けるため、共通の `target` を設定するビルドキャッシュを使っていても、別の変異のバイナリは混ざりません。`caught` は Cargo のテストが変異を検出したことを示します。`survived`、`timeout`、`unviable` は別件として扱います。終了コードは、全候補検出が `0`、生存が `1`、入力やツールの異常が `2`、時間切れが `3`、ベースライン失敗が `4`、検査できる変異がない場合が `5` です。

`--test-timeout-ms` でベースラインと変異適用後のテストに実行上限を、`--build-timeout-ms` で変異適用後のビルドに実行上限を設定できます。どちらも正のミリ秒です。変異での時間切れは `timeout` と記録されます。上限を変えた場合は新しく検査します。

所有範囲を [法則のマニフェスト](examples/laws.json) から指定することもできます。ファイル全体には `src/itf.rs`、関数を入口にする場合は `src/itf.rs#normalize_integer` のように `owns` に記述します。モジュール配下の関数やメソッドは `module::function`、`module::Type::method` と指定できます。入口から同じクレート内の静的に解決できる関数参照を追うため、相対パス、名前付きインポートと再エクスポート、モジュール直下のワイルドカード経由で一意に解決できる同一クレート内の参照も対象になります。明示型の引数やローカル変数、参照できるフィールド、型別名、同期関数の明示した戻り値型から受信側を一意に特定できる場合は、inherent メソッドも追跡します。受信側とメソッドの参照形を照合します。曖昧なワイルドカード、外部クレート、動的ディスパッチ、展開後のマクロを通る参照に依存する場合は、変異対象の定義を `owns` に明示します。指定が曖昧、または入口の関数が見つからない場合は実行前に失敗します。

関数の所有範囲は、Cargo のテストプロファイルでライブラリやバイナリの本体に適用される `cfg` から解決します。機能によって同名の関数が切り替わる場合も、その構成で有効な定義を選びます。cargo-mutants 27.1.0 が `cfg_attr` の `path` からしか到達できないファイルを列挙できない場合は、対象ファイルへのパッチを `authored-gap` に渡せます。

```sh
cargo run --locked -- gap --manifest examples/laws.json --law itf.valid_projection --output target/itf-law-gap
```

テストが失敗するときに `tenkei::evidence::LawEvidence` を独立した行に出力すると、検出された変異の `evidence` に法則 ID とチェックポイントを含められます。目印のない失敗には、法則の検出証拠が付きません。`--law` は変異対象の所有範囲を選択します。検出済みの判定は Cargo の全テストから得られ、法則別の証拠は別フィールドに記録します。

法則を指定した検査に `--require-reproducible` を付けると、検出済みとする条件に再現可能な経路を加えます。テストの失敗時に [RoutedLawEvidence](src/evidence.rs) を一行で出力し、テスト名、経路、法則 ID、違反箇所を記録します。固定シード、固定履歴、列挙ケース、名前付きの構築履歴が対象です。ランダムなシードでの失敗、校正、到達記録だけの失敗は、法則の検出数に含めません。集計には元の変異ツールの判定も `runner_status` に残ります。記録はテストコードから明示的に出力します。 [ITF のテスト例](tests/oracle.rs)

### Rust のテストコードから法則を登録する

`tenkei::oracle_test!` でテスト本体と法則の情報を同じ場所に書けます。[ITF のテスト](tests/oracle.rs) は、法則 ID、根拠、対象範囲をテストコード内に登録しています。マクロは通常の Rust テストを生成します。同じソースファイル内で法則 ID を一意にします。別ファイルでは同じ ID を使えます。検出対象の宣言ファイルは、一つの Cargo テストハーネスから読み込みます。

```sh
cargo run --locked -- gap --discover-laws --require-reproducible --output target/discovered-gap
```

`--discover-laws` は Cargo のライブラリ・統合テストのソースから登録を読み取り、法則別のベースラインを実行します。ソースに宣言されたモジュールのパスから、libtest の完全なテスト名を求めます。`report.json` では `laws[].binding.file` にソースファイルのワークスペース相対パスが入り、変異候補の `findings[].owners` に `{file, law, status}` が並びます。検出時は Cargo が対象のテストに渡す `cfg` を調べます。`cfg` と `cfg_attr` で無効な登録は除外され、条件付きのモジュールパスも反映されます。マクロ展開で生成した登録は、次の節の対応表で指定できます。法則別の判定には libtest 形式の実行証拠が必要です。

`gap` の `--features`、`--all-features`、`--no-default-features` は法則の検出、変異候補の列挙、テスト実行で共通です。ワークスペース内の一つのパッケージだけが持つ機能を指定する場合は、`--package` でパッケージも指定します。パッケージや機能フラグを変更するとキャッシュも切り替わります。

絞り込みには `--law`、`--law-file`、`--test-name` を組み合わせられます。`--law-file` にはレポートに表示されるワークスペース相対パス、`--test-name` には libtest の完全名を渡します。

```sh
cargo run --locked -- gap --discover-laws --law itf.valid_projection \
  --law-file tests/oracle.rs --require-reproducible --output target/selected-gap
```

### 法則ごとにベースラインを確認する

`gap --law-tests` では、[法則のマニフェスト](examples/laws.json) と [テスト名の対応表](examples/law-tests.json) を渡します。明示した法則の ID はマニフェスト内で一意にします。各法則に Cargo パッケージ名、統合テストのターゲット名、libtest の完全なテスト名を指定します。ライブラリ内の単体テストを使う場合は `target` を省きます。テストと変異対象は同じ Cargo パッケージに置きます。Cargo は `--locked` で実行します。

```sh
cargo run --locked -- gap --manifest examples/laws.json \
  --law-tests examples/law-tests.json --require-reproducible \
  --output target/itf-law-baselines
```

ある法則のベースラインが失敗しても、同じテストターゲットにある別の法則は検査を続けます。失敗した法則だけが所有する候補には `blocked` が付きます。複数の法則が同じ候補を所有する場合は、ベースラインを通過した法則の結果で判定できます。各法則のベースライン、候補別の判定、検査結果が暫定かどうかを `report.json` で確認できます。このモードは各実行で新しいログを作ります。所有ファイル、指定したテストのソース、Cargo の設定が実行中に変わった場合は、異なるコードの結果を集計せずに停止します。保留があり、実行済みの候補に検出漏れがなければ、集計は `provisional` と終了コード `4` を返します。

### 前回の検出漏れだけを再検査する

```sh
cargo run --locked -- gap --file src/itf.rs --output target/gap-first
cargo run --locked -- gap --file src/itf.rs --gaps-of target/gap-first --output target/gap-rerun
```

`--gaps-of` は前回の `report.json` を読み込み、生存した変異、ベースライン通過後に時間切れになった変異、厳格モードで再現できる証拠がなかった変異を選びます。前回と同じ Cargo ワークスペース、パッケージ、機能フラグ、法則、証拠ポリシーを使います。新版のレポートは、変更箇所の内容が同じ候補を行番号が移動した後も追跡できます。変更前後で候補を一意に特定できない場合は、全体を再検査して新しいレポートを作ります。旧版のレポートでは以前の候補位置も一致する必要があります。

再検査は 対象を絞った新規実行で、出力の `rerun_of` に元のディレクトリが入ります。対象は `--file` または `--manifest` と `--law` で実行したレポートです。法則別のベースラインや変異単位キャッシュのレポートは対象外です。

### 変異候補を指定する

通常の変異レポートの `candidate_inventory.candidates` に、候補の表示 ID、安定キー、実行ツール上の名前が入ります。`--only` にこのいずれかを渡すと、対象の候補だけを検査します。`--only` は繰り返し指定でき、`--gaps-of` と組み合わせると前回の検出漏れに候補を追加できます。

```sh
cargo run --locked -- gap --file src/itf.rs --only src/itf.rs:M1 --output target/gap-one
cargo run --locked -- gap --file src/itf.rs --sample 5 --sample-seed 7 --output target/gap-sample
```

`--sample` は候補を絞った後で、ソースファイルごとに指定件数まで選びます。同じ候補一覧と `--sample-seed` からは同じサンプルを選びます。`--seed` はテストキャンペーンに渡すシードで、既定の環境変数は `ORACLE_SEED` です。`--env-prefix` で接頭辞を変更できます。`candidate_inventory` の `total`、`selected`、`partial` で検査範囲を確認できます。候補を絞る実行は通常の `--file` または `--manifest --law` で使い、選んだ候補を毎回実行します。

```sh
cargo run --locked -- gap --file src/itf.rs --diff-base HEAD --output target/gap-changes
```

`--diff-base` は指定コミットと作業ツリーを比較し、追加・変更された行に重なる候補を検査します。Git で未追跡の対象ファイルは全行を対象にします。`--only` やサンプリングを組み合わせた場合は、その選択結果を Git 差分で絞ります。解決したコミット ID は `candidate_inventory.diff_base` に残ります。

### 指定した変異を検証する

変異演算子の生成結果を待たず、確認したい置換を一件指定できます。[ITF の例](examples/itf-unsafe-number-mutation.json) は、不正な数値を受け入れるように入力検証を変えます。

```sh
cargo run --locked -- authored-gap \
  --manifest examples/laws.json \
  --mutation examples/itf-unsafe-number-mutation.json \
  --output target/itf-authored-gap \
  -- cargo test --locked --test oracle
```

このコマンドは Git と tar を使い、コミット済みの `HEAD` を二つの一時ディレクトリに展開します。ローカルの未コミット変更は展開されません。変異ファイルは法則の `owns` に登録し、`before` が一か所に一致するように指定します。ベースラインが通った場合だけ変異を実行します。両方のログは新規の `--output` に入ります。

同じ変異を [unified diff](examples/itf-unsafe-number.patch) でも指定できます。複数ファイルを編集する場合は、すべて法則の `owns` に登録します。既存のテキストファイルの内容変更に対応しています。

```sh
cargo run --locked -- authored-gap \
  --manifest examples/laws.json \
  --patch examples/itf-unsafe-number.patch \
  --law itf.valid_projection --require-reproducible \
  --output target/itf-authored-patch \
  -- cargo test --locked --test oracle
```

終了コード `0` の `caught` には、指定した法則の違反記録が付きます。変異が通れば `1`、法則を特定できない失敗や入力異常は `2`、変異実行の時間切れは `3`、ベースライン失敗は `4` です。既定の120秒を変更するには、`--` の前に `--timeout-ms` を指定します。

### 著者と意図を記録した変異カタログを実行する

`--catalog` はディレクトリ直下の JSON を名前順に読みます。各ファイルは一件または配列を取ります。カタログには `id`、`source`、`find`、`replace`、`intent`、`author` を記録します。 [カタログの例](examples/authored/unsafe-number.json)

```sh
cargo run --locked -- authored-gap --catalog examples/authored \
  --manifest examples/laws.json --law itf.valid_projection --require-reproducible \
  --output target/itf-authored-catalog -- cargo test --locked --test oracle
```

コミット済みのソースで `find` が一か所に一致した変異を、一件ずつ別の作業ディレクトリで実行します。一致しない変異は `does_not_apply` として、作成者と意図を残します。重複した ID は実行前に拒否します。

### 検出漏れの観測列を照合する

`authored-gap --observe` は、未変異のチェックアウトを二度実行し、法則 ID、テスト名、再現可能な履歴が一致する観測列を変異実行と比較します。Rust の `ObservationEvidence::append_to_capture` または Node.js の [captureObservations](ts/observation-capture.ts) を、観測列が揃ったところで一度呼びます。観測値から計算した SHA-256 を記録します。TypeScript で負のゼロなどの特殊値を含む場合は、先に `encodeOracleData` で JSON に表現します。

次の例は Todo の固定 ITF を実装に入力し、観測値を記録します。重複 ID に返すステータスを変えると、観測に差がありながらテストが成功したことを `not_judged` と報告します。

```sh
./scripts/build-wasm.sh
cargo run --locked -- authored-gap --observe \
  --manifest examples/todo-observation-laws.json \
  --mutation examples/todo-observed-mutation.json \
  --output target/todo-observed-mutation \
  -- node examples/todo-observations.ts "$PWD/target/tenkei-wasm"
```

実行結果の `survived` と終了コード `1` は、変異を検出できなかったことを示します。`observation_diagnostic` で、観測の変化、全観測が一致したこと、測定不足、ベースラインの不安定さを調べられます。

### 実行時に指定した箇所を変異させる

Rust の `MutationSwitch` と TypeScript の [createMutationSwitch](ts/mutation.ts) は、計測を組み込んだ箇所で評価回数、元の条件が真だった回数、置換によって結果が変わる回数を記録します。`choose` の戻り値を分岐に渡すと、選んだ変異を実際に適用できます。大小比較の境界と等値比較の反転も扱います。

[Todo の TypeScript テスト](ts/mutation.test.ts) は、Wasm の変異スイッチで重複チェックを切り替えます。同じ Quint 履歴を通常実行と変異実行に渡し、重複操作だけが分岐結果を変え、Oracle が `/status` の違反を検出することを確かめます。

`runtime-gap` は同じコマンドを未変異で二度実行し、その後 `--site` で指定した変異を一件ずつ有効にします。次の二例は [同じ Todo の ITF](fixtures/todo-lifecycle.itf.json) を使います。Rust と Node.js + Wasm の両方で、重複 ID を受け入れる変異を `todo.unique_ids` が検出し、`report.json` の `mutants[0].verdict` が `caught` になります。

```sh
cargo build --locked --bin tenkei --example todo
./scripts/build-wasm.sh

target/debug/tenkei runtime-gap --site todo.duplicate.skip --output target/runtime-rust -- \
  target/debug/examples/todo --runtime
target/debug/tenkei runtime-gap --site todo.duplicate.skip --output target/runtime-wasm -- \
  node examples/todo-runtime.ts "$PWD/target/tenkei-wasm"
```

`--output` には未作成のディレクトリを指定します。その配下の `clean/`、`clean-repeat/`、`mutant-1/` などに標準出力、標準エラー、取得できた場合は `runtime.ndjson` が残ります。記録する観測値は SHA-256 ダイジェストです。実行ごとの制限時間は既定で120秒で、`--timeout-ms` で変更できます。

自分のテストでは、Rust の `MutationSwitch::from_environment` または Node.js の `createRuntimeMutationSwitch` でスイッチを作ります。計測対象を `declare` で登録し、`choose` の結果を実装の分岐に使います。観測列が揃ったら法則 ID、テスト名、履歴を指定して、Rust の `evidence` と `append_to_capture`、または Node.js の `captureRuntimeEvidence` で記録します。ブラウザーでも収集済みの記録を `classifyRuntimeEvidence` で照合できます。 [Rust の Todo 例](examples/todo.rs) · [Node.js の Todo 例](examples/todo-runtime.ts)

実装が仕様に違反した場合は、テストコマンドの最終結果として、同じ再現経路を含む違反証跡を一件出力し、`RUNTIME_VIOLATION_EXIT_CODE`（`86`）で終了します。Tenkei はこの終了コードと証跡に加えて、二度の未変異実行で観測が一致し、変異実行でその経路の観測が変わったことを確かめて `caught` と判定します。テストフレームワークなどでコマンドを包む場合は、この最終結果を返すアダプターを用意します。

生き残った変異は `diagnostic` を確認します。`unreached` は登録済みの箇所が未評価、`not_infected` は評価された置換が演算結果を変えず、`not_observed` は演算結果が変わっても観測列が一致したことを示します。`not_judged` は観測に差がありながらテストが成功した場合で、観測や計測が欠けているか、未変異実行が安定しない場合は `indeterminate` になります。

終了コードは全件検出で `0`、生き残りで `1`、入力・計測記録のエラーまたは再現経路に帰属できない失敗で `2`、変異実行の時間切れで `3`、ベースラインの失敗で `4` です。

### 操作結果が同じ場合も処理量を検査する

履歴から毎回同じ処理量を再現できる場合は、記録に処理量の検査を追加できます。Rust では `evidence.work = Some(RuntimeWorkPolicy { ratio_hundredths: Some(116) })`、Node.js では `captureRuntimeEvidence` の最後の引数に `{ ratio_hundredths: 116 }` を渡します。計測を入れた全箇所の評価回数を合計し、未変異実行2回で一致する値を基準にします。

たとえば比率上限 `116`（1.16倍）で25回が29回に増えた場合、観測値が同じなら `extra_work` と報告します。30回に増えた場合は、実行が成功していても `caught` となり、`work_evidence` に計測値が残ります。上限を設定せず増加だけを報告するには Rust で `RuntimeWorkPolicy::default()`、Node.js で `{}` を渡します。Node.js では処理を `withRuntimeClockTracking` で囲むと、実時間の参照や I/O を検知した実行を処理量の判定から外します。

TypeScript の `classifyRuntimeEvidence` は、JavaScript の安全整数の範囲で計測値と合計を扱います。それを超える記録は、元の JSON を文字列で受け取る Wasm の低レベル関数か、Rust の診断器で確認できます。

### Rust の比較式に計測を挿入する

`tenkei instrument` は指定した Rust ソースの比較式を計測用の呼び出しに置き換え、新しいファイルに出力します。位置は演算子の先頭で、行番号と UTF-8 のバイト列番号をそれぞれ1から数えます。`--list` は候補を行・列・演算子の JSON として表示します。Todo の重複判定を一件指定する例です。

```sh
cargo build --locked --bin tenkei --example todo
target/debug/tenkei instrument --list examples/todo/app.rs
target/debug/tenkei instrument --file examples/todo/app.rs --line 58 --column 87 \
  --site todo.duplicate.comparison --output target/todo-instrumented.rs
```

複数の比較を同じ実行ファイルで切り替えるには、以下のような JSON を `--plan todo-plan.json` で指定します。`--file` と `--output` も渡します。各項目の `site` は同じ計画内で一意にします。

```json
[
  {"line":58,"column":87,"site":"todo.duplicate.comparison"},
  {"line":69,"column":84,"site":"todo.toggle.comparison"}
]
```

自分のプロジェクトでは生成したファイルをビルド用のコピーに配置し、テストドライバーの同期処理を `tenkei::mutation::with_mutation_switch` で囲みます。戻り値のスイッチを使って、同じ履歴の観測と計測を `runtime-gap` に渡せます。対応する演算子は `==`、`!=`、`<`、`<=`、`>`、`>=` です。Rust コンパイラが同じ型のプリミティブ値同士の比較であることを検査します。計測はドライバーを呼び出したスレッド内で有効です。対象は同期コードの通常の比較式です。式に付いた属性、定数昇格を含む定数評価、マクロ展開が必要な比較は対象外です。

`sh scripts/check-instrument.sh` は上の2箇所を計測した Todo を一時ディレクトリで一度ビルドします。計測を入れた未変異実行と元の実装の観測が一致し、変異を一件ずつ有効にすると、同じ ITF のステップ3で重複追加、ステップ2で完了切り替えの違反を検出します。`npm test` でもこの確認を実行します。自分の実装でも未変異実行を比較すると、`column!()` などが参照するソース位置の変化を検出できます。 [確認スクリプト](scripts/check-instrument.sh)

### Cargo プロジェクトで計測の挿入から変異検査まで実行する

`cargo-runtime-gap` は Git の `HEAD` から検査用のコピーを作り、指定した Cargo のバイナリまたは example をビルドします。Cargo が依存情報に出力した Rust ファイルから、指定したソースの比較式を列挙して計測を挿入します。元の実行ファイルと計測版の未変異実行2回で、同じ再現経路の観測が一致した場合に、計測版を使って変異を一つずつ検査します。各実行の作業ディレクトリには別々の Git スナップショットを使います。 [Cargo の dep-info 形式](https://doc.rust-lang.org/cargo/reference/build-cache.html#dep-info-files)

```sh
cargo build --locked --bin tenkei
target/debug/tenkei cargo-runtime-gap --package tenkei --example todo \
  --source examples/todo/app.rs --output target/todo-cargo-gap -- --runtime-comparison
```

`--list` を `--source` の代わりに渡すと、ビルドしたターゲットの候補を JSON で取得できます。この場合は末尾の `-- --runtime-comparison` を省きます。箇所を選ぶ場合は、前節の JSON 配列の各項目に Git ルートからの相対パス `"file":"examples/todo/app.rs"` を加え、`--plan <plan.json>` を渡します。`--source` は複数回指定できます。Cargo の `--features`、`--all-features`、`--no-default-features` も渡せます。`--manifest-path` を使う場合は対象の `Cargo.toml` を指定します。

出力先には `cargo.json`（コミット・ターゲット・Cargo が報告したソース）、`sites.json` または `candidates.json`、各ビルドのログが残ります。`report.json` の `original_check_error` は元の実行と計測済みの通常実行に差や観測不足があった場合に記録されます。`--source` で選んだ比較に対応外の型が含まれる場合は、生成した呼び出しの型エラーと特定できた候補を `rejected-sites.json` に記録して除外します。`--plan` で指定した候補のビルドエラーはそのまま報告します。

アダプターは `MutationSwitch::from_environment` で選ばれた箇所を取得し、前節と同じ形式で観測と違反を記録します。実行ファイルは現在のホストで直接実行できる Cargo ターゲットを指定します。各アダプターの作業ディレクトリは、その実行用のスナップショット内にある `Cargo.toml` のディレクトリです。スナップショット外の実行状態や外部データベースはアダプター側で初期化します。

### 登録済みの法則から変異検査を実行する

`cargo-runtime-gap --discover-laws` は Cargo のライブラリ単体テストと統合テストから `tenkei::oracle_test!` の宣言を検出します。`owns` に登録したファイルや関数を解決し、そのテストの Cargo ビルドに含まれたソース上の比較式を対象にします。同じ Cargo テストターゲットの法則は、計測済みの実行ファイルを共有します。変異ごとに、その箇所を担当する法則のテストを名前で指定して実行します。

```sh
cargo build --locked --bin tenkei
target/debug/tenkei cargo-runtime-gap --package tenkei --discover-laws \
  --law todo.lifecycle --output target/todo-law-gap
```

`--law` を省くと、指定パッケージの登録済み法則を対象にします。テストは `MutationSwitch::from_environment` を使い、観測と違反の証跡には宣言した法則 ID とモジュールを含むテスト名を指定します。仕様違反を検出したテストは、証跡を出力して通常どおり失敗させます。 [Todo の法則テスト](tests/todo_laws.rs) · [libtest の完全一致フィルター](https://doc.rust-lang.org/rustc/tests/index.html#--exact)

`laws.json` に法則ごとの候補、実行した箇所、結果レポートの場所が残ります。`no_candidates` は実行可能な比較変異が見つからなかった法則です。元のテストが失敗した場合、その法則は `baseline_failed` となり、対象ターゲットの他の法則は引き続き検査されます。ライブラリの単体テストでは、本番向けの条件で所有候補に含まれる比較式が `cfg(test)` のために実行されず、`unreached` になる場合があります。

### 比較回数が上限を超えた実行を打ち切る

現在のプロセス内で完結する同期処理は、Rust の `with_bounded_mutation_switch` に再現経路を渡して実行できます。返されたスイッチから、同じ経路の観測を記録します。`runtime-gap` と、Cargo ターゲットを直接指定する `cargo-runtime-gap` は、経路ごとに未変異実行で観測した最大比較回数の100倍と10万回の大きい方を上限にします。`cargo-runtime-gap --discover-laws` では、同じ法則ファイル内で未変異のテストが記録した最大比較回数を使います。ファイル内ではテストごとに同じ上限を適用し、一つのテストが実行する複数の再現経路の比較回数を通算します。未変異実行2回の記録が異なる場合や、時計を使った場合の比較回数も、上限の算定に使います。 [Todo の法則テスト](tests/todo_laws.rs)

上限が10万回なら、10万1回目の比較を実行する前にテストプロセスが終了します。未変異実行2回の観測と比較回数が一致し、いずれの実行にも時計の記録がなく、選んだ変異が計測対象の比較結果を変えていれば `caught` と判定します。`call_cut` に上限と回数が残ります。打ち切り証跡が有効でも検出の条件を満たさない場合は `survived` になり、`unjudged_call_cut` に理由と回数が残ります。`--timeout-ms` による時間切れの判定は `timeout` です。

TypeScript では、Wasm のスイッチに `enableCallBudget` で経路を登録します。`calibrateRuntimeCallBudgets` が未変異の記録から上限を決め、上限を超える呼び出しは `RuntimeCallCut` を送出します。`matchRuntimeCallCut` で証跡を上限と照合できます。`validateRuntimeCallCut` は、未変異実行の記録が検出判定に使え、選んだ変異が比較結果を変えたことも確認します。打ち切り前に時計を使ったことをホストで記録した場合は、第4引数に `true` を渡します。

```sh
./scripts/build-wasm.sh
node examples/todo-call-budget.ts target/tenkei-wasm
```

この例は同じ Quint ITF を二度再生して上限を決め、Todo 履歴のカーソルが進まなくなる変異を打ち切ります。 [TypeScript の Todo 例](examples/todo-call-budget.ts)

一つのテストが複数の経路を実行する場合は、`createTestCallMeter` にテスト名、法則 ID、変異箇所、上限を渡し、各経路の新しいスイッチを `enableTestCallBudget` で同じ計数器につなぎます。観測値と箇所別の回数は各スイッチに残り、打ち切り証跡の回数はテストの合計です。`matchRuntimeCallCut` と `validateRuntimeCallCut` には、計数器を作成するときに渡した設定を使います。終了時には各スイッチと計数器を `free()` します。

```sh
node examples/todo-call-budget.ts target/tenkei-wasm --test-scope
```

このモードは、最初の再生で観測値を照合し、経路の証跡を出力します。選んだ変異は最初の経路で作用し、再試行のカーソルを止めます。再試行で合計回数が上限を超えると、その経路の ID とテスト全体の回数を `cut` に出力します。

Node.js のテストを Rust のランナーから実行する場合は、`withRuntimeCallBudget` に同じ再現経路を渡します。同期コールバックと、`async` コールバックが返す Promise を扱えます。ランナーが上限を渡し、打ち切り証跡を検証します。

```sh
cargo build --locked --bin tenkei
target/debug/tenkei runtime-gap --site todo.replay.advance --output target/todo-wasm-cut -- \
  node examples/todo-call-budget.ts target/tenkei-wasm --runtime-gap
```

Node.js の `withRuntimeCallBudget` と `captureRuntimeProgress` は、実時間の読み取り、実時間タイマーの作成、自分で開始した非同期 I/O のコールバックを経路ごとに追跡します。実行が完了すると、該当する証跡に `clocked: true` を記録します。これらの証跡は暴走を止める上限の算定に使い、比較回数を根拠とする変異検出や処理量の判定から外します。観測値の照合と、登録済み経路の無進捗判定には引き続き使えます。

比較回数の計測だけを行う場合は、対象の処理を `withRuntimeClockTracking(runtime, run)` で実行してから `captureRuntimeEvidence` に結果を渡します。経路ごとに新しい変異スイッチを使います。独自の thenable を待つ場合は `async` コールバックを渡します。

Todo の例は、同じ履歴で時計を読む位置だけを変えられます。`--runtime-gap` の後ろにモード名を渡し、出力先には実行ごとに異なるディレクトリを指定します。

| モード | 時計を読む位置 | 判定 |
| --- | --- | --- |
| `clean-clock` | 履歴を最後まで再生したあと。カーソルが止まる変異実行は時計を読む前に打ち切られる | `survived`、理由は `clocked_baseline` |
| `before-cut` | 変異がカーソルを止めた直後 | `survived`、理由は `clocked_execution` |
| `after-cut` | 変異実行の打ち切り後の `finally` | `caught` |

`survived` の場合、CLI は `1` で終了します。打ち切りの理由は `report.json` の `unjudged_call_cut.reason` で確認できます。未変異の記録が一致しない場合は `unstable_baseline`、変異が比較結果を一度も変えていない場合は `uninfected_execution` です。テスト単位で計測するとき、計数器に登録していない経路の観測が変異実行で記録された場合は `unbounded_execution` です。`caught` の場合、CLI は `0` で終了します。

アプリのコードが子プロセスや `Worker` を起動すると、起動した経路と、その Node.js の実行環境で後から始まる経路に `clocked: true` を記録します。モジュールを読み込む間の起動も含みます。Todo の例に `--runtime-gap native-setup` を渡すと、子プロセスから ITF を読み込みます。変異は比較回数の上限で止まり、`clocked_baseline` が残ります。

時計 API の参照をアプリが保存する前に Node.js のアダプターを読み込みます。低レベルの Wasm API やネイティブ Rust で比較回数上限を使う場合は、呼び出し側が時計や外部 I/O に依存しない経路を選びます。 [Todo の打ち切り例](examples/todo-call-budget.ts) · [Node.js の async hooks](https://nodejs.org/api/async_hooks.html)

### 子プロセスや Worker の比較を親の経路に記録する

Node.js の親側で `withRuntimeDescendant(runtime, key, launch)` を使い、コールバックに渡された `env` を子プロセスや `Worker` の起動オプションに設定します。子側で通常どおり変異スイッチを使い、処理の最後に `captureRuntimeDescendantCounts(runtime)` を呼びます。親は子から戻った処理結果を期待値と照合し、比較回数と変異の作用を親の観測証跡に記録できます。

```sh
cargo build --locked --bin tenkei
./scripts/build-wasm.sh
target/debug/tenkei runtime-gap --site todo.duplicate.skip --output target/todo-child-gap -- \
  node examples/todo-runtime.ts target/tenkei-wasm --child-process
target/debug/tenkei runtime-gap --site todo.duplicate.skip --output target/todo-worker-gap -- \
  node examples/todo-runtime.ts target/tenkei-wasm --worker
target/debug/tenkei runtime-gap --site todo.duplicate.skip --output target/todo-worker-stream-gap -- \
  node examples/todo-runtime.ts target/tenkei-wasm --worker-stream
```

いずれも同じ Quint ITF を子側で再生します。`--worker-stream` では Worker が再生の途中で計数を公開し、親がその回数を取り込んでから再生を続けます。親側の `mutant-1/runtime.ndjson` に集計した比較回数と `clocked: true` が残り、`report.json` の `evidence` で重複した Todo を追加したチェックポイントを確認できます。 [Todo の子プロセスと Worker の例](examples/todo-runtime.ts)

集計結果の `telemetry` は、正常に取り込めた場合に `captured`、証跡がない場合に `missing`、証跡が不正な場合に `invalid` になります。実行結果は `value` で受け取ります。起動ごとに個別の証跡を使います。子側で `checkpointRuntimeDescendantCounts(runtime)` を呼ぶと、途中までの累計を公開できます。親は Promise を待っている間にも新しい比較回数を取り込み、子は最後に `captureRuntimeDescendantCounts(runtime)` を呼びます。同期コールバックでは、コールバックが戻ってから集計します。`withRuntimeCallBudget` を使う経路では、取り込んだ回数が上限を超えると親の経路に時計依存の打ち切り証跡を残します。途中の計数を取り込んだ結果、上限に達すると、`launch(env, signal)` に渡したシグナルで中断を通知します。非同期の子プロセスにはこのシグナルを渡し、Worker はシグナルを受けて終了させます。子の実行中も、テスト全体にランナーの `--timeout-ms` が適用されます。

### Node.js の ESM を読み込むときに変異を挿入する

Todo の TypeScript 実装にある `id === command.id` を、子プロセスと Worker のモジュール読み込み時に計測できます。どちらも同じ Quint ITF を再生し、親が Wasm で期待値を照合します。

```sh
npm ci
cargo build --locked --bin tenkei
./scripts/build-wasm.sh
target/debug/tenkei runtime-gap --site todo.duplicate.skip --output target/todo-esm-child -- \
  node examples/todo-runtime.ts target/tenkei-wasm --esm-child
target/debug/tenkei runtime-gap --site todo.duplicate.skip --output target/todo-esm-worker -- \
  node examples/todo-runtime.ts target/tenkei-wasm --esm-worker
```

両方の `report.json` で変異が `caught` になり、`todo.unique_ids` のチェックポイント `3`、パス `/status` に差分が出ます。`mutant-1/runtime.ndjson` の `sites["todo.duplicate.skip"]` では、`evaluations: 1` は比較が一回実行されたことを、`infections: 1` は元の結果と変異後の結果がその一回で異なることを示します。変異を選択した実行は同じ記録の `active` で確認できます。

自分の実装では、Node.js 24 以降で `withInstrumentedEsm(runtime, targets, run)` を使います。各対象にファイルパスと `sites: [{ id, line, column }]` を指定し、`run` の中で対象を動的に import してテストします。行と列は元のソースの演算子またはリテラルの先頭を指し、どちらも 1 から数えます。列は UTF-16 コード単位です。子で使う場合は、親の `withRuntimeDescendant` が渡した `env` で起動し、子の処理を `withAutomaticDescendantCounts` で囲みます。

計測対象は JavaScript と TypeScript の ESM です。`===` と `!==` は結果を反転し、`<`、`<=`、`>`、`>=` は等号の有無を切り替えます。順序比較にオブジェクトや関数が含まれる場合は、暗黙の型変換を一回に保ち、元の結果と比較回数を記録します。`drop-not` は前置の `!` を外して評価済みのオペランドの値を返し、`bool-flip` は実行時の `true` と `false` を反転します。

論理式の `binary-swap` は `&&` を `||` に、`||` と `??` を `&&` に切り替えます。右辺は選ばれた演算子が必要とするときだけ評価され、短絡した場合は左辺の値がそのまま返ります。上流と同様に、論理変異の `infections` はその箇所を実行した回数を示します。実際の挙動に差が出たかは、法則の観測値から判定します。

対象モジュールの `import.meta.url` には、呼び出しごとのキャッシュを区別するクエリが付きます。既にキャッシュされた対象外モジュールの静的 import はそのまま使われるため、対象を直接 import するか、例のように新しい子プロセスや Worker で実行します。指定した対象がスコープ内で読み込まれなかった場合はエラーが返ります。 [Todo の実行例](examples/todo-runtime.ts) · [Node.js のモジュールフック](https://nodejs.org/api/module.html#moduleregisterhooksoptions)

### Node.js の起動時に計測を有効にする

子のエントリーポイントが静的に import する ESM を計測するときは、親で `withPreloadedEsmDescendant(runtime, key, plan, launch)` を使います。`plan` に `wasmDirectory` と前節の `targets` を指定します。`launch(env, signal, execArgv)` で受け取った `env` を子に渡すと、その `NODE_OPTIONS` に追加したプリロードがエントリーポイントより先に実行されます。Worker にはこの環境と起動引数を渡します。Wasm とソースの相対パスは親の作業ディレクトリで解決されます。子のソースに Tenkei の import を追加する必要はありません。

```sh
npm ci
cargo build --locked --bin tenkei
./scripts/build-wasm.sh
target/debug/tenkei runtime-gap --site todo.duplicate.skip --output target/todo-preload-child -- \
  node examples/todo-runtime.ts target/tenkei-wasm --preload-child
target/debug/tenkei runtime-gap --site todo.duplicate.skip --output target/todo-preload-worker -- \
  node examples/todo-runtime.ts target/tenkei-wasm --preload-worker
```

子の Todo エントリーポイントは Todo 実装を静的に import して操作を再生します。親で Wasm が観測値を比較し、両方の `report.json` で `todo.unique_ids` の変異を検出します。 [子の再生コード](examples/todo-replay-child.ts) · [親側の起動コード](examples/todo-runtime.ts)

Todo の完了状態も、同じ ITF とプリロード経路で検査できます。

```sh
target/debug/tenkei runtime-gap --site todo.add.done --site todo.toggle.done \
  --output target/todo-completion-gap -- \
  node examples/todo-runtime.ts target/tenkei-wasm --preload-worker --completion-sites
```

`report.json` には、新規 Todo が完了済みになる変異と、切り替え操作で完了状態が変わらない変異が個別に出ます。どちらも `todo.completion` の `/todos/0/done` で `caught` になり、前者はチェックポイント `1`、後者は `2` で検出されます。子プロセスで再現する場合は `--preload-child --completion-sites` を使います。

重複判定の `duplicate?.(present) ?? present` を `&&` に変えると、コールバックがない場合に既定の重複判定が省略されます。同じ ITF で、`todo.unique_ids` のチェックポイント `3` にある `/status` が `duplicate` から `added` に変わることを確認できます。

```sh
target/debug/tenkei runtime-gap --site todo.duplicate.fallback \
  --output target/todo-logical-gap -- \
  node examples/todo-runtime.ts target/tenkei-wasm --preload-worker --logical-site
```

子プロセスには `{ env }` を渡し、Worker には `{ env, execArgv: [...execArgv] }` を渡します。親は子の終了を待ってから計数を取り込みます。Node.js の終了イベントで計数を確定するため、その後に呼ばれるアプリの終了リスナーでは計測と変異が無効になります。指定したモジュールが読み込まれずに正常終了しようとした場合は、計測エラーになります。計測の設定は一回の子の起動で消費されます。さらに下のプロセスや Worker が同じプリロード引数を引き継いでも、個別の起動設定がある場合に計測を開始します。 [Node.js の起動引数](https://nodejs.org/api/cli.html#--importmodule) · [Worker の起動オプション](https://nodejs.org/api/worker_threads.html#new-workerfilename-options)

### Node.js の検査が読み込んだ入力を記録する

`runtime-gap --node-inputs ts/node-input-preload.ts` は、各実行で Node.js が参照したファイルやディレクトリの証跡を `node-inputs.ndjson` に保存します。対象は ESM の読み込みと、同期・コールバック・Promise 版の `readFile`、`stat`、`lstat`、`readdir`、`opendir` と、パスを指定した `createReadStream` です。ファイルの内容は SHA-256 で比較します。属性の比較にはファイルの種別、サイズ、Unix のモード、内容を使います。`lstat` ではシンボリックリンクの行き先も比較します。ディレクトリ一覧では名前と種別を照合し、再帰版ではサブディレクトリも対象にします。再帰 `readdir` でシンボリックリンクが見つかった場合や、再帰一覧の起点に `..` が含まれる場合は `incomplete` を返します。追跡している実行が先に書いたファイルは、その後で読んでも外部入力から外れます。Node.js の子プロセスは起動環境を引き継ぎ、Worker は起動時に同じ記録先を受け取ります。

`createWriteStream` は書き込みが完了したファイルを出力として記録し、追記や上書き開始位置の指定で既存のデータが残る場合は元のファイルも入力として記録します。これらの API に外部のファイルディスクリプターや独自の `fs` 実装を渡した場合は `incomplete` になります。 [Node.js のファイルストリーム API](https://nodejs.org/api/fs.html#fscreatereadstreampath-options)

```sh
npm ci
cargo build --locked --bin tenkei
./scripts/build-wasm.sh
mkdir -p target/todo-inputs
cp fixtures/todo-lifecycle.itf.json target/todo-inputs/todo-lifecycle.itf.json

TENKEI_TODO_RUNTIME_TRACE=target/todo-inputs \
  target/debug/tenkei runtime-gap --site todo.duplicate.skip \
  --node-inputs ts/node-input-preload.ts --output target/todo-input-gap -- \
  node examples/todo-runtime.ts target/tenkei-wasm --preload-worker

TENKEI_TODO_RUNTIME_TRACE=target/todo-inputs \
  target/debug/tenkei node-inputs target/todo-input-gap/clean/node-inputs.ndjson
```

`node-inputs` は記録したファイルと環境変数を現在の状態と比較します。終了コードは、一致する `stable` が `0`、変化した `changed` が `1`、記録を検証できない `incomplete` が `2` です。Todo の例では、`TENKEI_TODO_RUNTIME_TRACE` に ITF ファイルまたは ITF が一つあるディレクトリを指定でき、選んだ ITF を `createReadStream` で読み込みます。上の例で ITF に改行を一つ加えると、`changes` にファイルのパスが出ます。元に戻してから同じディレクトリにファイルを追加すると、代わりにディレクトリのパスが出ます。各実行の `report.json` にも `node_inputs` が付きます。

`process.env` から参照された変数は、名前と値のハッシュを記録します。列挙された環境変数名の集合が変わると `env:*` を報告します。同じ環境で照合したあと、上の最後のコマンドで `TENKEI_TODO_RUNTIME_TRACE` の値をファイルパスに変えると、`changes` に `env:TENKEI_TODO_RUNTIME_TRACE` が出ます。子がランチャーと異なる環境を参照した場合も差分として扱います。Tenkei が起動時に設定する変数と `NODE_OPTIONS` は照合から除外します。

### Node.js の検査結果を再利用する

`--node-inputs` と `--node-cache <directory>` を指定すると、Tenkei は入力の証跡を照合して、正常に記録できたベースラインと変異実行を個別に再利用します。Todo の Worker 例を新しい出力先で二回実行します。

```sh
for run in first second; do
  TENKEI_TODO_RUNTIME_TRACE=target/todo-inputs \
    target/debug/tenkei runtime-gap --site todo.duplicate.skip \
    --node-inputs ts/node-input-preload.ts --node-cache target/todo-node-cache \
    --output "target/todo-cached-$run" -- \
    "$(node -p 'process.execPath')" examples/todo-runtime.ts target/tenkei-wasm --preload-worker
done
```

二回目の `report.json` の各実行に `cache: "hit"` が付き、照合に使った証跡も新しい出力先に入ります。ファイルや参照した環境変数が変わると、その入力に依存する実行をやり直します。コマンド、実行ファイル、プリロード、作業ディレクトリや検査計画もキャッシュの照合に含めます。記録が不完全な実行、打ち切り、タイムアウトは毎回実行します。記録より先に追加のローダーやプリロードを実行する Node.js 起動設定でも、毎回検査します。キャッシュは追跡対象の入力で結果が決まる検査に指定します。 [Node.js のプリロードの実行順序](https://nodejs.org/api/cli.html#--importmodule)

### 再利用する検査結果を再実行して監査する

キャッシュを作成したあと、同じ Todo の検査に `--audit-reuse` を追加します。

```sh
TENKEI_TODO_RUNTIME_TRACE=target/todo-inputs \
  target/debug/tenkei runtime-gap --site todo.duplicate.skip \
  --node-inputs ts/node-input-preload.ts --node-cache target/todo-node-cache \
  --audit-reuse --output target/todo-cache-audit -- \
  "$(node -p 'process.execPath')" examples/todo-runtime.ts target/tenkei-wasm --preload-worker
```

監査した実行は `cache: "audited"` になります。`cache_audit.outcome` に観測値、比較回数、違反の証跡が一致した `matched`、食い違った `mismatch`、照合できなかった `inconclusive` が入ります。以前の証跡は `cache_audit.cached_directory`、今回の証跡は通常の実行ディレクトリに入ります。隔離に成功した実行は `quarantined: true` と表示され、次回はその実行をやり直します。入力が監査中に変わった場合や、証跡が不完全で監査できなかった場合は、キャッシュの状態を維持します。食い違いまたは照合不能があれば、終了コードは少なくとも `2` です。

`--audit-sample 25 --audit-seed 17` を使うと、種と実行 ID から計算したハッシュでキャッシュ候補を抽出します。ベースラインの二回は一組として扱います。同じ種と ID なら、変異の指定順を変えても同じ選択になります。

### 同期起動する子にも比較回数の上限を適用する

子側の処理を `withAutomaticDescendantCounts(runtime, run)` で囲むと、計測された比較1,024回ごとと処理の完了時に計数を公開します。起動ごとに新しい変異スイッチを一つ使ってください。子は自身の比較で上限を超えた場合も、さらに下の子から検証済みの打ち切りを受け取った場合も、終端証跡を親へ渡します。親の経路を `withRuntimeCallBudget` で実行すると、ランナーが許可した上限を子にも渡します。親が `execFileSync` で待っている場合も、子は最初の上限超過で終了し、親は子の終了状態と証跡を照合してから、親の打ち切りを記録します。

```sh
cargo build --locked --bin tenkei
./scripts/build-wasm.sh
target/debug/tenkei runtime-gap --site todo.replay.advance --timeout-ms 5000 \
  --output target/todo-child-loop -- \
  node examples/todo-runtime.ts target/tenkei-wasm --child-loop
```

この例では、変異で Todo の再生カーソルが進まなくなります。子は10万1回目の比較を実行する前に停止し、親の `report.json` には `clocked_baseline` の理由と比較回数が残ります。判定は `survived` で、CLI の終了コードは `1` です。 [Todo の同期起動例](examples/todo-runtime.ts)

`--child-loop` を `--child-chain` に変えると、親と中間プロセスがそれぞれ一回ずつ比較したあと、孫プロセスで同じ Todo 履歴を再生します。孫の打ち切りは中間プロセスを経由してルートに届きます。ルートの証跡には、上限10万回のうち変異が作用した比較の下限として99,998回が残ります。

### 複数の法則の比較回数を合算する

`cargo-runtime-gap --discover-laws` では、同じ変異を担当する法則を登録ファイル順に実行します。上限は、担当ファイルごとに未変異実行で観測したテストの最大比較回数を合算し、その10倍と10万回の大きい方です。未変異実行2回の観測と回数が一致した同期経路について、変異実行で完了した比較を合算します。

合計が上限と一致する場合は通常どおり判定します。上限を超え、計測した比較で変異の作用を確認できた場合は、超えたファイルの通常判定を処理量上限による検出に置き換えます。検出が成立すると後続のファイルを実行しません。比較回数で打ち切られた法則が検出条件を満たさない場合、同じファイルの残りの法則を省き、次のファイルを検査します。実時間のタイムアウトは合算の対象外です。

`laws.json` の `mutations[].work` に上限、実測値、超えた登録ファイルが残ります。法則ごとの `report.json` には、該当する場合に `aggregate_cut` または `skipped_sites` が記録されます。

TypeScript からも、Wasm の `runtimeRouteWork` で集計対象の経路を取り出し、`createAggregateWork` でファイル順の合計を検証できます。以下の例は Todo の同じ Quint ITF を二つの法則で再生します。それぞれの実行は10万回以内に終了し、合計が10万1回になった二つ目の法則で上限を超えます。

```sh
./scripts/build-wasm.sh
node examples/todo-aggregate-work.ts target/tenkei-wasm
```

[TypeScript の集計例](examples/todo-aggregate-work.ts)

### Node.js でタイマーと I/O を待つテストを検査する

`captureRuntimeProgress` は、テストが自分で開始した非同期処理を待つ再現経路を記録します。通常実行2回の観測が一致した経路で、期限内に発火するタイマーと保留中の I/O が500ミリ秒以上ない場合は、無進捗の証跡を残します。起動したテストプロセス、経路、変異が一致し、選んだ変異が既に比較結果を変えた場合に `progress_cut` で検出します。

```sh
cargo build --locked --bin tenkei
./scripts/build-wasm.sh
target/debug/tenkei runtime-gap --site todo.toggle.deliver --timeout-ms 5000 \
  --output target/todo-node-progress -- node examples/todo-progress.ts target/tenkei-wasm
```

Todo の例では、Quint の履歴にある完了切り替えの通知をタイマーで届けます。変異によって通知が作られなくなると、待ち先がなくなったことを検出します。計測は Node.js のメインスレッドで、経路ごとに新しい変異スイッチを使います。サンプラーが動けない同期ループや、状態を特定できない処理は通常の実時間の期限で監視します。他のプロセスや計測範囲の外で開始した処理を待つテストには、別の進捗判定が必要です。 [Todo の Node.js 例](examples/todo-progress.ts) · [Node.js の async hooks](https://nodejs.org/api/async_hooks.html)

### Rust の法則とモデルを静的に検査する

```sh
cargo run --locked -- lint --oracle tests/campaign.rs --model tests/campaign.rs#model
```

`--oracle` では、無効化されたテストや Tenkei を経由しないプロパティテストを検出します。`--model` では指定した関数と、同じファイルで追跡できる関数、メソッド、定数、static を調べ、時計・環境変数・ファイルシステムなどへの依存を報告します。結果はファイル・行・列・規則名を含む JSON です。終了コードは問題なしが `0`、検出ありは `1`、入力エラーは `2` です。検査は構文ベースです。マクロ展開、型解決、外部関数の本体の解析は行いません。

`--oracle` は固定シードの宣言も調べます。`--production <file>` は本番ソースで型や生成元を追える `Probes::record` を調べます。対象はローカル変数、同じファイルの構造体のフィールド、ロックや `Option` の中にあるプローブです。ほかの場所では、名前が `package#name` 形式の `record` 呼び出しをプローブとみなします。プローブを独立した文に置き、テストまたはデバッグビルドでのみ有効にします。名前は `package#name` 形式です。

```rust
#[cfg(any(test, debug_assertions))]
probes.record("todo#already_exists", already_exists);
```

条件が観測対象の状態を変える場合も報告します。例えば `items.pop().is_some()` や `count.fetch_add(1, SeqCst) == 0` です。

`--model` は、次の2つも `pure-model`（エラー）として報告します。

- `AtomicU64` や `Mutex` のように値が変わる static の使用。前の履歴の状態が次の履歴に残ります。
- 標準の `HashMap` や `HashSet` の要素を、テーブルの順序のまま `Vec` や文字列に集める処理。順序は実行ごとに変わります。関数のどこかで並べ替えていれば報告しません。

メソッドは、引数、コンストラクター、型注釈、フィールド、戻り値の型から受け手の型が分かる場合に追跡します。トレイトの既定メソッド、マクロが生成するコード、別のファイルは追跡しません。

### Rust のドメイン型を検査する

次のオプションは個別に指定できます。既存の `--production`、`--oracle`、`--model` だけを指定した場合、ドメインの検査は実行しません。

```sh
tenkei lint --domain src
tenkei lint --domain src --domain-deps Cargo.toml --domain-clippy Cargo.toml
```

| オプション | 規則名 | 検査内容 |
| --- | --- | --- |
| `--domain` | `domain-private-field` | 値が1つだけで、それが文字列型やスカラー型の構造体で、そのフィールドを公開している。`Box`、`Arc`、`Rc`、`Cow`、借用で包んだ値や、`PhantomData` が並ぶ構造体も対象。`&'static str` と `pub(self)` は除く |
| `--domain` | `domain-derive` | 上記の型で `Default`、`Deserialize`、`BorshDeserialize`、`From`、`FromStr`、`Constructor`、`new`、`DerefMut`、`AsMut` のいずれかを derive している。入れ子の `cfg_attr` も対象。`#[serde(try_from = "...")]` があれば読み込み時に `TryFrom` を通るため、`Deserialize` は除く。フィールドに `deserialize_with` か `with` を指定した場合も除く |
| `--domain` | `domain-impl` | 上記の型に `From`、`FromIterator`、`Default`、`Deserialize` を実装している。検査対象にある上記の型や、生の値を持たない enum だけから変換する `From` は除く。手書きの `Deserialize` は、`Error::custom`、`invalid_value`、`invalid_length` のいずれかで値を拒否できれば除く |
| `--domain` | `domain-constructor` | 上記の型の公開関連関数が `Self` またはその型を直接返している。`Box<Self>` なども含む。レシーバーを持つメソッド、`unsafe fn`、検査対象にある上記の型や生の値を持たない enum だけを引数に取る関数は対象外。型の外にある公開関数も、`Name(s)` のように引数をそのまま包んで返す場合は対象 |
| `--domain` | `domain-primitive` | 構造体や enum のフィールドに `String`、`str`、数値型、`bool`、`char` がある。型引数の内側も調べる。非公開の単一フィールドを直接包むタプル newtype は除く。既定では無効 |
| `--domain-deps` | `domain-dependency` | パッケージの Cargo.toml に通常依存またはビルド依存がある。開発依存は対象外 |
| `--domain-clippy` | `domain-wildcard` | enum の match で Clippy の `wildcard_enum_match_arm` に該当する分岐がある |

`domain-primitive` は既定で無効です。`tenkei.toml` で `warn` にすると JSON に `"level": "warning"` が付き、警告だけなら終了コードは `0` です。ほかの規則に違反すると `1`、入力やビルドのエラーは `2` です。

`--domain` には Rust ファイルかソースディレクトリを指定します。ディレクトリ内の `.rs` を再帰的に読み、ファイルをまたぐ型と impl を末尾の型名で対応付けます。`#[cfg(test)] mod tests;` のように開発時だけ使うモジュールのファイルは、宣言元のファイルも対象に含まれていれば除きます。同名の型は区別できず、型エイリアスの解決やマクロ展開は行いません。`--domain-clippy` だけが Cargo でライブラリをビルドするため、Clippy が必要です。

### ドメイン設計を追加で検査する

`tenkei lint --domain-design src` で以下の19規則を検査します。重大度が「無効」の5規則は、`tenkei.toml` で指定した場合だけ動きます。ファイル単体も指定できます。`--domain` と独立しているので、両方使う場合は `tenkei lint --domain src --domain-design src` と指定します。

| 規則名 | 重大度 | 検査内容 |
| --- | --- | --- |
| `domain-mutable-access` | エラー | プリミティブ型を直接包む newtype での `DerefMut`、`AsMut`、`BorrowMut` の実装や、プリミティブ型の可変参照を直接返す公開メソッド |
| `domain-impure` | エラー | 時計、乱数、環境変数、ファイル、通信、ID生成（`Uuid::new_v4` など）を扱う既知の関数の使用。`unwrap_or_else(Utc::now)` のように値として渡す場合や、`format!` などのマクロの引数も対象。`chrono::prelude::*` のようなグロブ import 経由の使用、引数のない `elapsed()`、標準入出力、`process::exit` も含む。検査対象に `elapsed` の定義がある場合、`elapsed()` は除く。`quote!` と `stringify!` の中は除く |
| `domain-mutation-before-error` | 警告 | `Result` を返し `&mut self` か `&self` を受け取るメソッドで、`self` を書き換えた後にエラーを返す経路がある。分岐、ループの次の周回、`let ... else`、`bail!`、`ensure!`、末尾の呼び出しをたどる。フィールドの標準コレクションへの `push` や `insert`、`get_mut`、`entry`、分割代入、`match` で借用した値への代入、`Mutex`、`RwLock`、`RefCell` のガード経由の変更も含む。検査対象にある、`self` やそのフィールドの別メソッド経由の書き換えも含む。エラーを返す分岐で同じフィールドを書き戻す場合と、その分岐だけで失敗を記録する場合は除く。失敗すると値ごと捨てられるメソッドも除く（下記） |
| `domain-unchecked-try-from` | 警告 | プリミティブ型を直接包む newtype の `TryFrom` か `FromStr` が、入力をそのまま `Ok(Self(value))` などで返す。`to_owned()` や `into()` で文字列の型だけを変える場合も含む。エラー型が `Infallible` か `!` の場合は除く |
| `domain-erased-error` | 警告 | 公開 API の戻り値で `anyhow::Result<T>`、`eyre::Result<T>`、`Result<T, Box<dyn Error>>` などを使い、具体的なエラー型を隠している |
| `domain-transition-bypass` | 警告 | 公開メソッドが現在の状態を調べずに、`self.state`、`self.status`、`self.phase` へ変数・列挙子・リテラル・構造体を直接代入する。`State::Paid(at)` のように値を持つ列挙子と、検査対象の enum を型とする `order_state` などのフィールドも対象。同じフィールドを条件や `match`、`assert!`、`debug_assert!` で調べた後の代入と、`self` のメソッドを `?` や条件で使った後の代入は除く |
| `domain-swappable-arguments` | 警告 | 公開関数やメソッドで隣り合う引数の型の表記が同じ。例は `from: AccountId, to: AccountId` |
| `domain-swapped-arguments` | 警告 | 検査対象の関数を呼ぶとき、同じ型の2つの引数の名前が仮引数と逆になっている。例は `fn transfer(from: Id, to: Id)` に対する `transfer(to, from)`。`left` と `right`、1文字の名前、数字を含む名前、`reverse` や `swap` などを名前に含む関数の中は除く。`r.to()` のようなゲッターや `as_str()` などの変換を通した引数も比べる。`Range { from: to, to: from }` のように、同じ型の2つのフィールドへ互いの名前のローカル変数を入れる構造体リテラルも対象 |
| `domain-validation-discarded` | 警告 | `validate()`、`validate_*`、`is_valid()` の結果を、文末のセミコロン、`let _ =`、`_` で始まる変数、`drop` で破棄する。`check`、`ensure`、`verify`、`authorize` で始まる関数は、検査対象にある定義が `bool` か `Result<()>` を返す場合に限る。`is_ok()`、`is_err()`、`ok()`、`err()` を経由した場合も対象 |
| `domain-optional-collection` | 警告 | 構造体や enum のフィールドに `Option<Vec<T>>` や `Option<HashMap<K, V>>` などがあり、未設定と空を区別する必要があるか確認したい場合 |
| `domain-untyped-event` | 警告 | `event_type`、`command_kind` などのフィールドや、名前が `Event` または `Command` で終わる型の `kind` などに文字列を使う |
| `domain-multiple-options` | 無効 | 同じ構造体に直接の `Option` フィールドが2つ以上ある |
| `domain-state-option` | 警告 | 検査対象の enum を型とする `state`、`status`、`phase` と、直接の `Option` フィールドが同じ構造体にある。`Closed` なのに終了日時がない、といった値を作れる。この規則が出る構造体に `domain-multiple-options` は出さない |
| `domain-public-field` | 無効 | 構造体のフィールドを公開している |
| `domain-primitive-alias` | 警告 | `type UserId = u64` のようにプリミティブ型やその参照に別名を付けている |
| `domain-primitive-argument` | 無効 | 公開関数の引数がプリミティブ型やその参照になっている |
| `domain-public-setter` | 無効 | `&mut self` を受け取る公開メソッドの名前が `set_` で始まる |
| `domain-string-error` | 警告 | 戻り値の `Result` のエラー型が `String` や `&str` になっている |
| `domain-async` | 無効 | 関数やメソッドが `async fn` で宣言されている |

公開範囲に `pub(crate)` なども含めます。構文による検査なので、例えば `domain-impure` は `use std::time::SystemTime as Clock` を経由した `Clock::now()` を検出できますが、外部関数の内部やレシーバーの型までは追跡しません。警告だけなら終了コードは `0` です。

例えば支払い処理で、検証が失敗しても注文が支払い済みのまま残る可能性があれば、状態を書き換える行に `domain-mutation-before-error` が出ます。

読み取りや集計のために関数の中で作った値は、エラーと一緒に捨てられるので、途中まで書き換わっていても問題になりません。`pub` でもトレイトの実装でもないメソッドで、検査対象にあるすべての呼び出しが次の両方を満たす場合は、`domain-mutation-before-error` を出しません。

- その関数で `T { .. }`、`T::new`、`T::default` から作った値に対して呼ぶ。または、同じ条件を満たすメソッドが `self` に対して呼ぶ。
- エラーを `?`、`return`、関数の末尾の式でそのまま返す。

読み込んだ値や引数で受け取った値に対する呼び出しが1つでもあれば警告します。`&mut` の借用、型引数、ほかの所有者と共有するロック（`Arc<Mutex<T>>` など）をフィールドに持つ型も、値を捨てた後に変更が残る可能性があるので対象外です。ほかのファイルからの呼び出しも確認できるように、クレートの `src` 全体を指定してください。

```rust
fn pay(&mut self, receipt: Receipt) -> Result<(), PaymentError> {
    self.state = State::Paid;
    receipt.validate()?;
    Ok(())
}
```

この例では `receipt.validate()?` を代入の前に移すと、検証に失敗したときに元の状態を保てます。`self.state = next_state()?` は右辺の成功後に代入されるため、この文だけでは警告しません。`self` の別メソッドでの変更は、その実装が検査対象のファイルにある場合だけ追跡します。`for_each`、`map`、`and_modify` に渡したクロージャは、借用した値を受け取る場合だけ追跡します。アトミック変数の更新は数えません。

### 状態を迂回する SQL の更新を検査する

Rust で遷移を検証しても、別のモジュールが `UPDATE orders SET state = 'shipped'` を実行すれば迂回できます。古い読み取り結果に基づく更新も防げません。状態を持つテーブルを `tenkei.toml` で宣言し、`tenkei lint --domain-persistence src` を実行します。

```toml
[lint.state-tables.orders]
writers = ["src/store/orders.rs"]
guards = ["state", "version"]
conflict-key = ["tenant_id", "id"]
```

| 規則名 | 重大度 | 検査内容 |
| --- | --- | --- |
| `domain-persistence-bypass` | エラー | `writers` 以外の場所にある更新や削除。`writers` には実行ディレクトリからの相対パスでファイルかディレクトリを指定する |
| `domain-unguarded-update` | エラー | `guards` のいずれかの列について、渡された値との比較が `WHERE` にない `UPDATE` と `DELETE`。`REPLACE`、`INSERT OR REPLACE`、`TRUNCATE` は比較できないため常に対象 |
| `domain-unchecked-update` | 警告 | `guards` をすべて比較する更新や削除を `execute`、`fetch_optional`、`fetch_all`、`query`、`query_opt`、`simple_query` で実行し、結果を捨てている。件数を返さない `execute_batch` と `batch_execute` は常に対象。0 件なら条件に合わず書き込まれていない |
| `domain-conflict-key` | エラー | `conflict-key` を設定した表で、`ON CONFLICT` の対象列が省略されているか、指定と異なる INSERT |

`guards` に遷移元の状態を入れると許可する遷移を絞れ、版を入れると古い要求を拒否できます。次の更新は `src/store/orders.rs` にあれば通ります。

```sql
UPDATE orders SET state = 'paid', version = version + 1
WHERE id = $1 AND state = 'draft' AND version = $2
```

たとえば `ON CONFLICT (tenant_id, id) DO NOTHING` と書くと、このキーの競合だけを処理できます。対象を省略すると、別の一意制約を追加したときに、その競合でも行を挿入せずに処理が進みます。任意の `conflict-key` を指定すると、`DO NOTHING` と `DO UPDATE` の両方で列名を順不同、大文字小文字を区別せずに比較します。制約名や式は列を特定できないため指摘します。DB の制約や部分インデックスの条件は確認しません。`ON CONFLICT` を使わない INSERT は対象外です。 複数の一意制約が同じ再試行を表す表では、並行 INSERT がどちらの制約にも抵触し得ます。すべての競合を無視できる場合に限り、`conflict-key = "any"` で対象を限定しない `ON CONFLICT DO NOTHING` を要求できます。

条件として数えるのは、`AND` で結ばれた `=`、`IN`、`IS NULL`、`IS NOT DISTINCT FROM` です。`OR` がある場合は、すべての選択肢で列を比較している必要があります。`CASE` の中の条件、否定した条件、同じテーブルから読み直した値との比較は数えません。SQL Server の角括弧で囲んだ名前と `UPDATE o SET ... FROM orders o` も認識します。`DO UPDATE` と `ON DUPLICATE KEY UPDATE` による upsert も更新として扱います。

対象は、マクロの引数を含む Rust の文字列リテラルに書かれた SQL です。実行時に埋め込むテーブル名、SQL ファイル、Diesel などのクエリビルダー、別のプログラムからの書き込みは検出しません。`MERGE` では、行を更新または削除する節ごとに、その節の条件か `ON` で `guards` を比較する必要があります。`UPDATE` と `SET` は同じリテラルにある必要があります。`WHERE` を実行時に連結する場合は、前半の文字列に指摘が出ます。MySQL の `#` コメントと、文字列内のバックスラッシュによるエスケープには対応していません。`domain-unchecked-update` は、ローカル変数と、検査対象にある定数に入れた SQL も追跡します。別のファイルの定数は、同じ名前で内容の異なる定義が複数あれば追跡しません。SQL の配列を回すループと、後で1回だけ使われて件数を捨てる実行結果も追跡します。`changes()` や `affected_rows()` を呼ぶ関数は報告しません。受け取った件数の扱いや、競合後に判定をやり直しているかまでは分かりません。DB の制約と権限で実際に防ぎ、[競合する更新の再生](crates/tenkei-refine/db/README.md)も併用してください。

### 失敗しない Rust のオラクルを検出する

`conformance::replay`、`conformance::check`、`campaign::evaluate`、`campaign::verify_determinism`、`isolation::audit` は、実装が法則に違反しても `Ok` を返します。違反は戻り値のレポートに入っています。`tenkei lint --oracle tests/stock.rs` は、その値を捨てる、`is_ok()` だけを確認する、`Err` だけを処理する、`histories` や `reach` などの件数だけを読む、のいずれかに当たるテストを `unread-report`（エラー）として報告します。

```rust
assert!(replay(law, histories, &[], driver).is_ok()); // ドライバーが動けば常に成功する
assert!(replay(law, histories, &[], driver)?.passed());
```

`campaign::run_campaign`、`calibrate`、`replay`、`tenkei::compare` は、違反をエラーとして返します。テストがこのエラーを `let _ =`、`drop`、`.ok()` で捨てる場合も、同じ規則で報告します。

import、ローカル変数、同じモジュールにあってこれらの値を返す関数を追跡します。レポートを別の関数へ渡した後は追跡しません。

`--oracle` は次の問題も報告します。`oracle_test!` の中も対象です。

| 規則名 | 問題 |
| --- | --- |
| `no-disabled` | テストに `#[ignore]` がある、`cfg` がテスト時に必ず偽になる、または最初の検査より前に `return` する |
| `no-unit-test` | 失敗しうる文がテストに1つもない、または唯一の検査が同じ値どうしの比較である |
| `oracle-property-only` | キャンペーンを使わず、`proptest!`、`quickcheck`、`bolero`、`arbtest`、`test_strategy` を直接使っている |
| `replayable-seed` | `HistoryRoute::FixedSeed` のシードを時計、プロセス ID、乱数から作っている |
| `no-oracle-disable` | `#[allow(tenkei::..)]` や `#[expect(tenkei::..)]` で規則を無効にしようとしている |

### Clippy で補える検査

Clippy の [制限ルール一覧](https://clippy.rust-lang.org/stable/index.html) から必要なものだけを選べます。以下はドメイン用ライブラリでの例です。これらは Tenkei のオプションから自動で有効にはなりません。

```sh
cargo clippy --lib -- \
  -D clippy::unwrap_used -D clippy::expect_used -D clippy::panic -D clippy::unreachable \
  -D clippy::result_unit_err -W clippy::struct_excessive_bools \
  -W clippy::fn_params_excessive_bools -W clippy::disallowed_types
```

`clippy.toml` では `bool` の許容数や禁止型を指定できます。禁止型は検査対象全体に適用されます。

```toml
max-struct-bools = 0
max-fn-params-bools = 0
disallowed-types = ["f32", "f64", "std::cell::RefCell", "std::sync::Mutex"]
```

### Rust の lint の重大度を設定する

`tenkei lint` の実行ディレクトリにある `tenkei.toml` で、規則ごとに重大度を指定できます。対象は従来どおり CLI オプションで選びます。例えば次の設定で `tenkei lint --domain-design src` を実行すると、検証結果の破棄で終了コードが `1` になり、同じ型の引数に関する警告は出ません。

```toml
[lint.rules]
domain-validation-discarded = "deny"
domain-impure = "warn"
domain-swappable-arguments = "off"
unknown-rule = "deny"
unused-ignore = "warn"
```

`deny` はエラー、`warn` は警告、`off` は無効です。省略した規則には既定値を使います。設定に未知の規則名や無効な重大度がある場合は終了コード `2` で設定エラーを返します。既存の `pure-model` や `no-disabled` などにも適用できます。

次の6規則は、データ転送用の型やアプリケーション層の通常のコードにも多く一致するため、既定で無効です。ドメイン型だけを置く crate で有効にしてください。

```toml
[lint.rules]
domain-async = "warn"
domain-multiple-options = "warn"
domain-primitive = "warn"
domain-primitive-argument = "warn"
domain-public-field = "warn"
domain-public-setter = "warn"
```

### Rust の lint をコメントで除外する

Tenkei の診断の行の直前に、独立した行で `// tenkei-ignore 規則名` を書きます。対象は直後の1行の指定規則だけです。規則名の後に理由を添えられます。Tenkei の既存の Rust lint にも使えます。単独で実行した Clippy には適用されません。

規則名が不明または空なら `unknown-rule`、実行対象の規則で直後の行に指摘がなければ `unused-ignore` がコメントの行に出ます。どちらも既定では警告です。複数の検査対象を指定した場合は、結果をまとめてから判定します。未選択の規則や `off` の規則は未使用の判定から除きます。`--domain-clippy` 単体では、Clippy が対象の指摘を返したファイルだけでコメントを検査します。

```rust
struct Draft {
    // tenkei-ignore domain-optional-collection 未設定と空を区別する
    tags: Option<Vec<Tag>>,
    title: Title,
}
```

```toml
[dependencies]
# tenkei-ignore domain-dependency 共有の識別子型のみ利用する
shared-id = { workspace = true }
```

### 非同期ドライバーと再現性

Rust では同期版と同じモデルを、`evaluate_async`、`run_campaign_async`、`calibrate_async`、`shrink_async`、`replay_async` に渡せます。ドライバーの初期化と操作を待機します。モデルにも外部実行が必要な場合は `evaluate_with_async_model`、`shrink_with_async_model` などを使います。関数を呼び出すアプリが async ランタイムを用意します。

`verify_determinism` と `verify_determinism_async` は同じ履歴を新しいドライバーで二度実行し、モデルの計画、各操作の観測値、到達の記録を比較します。後続操作の異常終了で、先に検出された仕様違反を上書きしません。 [非同期ドライバーの実行例](tests/async_campaign.rs)

### 仮想時計で Rust の Future を駆動する

`tenkei::runtime::Runtime` にローカル Future を登録します。`Clock::sleep` で指定した時刻まで待機し、`Clock::deliver` でテスト用の応答を仮想時刻で届けます。`run_ready` は時刻を固定し、`run_until` は指定時刻まで進め、`run` は次の待機期限に自動で進みます。各実行にはターンの上限を渡します。同時刻の応答は `TieBreak::Seeded` で順序を変え、同じシードで再現できます。時計を注入した箇所が制御の対象です。 [Todo の非同期実行例](tests/runtime.rs)

### TypeScript のタイマーを仮想時刻で進める

[withOracleClock](ts/clock.ts) の実行中は、その実行環境の `Date`、`setTimeout`、`setInterval` が仮想時刻を使います。[Todo の TypeScript ドライバー](examples/campaign.ts) でも、操作ごとの通常のタイマーをこのスコープで進めています。

```ts
const result = await withOracleClock(
  () => campaign.evaluate("todo.unique_ids", history),
  { now: 0, maxTimers: 100 },
);
```

タイマーの実行回数が上限に達すると `OracleClockLimitError` を投げ、終了時に元の API を復元します。同じ実行環境では時計のスコープを重ねず、別の履歴には必要に応じて新しいスコープを使います。ネットワークなどの実 I/O を待つ Promise は、ホスト側で動き続けます。仮想タイマーがない待機にも上限を設定する場合は `maxIdleTurns` を指定します。時計を変更せずに Promise の決着だけを確かめる場合は `withinTurns` を使えます。

### I/O の完了順を履歴に含める

Rust の `tenkei::runtime::QueueSchedule` と TypeScript の `createQueueSchedule` には、キューを選ぶ整数の配列を渡せます。選択値を待機中のキュー数で割った余りでキューを選び、各キューの先頭から応答を解放します。選択値を使い切った後は登録順に戻ります。配列を操作列と一緒に記録すれば、同じキュー選択を再生できます。

Rust で順序を自動探索する場合は、[在庫表示の例](examples/queue_exploration.rs) を実行します。

```sh
cargo run --locked --example queue_exploration
```

`tenkei::runtime::explore_queues(max_runs, run)` は最初に登録順で実行し、各時点で応答を解放できるキューを数えます。キュー内の FIFO を保ちながら、まだ試していない順序を深さ優先で探索します。実行中に追加・取消した要求も対象です。毎回アプリと `Runtime` を作り直し、`run` から `Ok(runtime.run_queued(schedule, turn_limit))` または業務ルール違反を表す `Err` を返します。

在庫表示の例では、予約の成功後に古い照会結果が届くと在庫が復活します。`QueueSchedule::new(vec![1, 0])` でこの順序を再現できます。更新番号を確認する実装は両方の順序で売り切れを維持します。

- 成功時は探索した実行数を返します。キューが空でもアプリを1回実行します。
- `QueueStop::Violation` は観測した違反です。`failure.choices` を再生し、`failure.released` と実際の業務結果を照合します。
- `QueueStop::RunLimit` は未探索の順序が残ることを示します。`choices` は次に試す選択列の先頭部分です。`QueueStop::Incomplete` はターン上限、停止、未解放の要求などを示します。
- `QueueStop::Diverged` は再実行時に同じ選択をたどる途中でキューの先頭情報が変わった場合のエラーです。キュー名と先頭のラベルの指紋を比較します。アプリの内部状態の一致は保証しません。

対象は明示的に登録した応答の解放順です。外部からの起床や OS のスレッド実行順は制御できません。探索中の書き込み先も実行ごとに分離してください。

Rust では `Runtime::run_queued` で登録済みの Future とキューをターンの上限まで進めます。TypeScript では [createQueueSchedule](ts/queue.ts) に初期化済みの Wasm を渡します。次の例では、アプリの応答を Promise として登録し、スケジュールから呼び出し元に渡す順序を制御します。

```ts
const schedule = createQueueSchedule(wasm, [1, 0]);
const save = schedule.schedule(store.save(item), "save", "store");
const notify = schedule.schedule(transport.notify(item), "notify", "transport");
await schedule.waitIdle(20);
const responses = await Promise.all([save.promise, notify.promise]);
```

キューは注入した応答を呼び出し元に公開する時点を制御します。ホスト側の通信の完了を待つ場合は、解放後も各応答の Promise を待ちます。 [Rust のキュー検証](tests/runtime.rs)

### TypeScript の fetch を記録済みの応答で試す

[withOracleFetch](ts/fetch.ts) で、スコープ内のグローバル `fetch` にテスト用の応答を返せます。通常の `Request` や `AbortSignal` を使うドライバーをそのまま呼び出せます。先に操作を始めてから、Wasm のキューを進めます。

```ts
await withOracleFetch(wasm, {
  choices: [0],
  fixtures: [
    { request: { url: "https://todo.example.test/items" }, response: { body: "[]" } },
  ],
}, async (replay) => {
  const pending = fetch("https://todo.example.test/items");
  await replay.waitIdle(20);
  const records = await (await pending).json();
  replay.assertConsumed();
  console.log(records);
});
```

URL とメソッド、本文の UTF-8 バイト列で対応を決めます。ヘッダーを指定したフィクスチャはヘッダーも照合します。対応するデータのない要求にはエラーを返し、実ネットワークへ送信しません。スコープが終了すると元の `fetch` が復元されます。事前に取得した `fetch` 関数や別の HTTP クライアントには、それぞれのテスト用ドライバーを接続します。 [Wasm の実行例](ts/fetch.test.ts)

### 変異検査の証拠を再利用する

同じチェックアウトで再検査する場合は、任意でキャッシュを使えます。出力ディレクトリには毎回新しいパスを指定します。

```sh
cargo run --locked -- gap --file src/itf.rs --cache target/gap-cache --output target/gap-first
cargo run --locked -- gap --file src/itf.rs --cache target/gap-cache --output target/gap-second
cargo run --locked -- gap --file src/itf.rs --cache target/gap-cache --audit-reuse --output target/gap-audit
```

2回目は入力と証拠が一致すれば `cache: "hit"` を返し、`report_dir` は初回のレポートを指します。監査ではキャッシュに一致しても全変異を再検査し、変異の結果と法則違反の証拠を比較します。差があれば `audit_mismatch` と終了コード `2` を返します。元の証拠は残し、その入力の組み合わせでは以降のキャッシュ再利用を止めます。次の実行は `cache: "quarantined"` を返して新しく検査します。

キャッシュは `Cargo.lock` のある Git チェックアウトを対象にします。Git が無視する入力や外部ファイルをテストが使う場合は、`--cache-input <path>` を繰り返して指定します。時刻やネットワーク越しの状態がテスト結果を変える場合は、キャッシュを使わずに検査します。キャッシュとレポートのディレクトリは Git の対象外に置きます。

`--cache-mode mutant` を指定すると変異ごとに証拠を保存します。検査するファイルを増やした場合も、チェックアウトと実行入力が同じであれば重複する変異の結果を再利用します。新しい変異は実行します。監査は `--audit-reuse` で全件、`--audit-sample 20 --audit-seed 13` で再利用候補の20%を再実行します。抽出数の端数は切り上げます。

```sh
cargo run --locked -- gap --file src/itf.rs \
  --cache target/mutant-cache --cache-mode mutant --output target/mutants-first
cargo run --locked -- gap --file src/itf.rs --file src/probe.rs \
  --cache target/mutant-cache --cache-mode mutant --output target/mutants-expanded
cargo run --locked -- gap --file src/itf.rs --file src/probe.rs \
  --cache target/mutant-cache --cache-mode mutant --audit-sample 20 --audit-seed 13 \
  --output target/mutants-audit
```

変異ごとのログは各結果の `report_dir` から、再利用数と監査結果は `mutant_cache` から確認できます。集計を新規の出力先の `report.json` に保存します。監査で不一致になった変異は以降の再利用から外します。検査対象を変えても実行条件をそろえるため、変異のテストは Cargo ワークスペース全体を対象に実行します。

### ローカルの変異検査デーモンを使う

macOS と Linux では Unix ソケットを使って、同じ作業ディレクトリから変異検査を繰り返せます。ソケットの親には自分だけがアクセスできる場所を用意します。

```sh
cargo build --locked
mkdir -m 700 target/tenkei-daemon
target/debug/tenkei daemon serve --socket target/tenkei-daemon/oracle.sock
```

別の端末から状態を確認し、検査を送ります。

```sh
target/debug/tenkei daemon status --socket target/tenkei-daemon/oracle.sock
target/debug/tenkei daemon check --socket target/tenkei-daemon/oracle.sock -- \
  --file src/itf.rs --cache target/gap-cache --output target/gap-via-daemon
target/debug/tenkei daemon stop --socket target/tenkei-daemon/oracle.sock
```

作業ディレクトリと環境変数は `serve` を起動した端末の設定を使います。検査は一度に一件実行します。実行中も `status` で状態を確認できます。`stop` は検査が終わってから送ります。異常終了後にソケットが残った場合は、新しいソケットパスで起動できます。

`daemon check` に `--watch` を付けると、実行中のデーモンから生存通知を受け取ります。通知を受け取れない状態が60秒続くとクライアントはエラー終了します。接続が切れた場合、デーモンは該当する検査のプロセスグループに中断を通知します。別のプロセスグループを作る子プロセスは、各ランナーの中断処理に従います。

```sh
target/debug/tenkei daemon check --socket target/tenkei-daemon/oracle.sock --watch -- \
  --file src/itf.rs --output target/gap-watched
```
