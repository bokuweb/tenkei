# Rust で Tenkei を使う

安定版 Rust と Cargo を用意する。この手順ではリポジトリのソースから CLI とライブラリを使う。npm の CLI と同名なので、実行ファイルのパスを指定する。

## 最初のプロジェクトを作る

リポジトリのルートから実行する。既存のディレクトリを指定すると初期化は失敗する。

```sh
cargo build --locked --bin tenkei
target/debug/tenkei init target/my-stock --path .
cargo run --manifest-path target/my-stock/Cargo.toml
```

`stock.no_oversell passed (3 observations)` と表示される。アプリは初期状態、最後の在庫の予約、売り切れ後の予約の順に観測する。固定トレースには Quint の実行結果を同梱している。

`cargo test --manifest-path target/my-stock/Cargo.toml --locked saved_history` でも同じ履歴を検証できる。保存済み履歴だけを使う場合は Node.js と Quint は不要。既存のクレートでは [Rust の統合テスト例](../README.md#use-tenkei-in-an-existing-crate) を参考に、履歴ごとに新しいドライバーを作り、`tenkei::conformance::replay` の結果に対して `report.passed()` を確認する。

仕様から再検証する場合は Node.js 24 以上を用意し、次を実行する。

```sh
npm ci --ignore-scripts
export PATH="$PWD/node_modules/.bin:$PATH"
cargo test --manifest-path target/my-stock/Cargo.toml
```

1. `target/my-stock/src/main.rs` の `remaining > 0` を `remaining >= 0` に変更する。
2. 同じ `cargo test` を実行する。ステップ 2 の `/accepted` が期待値 `false`、実測値 `true` で失敗する。
3. 条件を戻し、テストが通ることを確認する。
4. `stock.qnt` と Rust の実装を自分の業務ルールに合わせて変更する。固定トレースを更新するときは生成先のアプリに移動し、次を実行する。

```sh
quint test stock.qnt --match='^reserveTest$' --seed=1 --out-itf=stock.itf.json
cargo run
```

## 別プロセスの実装を検証する

`tenkei check` は指定した実行ファイルを起動し、正規化した操作だけを JSON 配列で標準入力に渡す。実装は操作直後の観測値を同じ順番の JSON 配列で標準出力に書き、終了コード 0 で終える。ログは標準エラーに書く。テスト環境で信頼できる実行ファイルを使う。

複数の保存履歴を検証するときは `target/debug/tenkei conform stock.no_oversell --trace first.itf.json --trace second.itf.json --reference required.itf.json -- ./driver` を使う。各履歴を別プロセスで実行し、参照用の履歴は必要な状態と遷移の集計にだけ使う。不一致またはカバレッジ不足で終了コード 1、入力やドライバーのエラーで 2 を返す。

結果を画面で確認するには `--view` を `--` の前に付ける。JSON を出力した後、[Fukan](https://github.com/bokuweb/fukan) が最初の不一致を開く。Ctrl+C で閉じても、終了コードは照合の結果のまま変わらない。準備は [README](../README.md#see-where-a-history-diverged) を参照。

### Cargo のテストをドライバーにする

実装をテストからしか呼べない場合は、`--` 以降の実行ファイルの代わりにテストを指定する。Tenkei が対象をコンパイルし、テスト用の実行ファイルを選んで、履歴ごとに別プロセスで実行する。

```sh
target/debug/tenkei conform stock.no_oversell --trace tests/stock.itf.json \
  --test stock --exact replay
```

- 対象は `--lib`、`--bin NAME`、`--test NAME` から一つ選ぶ。`--exact` には `inventory::tests::replay` のようにモジュールを含む完全なテスト名を渡す。
- ロックファイルのある単一の Cargo パッケージで実行する。ワークスペースでは対象パッケージのディレクトリに移動する。
- テストは環境変数 `TENKEI_COMMANDS` が指すファイルから操作の JSON 配列を読み、`TENKEI_OBSERVATIONS` が指すファイルに観測値の JSON 配列を書く。テストの出力は標準エラーに流れ、標準出力にはレポートの JSON だけが出る。
- `#[ignore]` を付けると、通常の `cargo test` では実行されない。`conform` は `#[ignore]` のテストも実行する。
- テストが見つからない、失敗した、観測値を書かなかった、またはテスト用の実行ファイルが複数見つかった場合は終了コード 2 を返す。
- `--timeout-ms` は各テストの実行に適用し、コンパイル時間は含めない。

テストの実装例は [README](../README.md#use-a-cargo-test-as-the-driver) を参照。

### レビュー済みの遷移と履歴を維持する

`tenkei conform` が成功したときの JSON を基準コミットから取得し、次の実行で `--coverage-base reviewed.json` を指定する。別の操作を加えて件数を揃えても、元の遷移が欠けると終了コード 1 になり、`coverageLoss` に消えた ID が出る。基準レポートの法則が異なる場合、失敗したレポート、ID がない旧形式のレポートは終了コード 2 になる。現在の実行自体に不一致があれば、先に `divergences` や `missing` を確認する。

Rust では、同じ法則で成功した2つの `Report` を `current.missing_from(&reviewed)?` で比較する。ID はキーを再帰的に整列した JSON の SHA-256。`historyIds` には初期ステップを含むコマンドと期待値の列ごとに ID が入る。履歴内の順序変更や再試行の削除は `coverageLoss.histories` に出る。独立した履歴の実行順や、同じ履歴を何度実行したかは問わない。旧形式から移行するときは、履歴を編集する前にレビュー済みの版で新しい CLI を使って基準レポートを作り直す。

### 外部ドライバーの例

次の例はリポジトリのルートから在庫予約の JavaScript 実装を検証する。

```sh
target/debug/tenkei check stock.no_oversell npm/template/stock.itf.json --timeout-ms 5000 -- \
  node --input-type=module -e '
    import { readFileSync } from "node:fs";
    import drive from "./npm/template/driver.js";
    const commands = JSON.parse(readFileSync(0, "utf8"));
    console.log(JSON.stringify(commands.map(drive)));
  '
```

初期化を含む入力は `["start","reserve","reserve"]`。実装が返す結果は次のとおり。

```json
[
  {"remaining":1,"accepted":true},
  {"remaining":0,"accepted":true},
  {"remaining":0,"accepted":false}
]
```

- 終了コード 0 は全件一致。終了コード 1 は不一致で、最初の差分を JSON で標準エラーに出す。配列の長さが違う場合は最初に欠けたステップを報告する。
- 終了コード 2 は入力エラー、子プロセスの失敗、タイムアウトのいずれか。既定の制限時間は 30 秒。ITF と観測値はそれぞれ最大 16 MiB まで読み込む。
- `tenkei trace <ITF>` は操作と期待値を取り出す。`tenkei compare` は `law`、`expected`、`actual` を含む JSON を標準入力から読み取る。
- [Playbook の例](development.md) は操作をさらにドメイン固有の形式に変換する。既存の SQLite ドライバーは専用のスクリプトで実行する。

## 配布用 crate を検証する

```sh
npm run crate:smoke
```

このコマンドはパッケージを作成し、展開した crate から一時ディレクトリに CLI をインストールする。新しいアプリで正常系と売り越しの検出を確認する。生成物は `target/package/tenkei-0.1.0.crate`。別環境では展開したディレクトリを `cargo install --path` と `tenkei init --path` に指定する。

`--path` を省略すると同じバージョンをレジストリから取得する設定になる。未公開版では `--path` を使う。ライセンスを含む公開条件の決定とレジストリへの送信はこの検査に含めていない。
