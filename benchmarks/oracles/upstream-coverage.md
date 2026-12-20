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

1 件は Vitest が登録したテスト 1 件。実装内部の検査を含み、変異の有効性を確認する 1 ファイルだけで 33,395 件を占める。全 48 ファイルを収集した。標準の入口を直接比較した 110 件に加え、子プロセスで自己検査 22 件と再生 CLI 25 件を比較した。残る 36,843 件について個々の合否は確定していない。

## 3 通りの実行方法

- **import 先の変更のみ**。TanStack は 110/110 件成功。Tenkei は設定 17 件とブラウザー向け経路の 1 件が成功し、公開シンボル一覧と ES モジュール用のパッケージ宣言の 2 件が不一致。残る 90 件は Vitest に未登録だった。Tenkei の通常の登録先は node:test で、fast-check の生成器の渡し方も異なる。未登録分を法則違反には数えない。
- **Tenkei のランナーを使う移植**。[tenkei/oracles/vitest](../../npm/vitest.ts) に切り替えると、未登録だった 4 ファイルが各 1 キャンペーンとして成功した。上流と登録単位が異なる。全 90 件と一対一の対応や入力列の一致は未確認。
- **上流のランナーを共用**。[従来の比較](public-compat.mjs)では上流の生成器と判定を使い、対象の関数を差し替えた 90 件で入力列を照合する。設定 17 件を合わせた 107/107 はこの方法での成績。直接置換の成績とは合算しない。

型検査は property-inference.test-d.ts の import 先だけを置換し、通常の .ts として tsc で検査した。TanStack と tenkei/oracles/vitest は型エラーを期待する行も含めて診断 0 件。tenkei/oracles では fast-check の Arbitrary を直接渡せず、派生エラーを含む診断が 52 件出た。

## Vitest の登録と実行

上流の法則を宣言する 24 ファイルで、Vitest が収集したテスト名の先頭にある法則 ID をファイル別に集め、Tenkei の登録名と照合する。上流の oracle-gaps は 19 ファイルに 38 法則、自己検査と設定・経路・期限・スケジューラは 5 ファイルに 5 法則ある。全 43 法則がファイル別に一致した。法則単位の登録では、固定履歴や決定性をテスト名で個別に選択できない。

oracle-gaps のうちパス操作とプローブ形式を実行した。上流ランナーでは 81 件と 48 件、Tenkei では 3 キャンペーンと 1 キャンペーンがすべて成功した。検査対象は両方とも上流のパス操作と計測処理で、Tenkei の変異検査エンジンの互換性はこの結果から判断できない。

[利用例](../../examples/oracles/vitest.test.ts)は fast-check の生成器を渡し、固定・構築・生成履歴を検査する。Vitest 4.1.12 と fast-check 4.10.2 は任意の peer 依存。node:test を使う既存の入口には不要。

## 子プロセスでの互換性

上流のテストと判定を残し、子プロセスが読むフレームワークと CLI を差し替えた。Tenkei の CLI にはサブコマンド oracle-replay を補った。両者で実行されたテスト名を照合し、スキップを成功に含めない。

| 対象 | TanStack | Tenkei |
| --- | ---: | ---: |
| 登録時の検査と決定性 | 22/22 | 22/22 |
| 再生 CLI | 25/25 | 2/25 |

自己検査 877 件のうち 11 条件で固定履歴と決定性を検査した。修正前は決定性の 11 件だけが成功した。次の不正な宣言を登録時に拒否し、22 件とも成功した。残る 855 件は未評価。

- 構築履歴の予約名 generated、構築履歴同士の重複、固定履歴同士の重複
- owns が空配列、文字列、文字列以外の要素を含む配列
- work.ratio が 1 未満、非有限、または work が null
- 列挙履歴に predict が指定された場合と、同時に owns が不正な場合。後者では owns のエラーを先に報告する。

CLI は同一ファイルの重複 ID と今回修正した --help が成功した。Tenkei の Replay 行は環境変数を出力する。上流が期待する実行コマンドとファイル名がないため、後続の引数・作業ディレクトリ・再生記録の検査も失敗する。23 件の失敗には同じ原因によるものがある。[シードと縮小パスを直接渡した再生](seed-replay.md)と区別する。

## 再実行

Node.js 24、npm、pnpm、Rust、wasm-bindgen、curl を用意し、リポジトリのルートで実行する。公開アーカイブを取得し、SHA-256 を照合してから一時ディレクトリに展開する。第 2 引数に取得済みの tar.gz も渡せる。Vitest の標準構成で本体の 2 ディレクトリを明示して収集するため、通常の npm test が除外する自己検査も含む。結果には未対応箇所を記録する。コマンドの成功は全件互換を意味しない。

```sh
npm ci --ignore-scripts
bash scripts/build-npm.sh
npm ci --prefix benchmarks/oracles --ignore-scripts
node benchmarks/oracles/upstream-coverage.mjs target/oracles/upstream/results.json
node benchmarks/oracles/compare.mjs target/oracles/comparison/results.json
```
