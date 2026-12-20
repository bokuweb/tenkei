# 境界シードと縮小パスの相互再生

[修正前の Tenkei 0d849b6](seed-before.json) と[修正後](seed-results.json) で、相手の失敗ログを使って同じ入力と違反を再現した。全件でドライバーを 1 回だけ呼んだ。下表はさらに `ORACLE_REPLAY_WITNESS` に法則 ID、シード、パス、実行回数 1、失敗が一致する記録が残った件数を示す。

| ログの出力元 | 再生先 | 修正前 | 修正後 |
| --- | --- | ---: | ---: |
| Tenkei | TanStack Oracles 0.0.7 | 8/18 | 18/18 |
| TanStack Oracles 0.0.7 | Tenkei | 18/18 | 18/18 |

たとえば qs の `old.filter` でシード `9007199254740991` を指定すると、fast-check 4.10.2 は `-1` とパス `1:1:2` を報告する。反例は `[false]`。Tenkei が指定値のまま出力すると、TanStack は fast-check の報告値と一致しないため再生記録を書かない。Tenkei の `fastCheckCampaign` の通常生成で、履歴計画が持つ符号付き 32 ビットのシードを使うようにした。固定シード、明示的な再生、構築履歴の扱いは変更していない。

[比較スクリプト](seed-run.mjs) は [Day.js 1.11.9 と qs 6.13.0 の不具合](transfer.mjs) を各 32 件の上限で探索する。修正版 1.11.10 と 6.13.1 では 32 件の入力と結果を確認する。各方向の分母は 9 シードと 2 件の不具合の組み合わせ。シードには JavaScript の安全な整数の両端、符号付き 32 ビットの両端と各範囲外の隣接値、-1、0、4294967295 を使った。正規化後に重複するシードを含む。独立した 18 通りの乱数列や未知の不具合の検出率を示す値ではない。

リポジトリのルートで実行する。修正前のビルドに対して同じスクリプトを実行すると、結果の保存後に記録数の検査が失敗する。

```sh
npm ci
npm ci --prefix benchmarks/oracles
./scripts/build-npm.sh
node --test benchmarks/oracles/seed-fixed.test.ts benchmarks/oracles/replay.test.ts examples/oracles/history.test.ts
node benchmarks/oracles/seed-run.mjs
```
