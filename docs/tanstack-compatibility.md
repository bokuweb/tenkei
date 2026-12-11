# TanStack Oracles の対応範囲

対応表は TanStack Oracles の公開版 `@tanstack/oracles@0.0.7` と `@tanstack/eslint-plugin-oracles@0.0.1` を基準にします。ソースの確認点は [8b8a3d1](https://github.com/TanStack/oracles/tree/8b8a3d1ee4dcfffcc331069c9d2026e39d054902) です。

Tenkei の Rust API と Wasm は、Quint の ITF と実装の観測値を比較します。Node.js で TanStack Oracles のパッケージを使う経路では、実行環境に依存する Vitest、ESLint、プロセス単位の変異テストを上流の実装で動かします。

| 機能 | Rust ネイティブ | Node.js 互換経路 |
| --- | --- | --- |
| 法則、モデル、ドライバー、チェックポイント | `tenkei::registry` の法則メタデータと `tenkei::campaign` の名前付きチェックポイント | Todo の `oracleProperty` が Quint の期待値を使い、同じ Wasm 比較関数を呼ぶ |
| 固定、構築、列挙、シード付きの履歴 | `History` と `History::generated`。生成関数と列挙は呼び出し側が用意 | 上流の履歴 API。Todo は固定 ITF を列挙された履歴として渡す |
| 到達と故障校正 | 実装ドライバーの到達報告、変異ドライバー、名前付きチェックポイント。プローブの欠落、強制値、独立した到達予測を比較。計測箇所の評価回数に対する比率上限も比較できる | Todo が重複の到達と観測値の改変を検査 |
| 縮小と再現 | 独立モデルで再計算する操作列の削除と引数の縮小、元と縮小後の履歴を持つ JSON。Todo 例では候補を表す Quint の実行を組み立てて再評価 | 上流の縮小と `oracle-replay`。固定 ITF の例から再現できる |
| 時計、順序の摂動、実行の上限 | 仮想時計で時刻範囲とターン数を制限する `Scheduler`。上流の非同期ルートやランタイムテレメトリは未移植 | 上流の時計と `@tanstack/oracles/route` |
| ソース変異と証拠の管理 | `tenkei gap` が明示した Rust ファイルの変異を cargo-mutants で実行し、検出、生存、時間切れ、コンパイル不可を区別。明示した法則・チェックポイントをテスト出力から記録。上流の独自変異、キャッシュ、デーモン、再利用監査は Rust 側では未移植 | 上流の `oracle-gaps` が Todo の所有ソースを検査 |
| Lint とエージェントスキル | Rust 用の上流同等 lint とスキルは未移植 | 上流の ESLint プラグイン。上流の同梱スキルは `node_modules/@tanstack/oracles/skills` にある |

互換経路の公開 API と CLI オプションは、[上流の API リファレンス](https://tanstack.com/oracles/latest/docs/reference/writing-an-oracle) と [Gap check and replay](https://tanstack.com/oracles/latest/docs/reference/gap-check-and-replay) を参照してください。互換経路の例が検査する範囲は Todo の法則です。上流の機能全体に対する互換性テストの代用にはできません。
