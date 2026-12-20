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

1 件は Vitest が登録したテスト 1 件。実装内部の検査を含み、変異の有効性を確認する 1 ファイルだけで 33,395 件を占める。全 48 ファイルを収集した。未比較 36,890 件は合否不明で、収集数を分母にした合格率は示せない。

## 3 通りの実行方法

- **import 先の変更のみ**。TanStack は 110/110 件成功。Tenkei は設定 17 件とブラウザー向け経路の 1 件が成功し、公開シンボル一覧と ES モジュール用のパッケージ宣言の 2 件が不一致。残る 90 件は Vitest に未登録だった。Tenkei の通常の登録先は node:test で、fast-check の生成器の渡し方も異なる。未登録分を法則違反には数えない。
- **Tenkei のランナーを使う移植**。[Vitest 用アダプター](vitest-adapter.mjs)で生成器とテスト登録先を変換すると、未登録だった 4 ファイルが各 1 キャンペーンとして成功した。上流と登録単位が異なる。全 90 件と一対一の対応や入力列の一致は未確認。
- **上流のランナーを共用**。[従来の比較](public-compat.mjs)では上流の生成器と判定を使い、対象の関数を差し替えた 90 件で入力列を照合する。設定 17 件を合わせた 107/107 はこの方法での成績。直接置換の成績とは合算しない。

型検査は property-inference.test-d.ts の import 先だけを置換し、通常の .ts として tsc で検査した。TanStack は成功し、Tenkei は失敗した。52 件の診断には fast-check の Arbitrary を直接渡せないことによる派生エラーを含む。52 個の独立した不具合を示す値ではない。

## 再実行

リポジトリのルートで実行する。公開アーカイブを取得し、SHA-256 を照合してから一時ディレクトリに展開する。第 2 引数に取得済みの tar.gz も渡せる。Vitest の標準構成で本体の 2 ディレクトリを明示して収集するため、通常の npm test が除外する自己検査も含む。結果には未対応箇所を記録する。コマンドの成功は全件互換を意味しない。

```sh
npm ci --ignore-scripts
bash scripts/build-npm.sh
npm ci --prefix benchmarks/oracles --ignore-scripts
node benchmarks/oracles/upstream-coverage.mjs target/oracles/upstream/results.json
node benchmarks/oracles/compare.mjs target/oracles/comparison/results.json
```
