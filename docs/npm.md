# npm 版 Tenkei でアプリを検証する

Node.js 24 以上と npm を使う。配布用の `.tgz` には Wasm を含めている。インストール先での Rust ビルドは不要。

## Tenkei と Quint を組み合わせる

空の作業ディレクトリに配布用アーカイブを置き、Node.js 24 以上で実行する。

```sh
npm init -y
npm install --save-dev ./tenkei-0.1.0.tgz
./node_modules/.bin/tenkei init orders
cd orders
npm install --save-dev ../tenkei-0.1.0.tgz
npm run verify:oracles
ORACLE_SEED=42 ORACLE_PATH=0 ORACLE_PROPERTY=stock.unknown \
  ORACLE_UNIT='random seed: generated' npm run oracle:replay
```

`stock.oracle.test.js` には 2 つの法則がある。`stock.no_oversell` は Quint が生成した予約履歴を Wasm で照合し、`stock.unknown` は Tenkei がシードから生成した未知のコマンドで在庫が減らないことを検査する。失敗時の再生には出力されたシード、パス、法則、実行単位を使う。`tenkei oracle-gaps` と `tenkei oracle-replay` は Tenkei に同梱される。スターターの依存は Tenkei だけで、Node.js の標準テストランナーを使う。変異検査は終了コードに加えて `gaps/summary.md` の検出漏れや暫定結果を確認する。

## 先頭の履歴を再検査する

通常実行で `oracleProperty({ ...options, repeatFirst: 3 })` と指定すると、訪問順の先頭 3 件を各 1 回追加で実行する。既定は 1。正の安全な整数を指定する。固定履歴や構築履歴も含めて数えるため、生成履歴だけを対象にする設定ではない。外部に書き込むドライバーは毎回状態を初期化する。

`--strict` はすべての履歴を再検査する。パスを指定した再生は 1 回だけ実行する。非決定性を再確認するには同じシードと設定で通常実行する。

## ローカルと CI で同じ検査を実行する

`npm run verify:oracles` は `tenkei verify-laws --strict --gaps` を実行する。法則が最後まで実行されたことを確認し、到達必須状態、観測したチェックポイント、校正、対象ファイル、試行回数、Quint 仕様ファイルのハッシュを `laws.json` と照合する。strict モードではシード 42 で各履歴を 2 回ずつ、別プロセス 2 つで計 4 回実行する。実際の書き込みも繰り返すので、履歴ごとに独立した環境を用意する。

```sh
./node_modules/.bin/tenkei verify-laws --strict --gaps --base origin/main --report verification.json
./node_modules/.bin/tenkei verify-laws --strict --gaps --previous verification.json --json
```

CI ではマージ先のコミットを取得し、`--base` にその SHA を渡す。初回は `verify-laws --update` で作成したマニフェストをレビューし、コミットする。導入後は法則とマニフェストを同時に弱めても、マージ先との差分検査が失敗する。意図的な変更なら根拠と差分をレビューしてから、管理者が制御する CI で `--approve <digest>` を指定する。ダイジェストは変更を識別する。承認者の制限には CI の権限設定が必要になる。検証ロジックや CI 自体の書き換えは別途レビューする。

`--require quint` は法則の `invariants` と `modelCheck` に従って有界検査を実行する。`--require anneal` や `--require kani` は検証結果がなければ失敗する。レポートの `unverified` と各証明の対象を確認する。回帰入力が 0 件なら回帰検査は未実行となる。

失敗時は `.tenkei/cases/` に保存された JSON を `tenkei replay-case <file>` で再生する。元の違反が再現すると終了コード 1、修正後の成功は 0、別の違反や入力エラーは 2 となる。機密情報を確認してから `tenkei promote <file>` を実行し、生成された `regressions/` のファイルをコミットする。以降は生成器を変更しても縮小済みの入力を検査する。保存対象は JSON で値を失わずに表現できる履歴に限る。外部 I/O は別に記録する。

元の入力または縮小後の入力に共有参照、循環、列挙可能なアクセサーがある場合は JSON 保存を見送る。参照関係が失われたり、getter が再評価されたりするため、プリミティブ値を返す getter も対象になる。同じ生成器で表示されたシードとパスを使って再生する。再生成した入力がこの条件に当てはまる場合、`--expect-case` は実行前に拒否する。

シードと縮小パスが今も保存時の入力を選ぶか確認するには、失敗時の環境変数を設定し、`tenkei oracle-replay --expect-case <case.json> <test-file>` を実行する。ファイル、法則 ID、縮小後の入力が異なればドライバーを実行せず失敗する。[使い方と制限](../benchmarks/oracles/replay.md#保存した入力と照合する)を参照。

縮小前の入力だけを再生するには `tenkei oracle-replay --root <test-file>` を使う。[対象のパスと制限](../benchmarks/oracles/replay.md#縮小前の入力を再生する)を確認する。

`fastCheckCampaign` の縮小パスでは、`tenkei oracle-replay --siblings 1 <test-file>` で直後の候補も試せる。既定は指定入力だけ。上限まで成功し、次の候補があれば CLI に再開用のパスを表示する。追加探索はドライバーを再実行するため、副作用のある処理は隔離する。[指定方法と制限](../benchmarks/oracles/replay.md#後続候補の探索)を参照。

## Quint と実装の状態・遷移を照合する

生成したプロジェクトの `npm run conform` は保存済みの ITF をオフラインで再生します。履歴ごとに `createDriver()` で実装を作り直すか、デフォルトのドライバーで初期コマンドを受けたときに状態をリセットしてください。

```sh
./node_modules/.bin/tenkei conform stock.no_oversell driver.js --spec stock.qnt \
  --step reserve --max-steps 3 --samples 4 --seed 42 --invariant noOversell
```

この例では Quint、Java 21、ネイティブ CLI のパスを指定した `TENKEI_NATIVE` を使います。不変条件に違反した場合は反例を実装に渡し、検査を通過した場合は指定したシードで履歴を生成します。保存済みの違反レポートには `--counterexample model.json` を使えます。

`--view` を付けると、JSON を出力した後に [Fukan](https://github.com/bokuweb/fukan) で最初の不一致を開きます。`--spec` で生成した履歴や反例も表示できます。準備は [README](../README.md#see-where-a-history-diverged) を参照してください。

すべての状態で実行できる決定的な操作なら、ビルド済みのリポジトリで次のように操作順を列挙できます。

```sh
node npm/cli.js conform quantity examples/oracles/inventory.mjs \
  --spec examples/oracles/inventory.qnt --main inventory \
  --action reserve --action release --max-steps 3
```

この例では全8履歴で2状態、自己遷移を含む4遷移を照合します。深さは1〜64、履歴数の上限は既定で256件です。`--limit` で4096件まで指定でき、上限を超えると実行前に失敗します。内部の非決定的な選択や観測できない状態は網羅性の対象外です。

`--trace` で実行する履歴に加え、`--reference` で実行せずにカバレッジを要求する ITF を複数指定できます。初期観測を状態に含め、直前の観測・コマンド・次の観測を遷移として数えます。各履歴で最初の不一致までの一致分を集計します。終了コードは一致で 0、不足・不一致・不変条件違反で 1、入力やツールのエラーで 2 です。

CI では `quintChecks` を登録し、`verify-laws --strict --require conformance` で照合の証跡を必須にできます。モデル検査の証跡も必要な場合は `--require quint` も指定してください。

## 変異検査とキャッシュ

通常の Node.js テストも変異検査に使える。たとえば次のコマンドは、価格計算を変えたときにテストが同じ失敗を 2 回報告するか調べる。

```sh
tenkei oracle-gaps --ordinary --test price.test.js --source price.js --seed 42
```

テストファイルと変異は並列に実行する。同時に動く数は CPU 数から 2 を引いた値で、2 から 16 の範囲に収める。変更するには `--contexts <n>` を指定する。同じテストファイルの実行が重なることもあるので、固定のポート、ファイル、データベースを使うテストでは `--contexts 1` を指定する。指定しないと、衝突による失敗を変異の検出と誤ることがある。

結果は保存し、実行が読んだものが変わらない限り次の検査で再利用する。毎回実行するには `--no-store` を指定する。`node:fs` で直接読むファイルは、リポジトリ外でも自動で照合する。テストが起動した Node.js の子プロセスと Worker の読み取りも記録し、変異もそこに適用する。Node.js 以外のプロセスやネイティブモジュールが読むリポジトリ外や `target` 内のファイルは検出できないので、`--input ../policy.json` のように個別に指定する。時刻や通信の結果に依存するテストの変化も検出しない。`--audit-reuse 1` は再利用対象を全件検査する。不一致があれば暫定結果を保存して終了コード 2 を返す。Unix の `--daemon` は Wasm とソース解析結果を保持する。テストは個別の子プロセスで実行する。解析プロセスは `tenkei oracle-gaps --stop-daemon` または 60 秒間の待機で終了する。独自の環境変数名を使う場合は `configureOracles({ envPrefix: "SHOP" })` に合わせ、`oracle-gaps` と `oracle-replay` に `--env-prefix SHOP` を指定する。

`--seed` を省くと、再利用が有効なときはシード 1、`--no-store` ではランダムなシードを使う。`--seed` を指定しない検査では、ランダムな履歴だけが見つけた変異を `random-only-kill` と表示し、検出に数えない。その履歴を固定履歴に加えれば検出になる。

結果はユーザーのキャッシュ（`$XDG_CACHE_HOME` または `~/.cache`、Windows は `%LOCALAPPDATA%`）の `tenkei/gaps` に保存する。同じマシンの worktree やクローンは、実行が読んだファイル、パッケージの中身、環境変数が同じなら結果を共有する。Node.js 以外のプロセスやネイティブモジュールを使う実行は、リポジトリの全ファイルが同じ場合だけ再利用する。14 日使わなかった結果と、最近使った 64 組を超える結果は削除する。Git 管理外のパッケージは場所ごとに分ける。

セッションごとに変わる `SHLVL`、`OLDPWD`、`CLAUDE_CODE_*` などは、結果を再利用するテストの環境から取り除く。テストがすべての環境変数を列挙すると、どれが変わっても再実行になる。その場合は `--drop-env "AGENT_*"` のように指定する。指定した変数はテストから読めなくなる。

`gaps/summary.md` は検出漏れを関数ごとにまとめ、理由と次に書くテストを示す。理由は `results.json` の `class` にも入る。

| 理由 | 意味 |
| --- | --- |
| `unreached` | その行を実行するオラクルがない |
| `branch-never-taken` | 条件が一方の値にしかならなかった |
| `not-infected` | 比較演算子を変えても、どの履歴でも結果が同じだった。実際の値も示す |
| `not-observed` | 値は変わったが、観測には現れなかった |
| `not-judged` | 観測は変わったが、どの法則も違反としなかった |
| `extra-work` | 観測は同じで、処理の回数だけが増えた。宣言すれば検出できる `work` の比率を示す |
| `indeterminate` | 到達したどの法則も、観測が変異なしでも実行ごとに違う |
| `dead-code`、`outside-annotation` | どの入力でも、または型注釈の範囲の入力では違いが出ない |
| `crashed`、`setup-error`、`framework-error` | 法則が判定する前に、コードの例外、読み込みの失敗、モデルや設定の誤りで終わった |
| `blocked` | 変異を判定できる法則が、変異なしでも失敗している |
| `agreement-only-kill` | 到達の予測だけが食い違い、値の誤りは確認していない |

パッケージに `tsconfig.json` と TypeScript があれば、テストファイルの型エラーと、どのプロジェクトにも含まれないテストファイルも表示する。表示だけで、検査は止めない。

時間のかかる検査は `tenkei oracle-gaps start [検査の引数]` でバックグラウンド実行できる。表示されたログと pid を `tenkei oracle-gaps watch --log <path> --pid <n>` に渡すと、ベースラインの失敗、検出漏れ、完了の行が出るまで待つ。読んだ位置は `<log>.cursor` に残る。`done` を書かずに終了した実行は終了コード 1 になる。`tenkei oracle-gaps stop --log <path>` は実行と子プロセスを終了する。解析デーモンは残る。

Quint 0.33.1 を PATH に追加し、Java 21 を用意して、`TENKEI_NATIVE` にネイティブ版 Tenkei の絶対パスを設定する。`npm run --silent verify:model >model.json` は予約を 3 回まで調べる。違反時は `./node_modules/.bin/tenkei replay-counterexample stock.no_oversell model.json driver.js` で反例と実装を比較する。一致しても仕様の違反は残る。Anneal も準備すると `npm run verify` でモデル検査、上記の法則と変異の検査、Rust の履歴照合と直接証明を順に実行できる。

`npm run test:record` は Quint の履歴を実行し、観測値が一致しなかった場合やドライバーが例外を投げた場合に `.tenkei/failures/` に記録を残す。対象の JSON ファイルを指定して `./node_modules/.bin/tenkei offline <記録ファイル> driver.js` を実行する。修正前は同じ不一致や例外が再現し、修正後は同じ履歴で成功することを確認する。[既存のテストへの組み込み](io.md#oracles-で失敗した履歴を記録する)も参照。

macOS または Linux で Rust を用意して `npm run test:rust` を実行すると、予約履歴の検査に `stock.rs` を使う。未知のコマンドの検査は引き続き JavaScript に対して行う。x86-64 Linux で [Anneal を準備](../README.md#run-the-combined-stock-example)し、`TENKEI_NATIVE=/絶対パス/target/debug/tenkei npm run prove` を実行すると、`stock.rs` が使う `proof/lib.rs` をクレートとして直接証明する。対象はこの判定関数で、コマンドの変換や JavaScript は含まない。

使い捨てのコピーで `proof/lib.rs` の `in_stock && !already_reserved` を `in_stock` に変える。在庫が残っていて同じ注文がすでに予約済みという組み合わせは在庫 1 個の履歴には現れず、`test:rust` は通る。Lean の仕様はこの組み合わせも含めて検証するため `prove` は失敗する。

## 在庫予約のサンプルを動かす

配布用の `tenkei-0.1.0.tgz` を空のディレクトリに置く。手元で作る場合は末尾のビルド手順を使う。

```sh
npm init -y
npm install --save-dev ./tenkei-0.1.0.tgz
./node_modules/.bin/tenkei init stock
cd stock
npm install --save-dev ../tenkei-0.1.0.tgz
npm run replay
```

`init` は新しいディレクトリを作る。既存のディレクトリを指定すると終了コード 2 を返す。Rust 版の CLI も同じ名前なので、この例では npm がインストールした実行ファイルを指定している。

在庫 1 に対して 2 回予約すると、最初の予約だけが成立する。出力は `verified 2 steps (stock.no_oversell)` になる。初期化も比較するが、操作数には含めない。

`driver.js` の `remaining > 0` を `remaining >= 0` に変更して、もう一度 `npm run replay` を実行する。2 回目の予約が成立すると、終了コード 1 と次の差分が返る。

```json
{"law":"stock.no_oversell","step":2,"path":"/accepted","expected":false,"actual":true}
```

変更を戻して次に進む。

## 仕様とアプリを差し替える

```sh
npm install --save-dev --save-exact @informalsystems/quint@0.33.1
npm run test:quint
```

初回に Quint が GitHub Releases から評価器をダウンロードする場合がある。

1. `stock.qnt` の `command` に操作を、`observation` に期待する結果を記録する。初期状態にも両方を置く。
2. `driver.js` のデフォルトエクスポートで操作を受け取り、実装から読み取った JSON 値またはその Promise を返す。テスト専用のデータを用意し、初期操作で状態をリセットする。
3. `npm run test:quint` で現在の仕様を実行する。`npm test` は保存済みの ITF を使う。
4. `npm run replay` には固定の `stock.itf.json` を使う。期待値を意図的に変更したときは、次のコマンドで更新し、差分を確認する。

```sh
./node_modules/.bin/quint test stock.qnt --match='^reserveTest$' --seed=1 --out-itf=stock.itf.json
npm run replay
```

`check` と `replay` は一致時に 0、不一致時に 1、入力または実行のエラー時に 2 を返す。ドライバーは現在の Node.js プロセスで実行されるため、自分で管理するコードだけを指定する。

## Node.js とブラウザーから呼び出す

```js
import { loadTenkei, replay } from "tenkei";
import drive from "./driver.js";

export async function verify(source) {
  const result = await replay(await loadTenkei(), "stock.no_oversell", source, drive);
  if (result.mismatch) throw new Error(JSON.stringify(result.mismatch));
  return result.steps;
}
```

`source` には ITF ファイルの本文を渡す。Node.js は同梱の Wasm をファイルから読み込む。Vite でブラウザー向けにビルドする場合は Wasm をアセットとして配信する。独自の配信先を使う場合は `tenkei/browser` から `loadTenkei` をインポートし、初回呼び出しに Wasm の URL を渡す。配信用のバイナリは `tenkei/tenkei_bg.wasm` から取得できる。

- `tenkei` は再生、反例の再生、キャンペーン、プローブ、キュー、fetch 制御、変異計測を提供する。
- `tenkei/campaign` から履歴、モデル、ドライバー、違反を表す型をインポートできる。
- Node.js 専用の `tenkei/quint` は Quint の実行、`tenkei/data` は JavaScript 固有の値の変換を扱う。
- `verifyQuint` を使う場合は Rust 版 CLI を別途インストールし、`tenkei` オプションに実行ファイルの絶対パスを指定する。

## リポジトリから配布物を作る

Rust、Cargo、Node.js 24 以上を用意して、リポジトリのルートで実行する。

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.128 --locked
npm ci --ignore-scripts
npm run npm:smoke -- --browser
mkdir -p target/packages
npm pack --pack-destination target/packages
```

ブラウザー検査には Chrome が必要になる。必要に応じて `CHROME_BIN` で実行ファイルを指定する。`npm run npm:smoke` だけなら Chrome は不要。検査では npm のキャッシュを空にした一時ディレクトリに配布物をオフラインでインストールし、CLI、型定義、意図的な不具合の検出を確認する。

## 観測値を照合する

`tenkei/oracles` で各操作の結果を `observe(String(step), value)` として順番に記録する。ステップ 0 は初期状態。モデルは ITF から取り出した期待値の配列を返す。`oracleProperty` の `check` から `tenkei` が公開する `traceVerdict` を呼ぶ。

```ts
import { loadTenkei, traceVerdict, type Json } from "tenkei";
import type { Observation } from "tenkei/oracles";

const bindings = await loadTenkei();
const check = (_history: unknown, observations: readonly Observation[], expected: Json[]) =>
  traceVerdict(bindings, "stock.no_oversell", expected, observations);
```

到達報告用の `reach` はステップ番号から除く。重複や欠番、`undefined` の応答は違反として返す。通常の JSON 以外を比較する場合は [比較用エンコーダー](tanstack-compatibility.md) を使う。仮想時計が必要な場合は `tenkei/clock` から `withOracleClock` を読み込む。
