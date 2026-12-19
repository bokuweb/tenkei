# TanStack Oracles と Tenkei の比較

Node.js 24、Rust、wasm-bindgen、curl を用意し、リポジトリのルートで実行する。

```sh
npm ci --ignore-scripts
bash scripts/build-npm.sh
npm ci --prefix benchmarks/oracles --ignore-scripts
node --test benchmarks/oracles/replay.test.ts
node benchmarks/oracles/compare.mjs
node benchmarks/oracles/constructed.mjs
```

[実測値](results.json) は再実行で上書きされる。依存は比較用のディレクトリに閉じ込めた。
過去の挙動を再現するため旧版を含み、測定時に npm audit は qs に moderate を 1 件報告した。
外部入力やサービスへの接続は使わず、ローカルで生成した値だけを渡す。

## 互換性

[上流の config.test.ts](https://github.com/TanStack/oracles/blob/8b8a3d1ee4dcfffcc331069c9d2026e39d054902/packages/oracles/tests/config.test.ts)
を取得し、SHA-256 で固定して import 先だけを書き換える。Vitest 4.1.12 がモジュールをリセットできるように上流パッケージも変換対象に含める。
このファイルの全 17 件で、@tanstack/oracles 0.0.7 は 17 件、[変更前の Tenkei](baseline.json) は 5 件、変更後は 17 件成功した。
エラー文言の一致、設定を読み取った後の変更制限、記録先に書けない場合の挙動を含む。

同じリビジョンから[非同期処理の公開テスト](async-compat.mjs)を追加した。以下はファイルごとの Vitest テスト数。生成履歴や関数呼び出しを分母に含めていない。

| 公開テスト | TanStack | Tenkei | 比較する範囲 |
| --- | ---: | ---: | --- |
| config.test.ts | 17/17 | 17/17 | 設定と再生記録 |
| [within-turns](https://github.com/TanStack/oracles/blob/8b8a3d1ee4dcfffcc331069c9d2026e39d054902/packages/oracles/tests/within-turns-oracle.property.test.ts) | 13/13 | 13/13 | 期限までの Promise の決着 |
| [scheduler](https://github.com/TanStack/oracles/blob/8b8a3d1ee4dcfffcc331069c9d2026e39d054902/packages/oracles/tests/oracle-property-scheduler-oracle.property.test.ts) | 16/16 | 16/16 | 解放順、キュー内の順序、無効な選択 |

非同期の 2 ファイルは上流の oracleProperty、生成器、判定を共用し、対象関数だけを入れ替える。
seed 42 で withinTurns は各 233 回、scheduleFrom は各 430 回呼ばれた。入力列のハッシュとテスト名を照合する。
上流ランナー全体や ESLint プラグインの互換率は未測定。

[追加の境界テスト](scheduler-edge.test.mjs)は公開テストの分母から外した。
修正前の Tenkei（7a51c53）は 1/3 件、修正後と TanStack は 3/3 件成功した。
空のキューで waitOne を呼んだ直後の追加と、選択中に別キューが増える場合に差が出た。
waitOne は呼び出し時点で解放対象を決める。waitIdle はマイクロタスクからの追加も待つ。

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
| p-queue [active 内での追加による最大同時実行数](https://github.com/sindresorhus/p-queue/commit/22edad49b42214b9b5add8312391401c063d8b27) | 2 | 1 | 検出 |
| p-queue [処理完了前のキュー縮小通知](https://github.com/sindresorhus/p-queue/commit/d9cf2be011f3b7f127cac476de2d9927ed723491) | 通知なし | 通知あり | 検出 |
| p-queue [開始時のキャンセル](https://github.com/sindresorhus/p-queue/commit/507e7eeab74970b991f1335b3f08cb5e08207ca3) | 完了 | 中止 | 検出 |
| 同じ月換算を週単位で切り捨てて観測 | 12 | 12 | 両者が見逃す |

Day.js は 1.11.9 と 1.11.10、qs は 6.13.0 と 6.13.1、p-queue は 9.3.0 と 9.3.5。既知の修正 7 件中、両者が 7 件を検出した。
最後の行は観測の粗さを調べる対照で、同じ修正を重複して数えない。どちらか一方だけが検出した実例は 0 件だった。

fast-check 4.10.2 の seed 42 で生成した 16 組を 4 操作に渡した。
64 件のうち修正前に期待値と異なる 47 件を両者がすべて検出した。残り 17 件と修正後の 64 件の誤検出は 0 件。
検出の差は [results.json](results.json) の outcomes に両者、Tenkei のみ、TanStack のみ、両者とも未検出の 4 群で保存する。
修正内容から選んだ入力領域での評価であり、未知の障害を自動発見する確率は測っていない。

## 生成から縮小、再生までの比較

[p-queue の再入時の上限超過](campaign.test.mjs)を両ツールの oracleProperty で探索した。
各シードの上限は 32 履歴。1 履歴は 1〜8 個の整数で、値が 4 のときに active リスナーからジョブを追加する。
実行ごとに新しいキューを作り、同時実行数が 1 を超えたら失敗とする。
生成器は fast-check 4.10.2。Tenkei 側では [fastCheckCampaign](replay.md) で接続した。

| seed | 最初の違反 | 縮小候補数 | 縮小後 | 両者の再生パス |
| --- | ---: | ---: | --- | --- |
| 1 | 1 件目 | 17 | [4, 0] | `0:1:0:4:4` |
| 42 | 11 件目 | 4 | [4] | `10:0` |
| 20261108 | 1 件目 | 9 | [4, 0] | `0:4` |

[比較処理](campaigns.mjs)は Tenkei の決定性検査で最初の成功例が再実行されたことを照合し、その重複を除いて比較する。
両者の探索と縮小で判定した履歴、実測した同時実行数、報告パスが一致した。各パスを別プロセスで再生し、いずれも 2 件の同時実行を確認した。
修正版では各ツールとも 96 件すべてが上限を守った。同じ障害を 3 シードで再現した結果であり、既知の 7 件に加算しない。
この実験で縮小結果が一致しても、全生成器での一致や最短性を保証しない。

## 構築履歴の効果

[比較スクリプト](constructed.mjs) は p-queue 9.3.0 の既知の再入障害を使う。1〜8 個のジョブに 0〜9999 の整数を割り当て、7777 のジョブだけが active イベントからジョブを追加する。
7777 は実験用の条件で、実際の利用頻度は推定していない。シードは 1、42、20261108。各行の検出数は同じ障害を検出したシード数である。
構築ありでは予算の先頭 5 件に 0 を先頭に置く履歴、続く 5 件に 7777 を末尾に置く履歴を割り当てる。残りは通常の生成列を先頭から使う。

| 履歴予算 | 構築件数 | TanStack 検出 | Tenkei 検出 | TanStack 修正版 ms | Tenkei core 修正版 ms |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 32 | 0 | 0/3 | 0/3 | 214.5（212〜220） | 229.5（226〜234） |
| 32 | 10 | 3/3 | 3/3 | 216（214〜218） | 230.5（229〜240） |
| 1024 | 0 | 2/3 | 2/3 | 285（280〜317） | 322（306〜373） |
| 1024 | 10 | 3/3 | 3/3 | 284.5（282〜348） | 309（309〜311） |

[試行別の結果](constructed-results.json)には各入力列のハッシュ、違反までの件数、報告パス、再生結果を残した。
通常生成は 130 件目と 540 件目で違反し、シード 42 は両者とも最後まで見逃した。構築すると両者とも 6 件目で違反した。
縮小候補を fast-check 4.10.2 と照合し、最初の違反のパスを別プロセスで再生した。構築時は全シードで `random seed: nested` の `0:0` が `[7777]` になり、同時実行数は上限 1 に対して 2 だった。
TanStack は 1024 件の構築ありで 2 シードについて generated 単位の違反も報告した。Tenkei は法則の最初の違反で停止した。追加報告は同じ障害なので検出数には加えていない。

時間は全履歴を実行できる修正版 9.3.5 だけで測った。両者で判定した履歴の順序と件数を照合し、全件で同時実行数 1 を確認した。
決定性検査の追加実行は履歴予算から除き、時間には含めた。各シードを実行順を入れ替えて 2 回ずつ測定した。
表は新規 Vitest プロセスの起動から終了までの 6 回の中央値（最小〜最大）。Node.js 24.24.0、macOS arm64、UTC を使用した。
CI は `target/oracles/constructed/results.json` を保存する。

## 実行時間

Node.js 24.24.0、macOS arm64、UTC で各条件を 6 回ずつ実行した。表はミリ秒で、中央値（最小〜最大）を示す。
3 つの入口の全 6 順列を使い、条件の順序も交互に入れ替え、毎回新しい Vitest プロセスを起動した。各テスト 5 秒、各プロセス 30 秒を上限とした。

| 条件 | 測定区間 | TanStack | Tenkei 通常版 | Tenkei core |
| --- | --- | ---: | ---: | ---: |
| 修正前後 | プロセス全体 | 358.5（356.0〜368.0） | 289.5（283.0〜311.0） | 278.5（275.0〜294.0） |
| 修正前後 | API の import | 7.2（7.0〜7.6） | 22.7（21.4〜23.9） | 15.5（14.8〜16.3） |
| 修正前後 | beforeAll から afterAll | 19.1（18.1〜20.1） | 20.5（19.4〜22.0） | 20.3（19.9〜23.6） |
| 修正済みのみ | プロセス全体 | 251.0（249.0〜262.0） | 265.5（262.0〜269.0） | 259.5（257.0〜265.0） |
| 修正済みのみ | API の import | 7.3（7.0〜7.5） | 22.1（21.2〜24.4） | 15.8（15.2〜16.0） |
| 修正済みのみ | beforeAll から afterAll | 11.3（10.5〜12.5） | 13.3（12.9〜13.8） | 13.3（13.1〜13.5） |

法則と非同期制御だけを使う場合は `tenkei/oracles/core` を選べる。Quint、Kani、I/O 記録の入口を経由しない。
[別プロセスの計測](startup.mjs)では読み込むファイルが 56 から 20 に減った。Node 単体での読み込み時間は通常版 24.8 ms（24.4〜26.2）、core 16.8 ms（16.8〜17.3）。
WebAssembly.instantiate は両者とも中央値 2.1 ms。モジュール数は時間測定とは別の実行で数えた。
Vitest でも読み込み時間は短くなったが、検査本体の時間には明確な改善が見られなかった。

1 試行は 8 条件と生成入力 64 件の各 2 回分、合計 144 件。対照では同じ入力を修正済み版で 2 回実行する。
全入力の観測値と判定実行を確認する。修正前後の比較では TanStack はドライバー 432 回、判定 144 回、Tenkei はそれぞれ 234 回だった。
決定性検査での再呼び出しは観測値を再利用するため、対象アプリの実行予算は等しい。アプリ自体の非決定性は評価できない。

全体時間には起動、モジュール読み込み、登録、失敗の整形、JSON 出力が入る。ビルドと互換性テストは除外する。
時間計測時は両方の配布用 JS を Vitest の変換対象から外した。変換を含めた旧計測との直接比較はできない。
失敗を含む別実行の Node CPU プロファイルでは TanStack 側のソースマップ変換と読み込みにサンプルが集中した。
全件成功時には全体時間の順位が逆転した。この時間差からエンジン一般の速度差は判断できない。

CI は `target/oracles/comparison/results.json` を `oracle-reports` に保存する。
互換性と検出対象の変化は失敗として報告し、実行時間には合否の閾値を設けない。
