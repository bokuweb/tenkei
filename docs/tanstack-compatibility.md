# TanStack Oracles の対応範囲

対応表は TanStack Oracles の公開版 `@tanstack/oracles@0.0.7` と `@tanstack/eslint-plugin-oracles@0.0.1` を基準にします。ソースの確認点は [8b8a3d1](https://github.com/TanStack/oracles/tree/8b8a3d1ee4dcfffcc331069c9d2026e39d054902) です。

Tenkei の Rust API と Wasm は、Quint の ITF と実装の観測値を比較します。[ブラウザーの Todo 例](../examples/browser/) は TypeScript の実装を Wasm で検査します。Rust API、CLI、Node.js の TypeScript API から Quint と Apalache による有界検査を実行し、反例 ITF を取得できます。反例は Rust と Wasm の両方で再生できます。Node.js で TanStack Oracles のパッケージを使う経路では、実行環境に依存する Vitest、ESLint、プロセス単位の変異テストを上流の実装で動かします。

| 機能 | Rust ネイティブ | Node.js 互換経路 |
| --- | --- | --- |
| 法則、モデル、ドライバー、チェックポイント | `tenkei::registry` の法則メタデータと `tenkei::campaign` の名前付きチェックポイント、同期と非同期のモデルおよびドライバー、計画と途中観測の決定性検査 | Todo の `oracleProperty` が Quint の期待値を使う。TypeScript からは Wasm のキャンペーンにも接続可能 |
| 固定、構築、列挙、シード付きの履歴 | `History` と `History::generated`、Quint の `simulate` による固定シードの履歴生成 | 上流の履歴 API。Todo は固定 ITF を列挙された履歴として渡す |
| 実行設定と再生対象 | `tenkei::config` が接頭辞、法則 ID の登録、廃止変数、シード、倍率、法則・生成器・故障の選択を検証します。ネイティブのプロセス設定は最初に読み取った再生対象を保持します | Tenkei の Wasm はホストから渡した設定を同じ規則で検証します。Vitest の選択と fast-check の再生証拠は上流の API が処理します |
| 順番に公開される状態 | `campaign::forward_cut` が前回の観測位置以降で最初に一致する状態を探します | TypeScript の `forwardCut` は Wasm を使い、公開状態の後戻りを検出します |
| 到達と故障校正 | 実装ドライバーの到達報告、変異ドライバー、名前付きチェックポイント。プローブの欠落、強制値、独立した到達予測を比較。観測列を改変して同じ違反を再現する校正と、計測箇所の評価回数の比率上限も検査する | Todo が重複の到達、故障ドライバー、観測列の改変を検査。Wasm のプローブと処理回数検査も利用可能 |
| 縮小と再現 | 独立モデルで再計算する操作列の削除と引数の縮小、元と縮小後の履歴を持つ JSON。別の失敗を記録し、元の失敗と一致した候補を採用する縮小 API を備える。Todo 例では候補を表す Quint の実行を組み立てて再評価。`tenkei replay` は指定したテストアダプターが履歴と目的のチェックポイントを評価したことを確認 | 上流の縮小と `oracle-replay`。Tenkei の Wasm キャンペーンも候補を Quint で再評価し、Rust ネイティブと再生ファイルを共有する |
| 時計、順序の摂動、実行の上限 | コールバック版の `Scheduler` と Future を実行する `Runtime`。仮想時刻の上限、ターン数、同時刻の順序、キャンセルを制御する。整数の選択列による I/O ゲートの順序を Rust と Wasm で共有する。Rust の外部 I/O の自動捕捉やプロセス計測は未移植 | Tenkei のスコープ内で JavaScript の通常のタイマーと `Date` を進める。Node.js では `captureRuntimeProgress` で登録した経路のタイマーと I/O を追跡し、無進捗の証跡を生成する。上流の時計と `@tanstack/oracles/route` も利用可能 |
| ソース変異と証拠の管理 | `tenkei gap` が明示した Rust ファイル、関数、および同じクレート内で静的に解決できる関数参照の範囲内の変異を cargo-mutants で実行し、検出、生存、時間切れ、コンパイル不可を区別。明示した法則・チェックポイントをテスト出力から記録。再現経路付きの証拠で判定するモードを備える。`tenkei authored-gap` は著者と意図を記録するカタログ、一意なソース置換、既存ファイルへの unified diff を隔離したコミット済みツリーに適用し、指定した法則の違反を確認。レポート単位と変異単位の再利用、全件・抽出監査、監査不一致時の隔離、Unix ソケットのローカル実行サービスと、生存通知付きの監視。通常の完了レポートから `--gaps-of` で検出漏れを再実行し、一意な変異候補の行移動を追跡。ビルドとテストの時間上限は個別に指定。上流と同じパッチ検出規則、動的なメソッド参照やマクロ展開後の参照の追跡は未移植 | 上流の `oracle-gaps` が Todo の所有ソースを検査 |
| 変異候補の選択 | `--only` が候補 ID、安定キー、実行ツールの名前で絞り込み、`--sample` と `--sample-seed` がファイル別にサンプルを選びます。`--seed` はテストキャンペーンに渡します。`--diff-base` は Git の差分に重なる候補を選びます。レポートで全候補と実行した候補を確認できます | 上流の `oracle-gaps` は `--only`、`--sample`、`--gaps-of`、`--diff-base` に対応します |
| 実行時の変異計測と観測による診断 | `runtime-gap` は再現経路単位で観測や処理量を照合します。`cargo-runtime-gap` は Cargo bin/example や登録済み法則をビルドして比較を検査します。法則の自動検出では登録ファイルごとの最大比較回数から実行中の上限を設定します。一つのテストに属する経路の比較回数を通算し、同じ変異を担当する法則間の累積上限も適用します。実行中の上限を超えた場合、未変異実行の一致、時計の記録、変異の作用を検証して検出を判定します | Wasm と TypeScript で同じスイッチ、ダイジェスト、診断器、ライブおよび累積の回数上限を使えます。Node.js のアダプターはタイマーと I/O の状態に基づく無進捗を判定します。実時間、I/O、子プロセスや Worker の起動に依存する実行を比較回数による検出から除外します |
| 観測値のデータ型 | ITF と通常のキャンペーンで JSON の操作と観測値を比較する | Node.js の `encodeOracleData` で JavaScript 固有の値を Wasm に渡せる。配列・キー順・Map・Set・Error・特殊な数値に対応 |
| Lint とエージェントスキル | `tenkei lint` で無効・空のテスト、未登録のプロパティテスト、モデルの環境依存、固定シード、プローブの形を構文検査。上流の型解決やモジュール横断の分析に相当する範囲は未移植 | 上流の ESLint プラグイン。上流の同梱スキルは `node_modules/@tanstack/oracles/skills` にある |

## 継続している移植

- Rust の変異検査は Cargo のテスト実行単位でベースラインを判定します。明示した法則と libtest の対応から、法則別にベースラインを検査して失敗した法則の候補を保留できます。`--discover-laws` で Cargo のソースから `tenkei::oracle_test!` による登録を検出できます。検出した法則はソースファイルと法則 ID で識別します。Cargo が対象のハーネスに渡す `cfg` を使い、条件付き登録やモジュールを解決します。マクロ別名と任意のマクロ展開は継続課題です。
- Rust の所有範囲の解決は、同じクレート内で構文から一意に追える経路を扱います。明示した型やフィールドから一意に判別できる inherent メソッドも追跡します。モジュール直下のワイルドカードは、同一クレート内で一意に解決できる場合に追跡します。関数の所有範囲は Cargo 本体ターゲットの `cfg` を使って解決します。cargo-mutants 27.1.0 の候補列挙では `cfg_attr` の `path` だけで到達するファイルが対象から外れます。動的ディスパッチ、一般の型推論、マクロ展開後の参照は引き続き照合しています。
- TypeScript はスコープ内のグローバルタイマーと `fetch` を制御できます。明示的に連携した子プロセスと Worker から、途中経過と完了時の比較回数や変異の作用を親の経路に取り込みます。計測済みの子は、ラッパーで比較回数の自動公開と独立した打ち切りを有効にできます。子側コードへの自動計測の挿入と、ホスト I/O 全般の捕捉は移植を続けています。

互換経路の公開 API と CLI オプションは、[上流の API リファレンス](https://tanstack.com/oracles/latest/docs/reference/writing-an-oracle) と [Gap check and replay](https://tanstack.com/oracles/latest/docs/reference/gap-check-and-replay) を参照してください。互換経路の例が検査する範囲は Todo の法則です。上流の機能全体に対する互換性テストの代用にはできません。
