# 公開テスト全体の分母と互換性

対象は [TanStack Oracles 8b8a3d1](https://github.com/TanStack/oracles/tree/8b8a3d1ee4dcfffcc331069c9d2026e39d054902/packages/oracles) と @tanstack/oracles 0.0.7。Tenkei はこの変更のビルドを使用した。

[ファイル別の収集数と判定](upstream-results.json)はリポジトリ内の test と test-d ファイル 86 本を列挙する。パッケージ本体に実行時 48 本と型検査 1 本がある。残る 37 本は bug-search 21 本、ESLint プラグイン 15 本、リリース検査 1 本で、本体の分母から外した。

| 本体の実行時テスト | ファイル数 | Vitest が収集した件数 | import 先の差し替えで比較した件数 |
| --- | ---: | ---: | ---: |
| 設定、経路、期限、スケジューラ | 5 | 107 | 107 |
| 公開パッケージ | 1 | 6 | 3 |
| oracleProperty の自己検査 | 1 | 877 | 0 |
| 再生コマンド | 1 | 25 | 0 |
| その他の tests | 21 | 154 | 0 |
| oracle-gaps | 19 | 35,831 | 0 |
| 合計 | 48 | 37,000 | 110 |

1 件は Vitest が登録したテスト 1 件。実装内部の検査を含み、変異の有効性を確認する 1 ファイルだけで 33,395 件を占める。全 48 ファイルを収集した。標準の入口を直接比較した 110 件に加え、子プロセスで自己検査 68 件と再生 CLI 25 件を比較した。重複を除く比較対象は 203 件。残る 36,797 件について個々の合否は確定していない。

## 3 通りの実行方法

- **import 先の変更のみ**。TanStack は 110/110 件成功。Tenkei は設定 17 件とブラウザー向け経路の 1 件が成功し、公開シンボル一覧と ES モジュール用のパッケージ宣言の 2 件が不一致。残る 90 件は Vitest に未登録だった。Tenkei の通常の登録先は node:test で、fast-check の生成器の渡し方も異なる。未登録分を法則違反には数えない。
- **Tenkei のランナーを使う移植**。[tenkei/oracles/vitest](../../npm/vitest.ts) に切り替えると、未登録だった 4 ファイルが各 1 キャンペーンとして成功した。上流と登録単位が異なる。全 90 件と一対一の対応や入力列の一致は未確認。
- **上流のランナーを共用**。[従来の比較](public-compat.mjs)では上流の生成器と判定を使い、対象の関数を差し替えた 90 件で入力列を照合する。設定 17 件を合わせた 107/107 はこの方法での成績。直接置換の成績とは合算しない。

型検査は property-inference.test-d.ts の import 先だけを置換し、通常の .ts として tsc で検査した。TanStack と tenkei/oracles/vitest は型エラーを期待する行も含めて診断 0 件。tenkei/oracles では fast-check の Arbitrary を直接渡せず、派生エラーを含む診断が 52 件出た。

## Vitest の登録と実行

上流の法則を宣言する 24 ファイルで、Vitest が収集したテスト名の先頭にある法則 ID をファイル別に集め、Tenkei の登録名と照合する。上流の oracle-gaps は 19 ファイルに 38 法則、自己検査と設定・経路・期限・スケジューラは 5 ファイルに 5 法則ある。全 43 法則がファイル別に一致した。生成履歴ではシードごとに構築履歴と生成器を個別に選べる。決定性は構築履歴ごとに加え、最初の固定シード（省略時は 0）から 3 例を各 2 回調べる。固定履歴、追加のランダムな基底、校正、プローブを使う法則や状態を共有する列挙履歴は一括登録する。

oracle-gaps のうちパス操作とプローブ形式を実行した。上流ランナーでは 81 件と 48 件、Tenkei では 3 キャンペーンと 1 キャンペーンがすべて成功した。検査対象は両方とも上流のパス操作と計測処理で、Tenkei の変異検査エンジンの互換性はこの結果から判断できない。

[利用例](../../examples/oracles/vitest.test.ts)は fast-check の生成器を渡し、固定・構築・生成履歴を検査する。Vitest 4.1.12 と fast-check 4.10.2 は任意の peer 依存。node:test を使う既存の入口には不要。

## 子プロセスでの互換性

上流の判定を残し、子プロセスが読むフレームワークと再生コマンドの実行先を切り替えた。各組で同じテスト名が実行されたことを照合し、スキップは成功に含めない。

### 再生 CLI

| テストファイルが使う入口 | TanStack CLI | Tenkei CLI |
| --- | ---: | ---: |
| TanStack Oracles | 25/25 | 25/25 |
| tenkei/oracles/vitest | 25/25 | 25/25 |

4 組とも同じ 25 件を使う。実行コマンド、ファイル名、テスト名を含む出力に変更し、[前回の Tenkei 同士の結果](https://github.com/bokuweb/tenkei/blob/3975156/benchmarks/oracles/upstream-results.json)から 2/25 件が 25/25 件に改善した。引数の転送や未実行の判定、別ディレクトリからの起動、終了シグナルによる後片付けも含む。macOS と Node.js 24 で実行し、Windows での動作は未確認。

[配布パッケージの検査](vitest-replay.test.mjs)ではファイル名に空白と引用符を含めた。生成したコマンドで縮小後の値 41 を再現し、修正版で成功、法則を改名すると未実行で失敗することを確認した。

### oracleProperty の自己検査

| 選定した条件 | TanStack | Tenkei |
| --- | ---: | ---: |
| 前回の登録検査と決定性 | 22/22 | 22/22 |
| 宣言、生成器、再生単位の検査と決定性 | 40/40 | 40/40 |
| 設定エラーの優先順位、廃止変数、複数の法則からの選択と決定性 | 6/6 | 6/6 |
| 選定分の計 | 68/68 | 68/68 |

877 件のうち固定履歴 34 件と対応する決定性 34 件を選んだ。[前回の結果](https://github.com/bokuweb/tenkei/blob/f1ea921/benchmarks/oracles/upstream-results.json)で失敗した 5 件を含む従来の 62 件は、Tenkei が 57 件成功から全件成功に改善した。未評価は 809 件。

5 件は PROPERTY を伴わない UNIT（標準と独自の接頭辞）、生成履歴での UNIT 省略、存在しない UNIT、列挙履歴への UNIT 指定を検査する。以前は通常実行の登録名が異なり、設定の検査まで進まなかった。今回は再生時も全単位を登録して対象外をスキップし、固定シードで失敗した場合も対応する単位に対して縮小パスを再生する。比較スクリプトでは従来の 5 件の失敗許容を削除した。

[配布パッケージの検査](vitest-replay.test.mjs)では、無効な指定でドライバーが呼ばれず、2 法則から選んだ構築履歴だけが 1 回走ることを確認する。状態を宣言しない列挙履歴が通常実行とパス再生の両方で通ることも検査する。これらは上流の件数に含めない。

## 再実行

Node.js 24、npm、pnpm（検証時は 10.34.7）、Rust、wasm-bindgen、curl を用意し、リポジトリのルートで実行する。公開アーカイブを取得し、SHA-256 を照合してから一時ディレクトリに展開する。第 2 引数に取得済みの tar.gz も渡せる。Vitest の標準構成で本体の 2 ディレクトリを明示して収集するため、通常の npm test が除外する自己検査も含む。結果には未対応箇所を記録する。コマンドの成功は全件互換を意味しない。

```sh
npm ci --ignore-scripts
bash scripts/build-npm.sh
npm ci --prefix benchmarks/oracles --ignore-scripts
node --test benchmarks/oracles/vitest-replay.test.mjs
node benchmarks/oracles/upstream-coverage.mjs target/oracles/upstream/results.json
node benchmarks/oracles/compare.mjs target/oracles/comparison/results.json
```
