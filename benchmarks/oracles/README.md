# TanStack Oracles と Tenkei の比較

Node.js 24、Rust、wasm-bindgen、curl を用意し、リポジトリのルートで実行する。

```sh
npm ci --ignore-scripts
bash scripts/build-npm.sh
npm ci --prefix benchmarks/oracles --ignore-scripts
node --test benchmarks/oracles/replay.test.ts
node benchmarks/oracles/compare.mjs
```

[実測値](results.json) は再実行で上書きされる。依存は比較用のディレクトリに閉じ込めた。
過去の挙動を再現するため旧版を含み、測定時に npm audit は qs に moderate を 1 件報告した。
外部入力やサービスへの接続は使わず、ローカルで生成した値だけを渡す。

## 互換性

[上流の config.test.ts](https://github.com/TanStack/oracles/blob/8b8a3d1ee4dcfffcc331069c9d2026e39d054902/packages/oracles/tests/config.test.ts)
を取得し、SHA-256 で固定して import 先だけを書き換える。Vitest 4.1.12 がモジュールをリセットできるように上流パッケージも変換対象に含める。
このファイルの全 17 件で、@tanstack/oracles 0.0.7 は 17 件、[変更前の Tenkei](baseline.json) は 5 件、変更後は 17 件成功した。
エラー文言の一致、設定を読み取った後の変更制限、記録先に書けない場合の挙動を含む。ほかのテストファイルや ESLint プラグインの互換率は未測定。

## 実際の修正を再生する

[同じ検査](regressions.test.mjs) に両ツールの oracleProperty と differs を差し替える。
[入力と期待値](subjects.mjs) を共有し、各ツールで修正前後の npm パッケージを動かす。
各入力・各版で対象関数を一度だけ実行し、決定性の再検査には観測値を再利用する。
失敗したテストが対象の OracleViolation と固有の識別子を含むことを照合する。
修正後の失敗、想定外の例外、テスト欠落、時間切れ、試行間の結果の揺れは計測エラーにする。

| 例 | 修正前 | 修正後 | 両ツールの結果 |
| --- | --- | --- | --- |
| Day.js [時と分だけの期間を加算](https://github.com/iamkun/dayjs/commit/061aa7ed6c31696974665fc9b11a74d30841ebed) | NaN | 25,800,000 ms | 検出 |
| Day.js [2か月と25日を日数に換算](https://github.com/iamkun/dayjs/commit/f0a0b546b074b3b511c2319a1ce83d412894b91f) | 85 | 85.833… | 検出 |
| Day.js [別コピーを模した識別フラグ](https://github.com/iamkun/dayjs/commit/5f3f8786c796cd432fe6bcb6966a810daea89203) | false | true | 検出 |
| qs [文字列以外のフィルタキー](https://github.com/ljharb/qs/compare/v6.13.0...v6.13.1) | TypeError | a=b | 検出 |
| 同じ月換算を週単位で切り捨てて観測 | 12 | 12 | 両者が見逃す |

Day.js は 1.11.9 と 1.11.10、qs は 6.13.0 と 6.13.1。既知の修正 4 件中、両者が 4 件を検出した。
最後の行は観測の粗さを調べる対照で、同じ修正を重複して数えない。どちらか一方だけが検出した実例は 0 件だった。

fast-check 4.10.2 の seed 42 で生成した 16 組を 4 操作に渡した。
64 件のうち修正前に期待値と異なる 47 件を両者がすべて検出した。残り 17 件と修正後の 64 件の誤検出は 0 件。
検出の差は [results.json](results.json) の outcomes に両者、Tenkei のみ、TanStack のみ、両者とも未検出の 4 群で保存する。
修正内容から選んだ入力領域での評価であり、未知の障害を自動発見する確率は測っていない。

Node.js 24.24.0、macOS arm64、UTC で各 6 回、先に走らせるツールを交互に入れ替えた。
1 試行は既知の 5 条件と生成した 64 条件をそれぞれ修正前後で実行する。各テスト 5 秒、各プロセス 30 秒を上限とした。
Vitest 起動から JSON 出力と終了までの中央値は TanStack 329.5 ms、Tenkei 382.5 ms。
ビルド、依存取得、設定テストは時間に含めない。起動と変換を含むため、アプリの処理時間だけを比較する指標には使えない。
