# semver の範囲判定で 4 件の不具合を再生する

TanStack Oracles 0.0.7 と Tenkei は、どちらも npm の semver 7.5.4 で既知の不具合を 4 件中 4 件検出した。
各不具合について 5 種類の seed のうち 1 つでも再現すれば 1 件と数えた。
修正を含む 7.8.6 では両者とも 20 条件すべてで通過した。比較対象は公開版で、4 件以外の変更も含む。

| 旧版での判定 | 不具合と seed の組み合わせ |
| --- | ---: |
| 両者が検出 | 14/20 |
| Tenkei だけが検出 | 0/20 |
| Oracles だけが検出 | 0/20 |
| 発生した違反を両者が見逃した | 0/20 |
| 入力が不具合を引き起こさなかった | 6/20 |

## 最初の不一致

両者は同じ位置で最初の不一致を報告した。右端は seed 42、43、44、45、46 の順で、位置は 1 始まり。
旧版と修正版の列は例の入力での真偽値を示す。修正版の値はすべて事前に定めた期待値と一致した。

| 上流の修正と確認した規則 | 例 | 7.5.4 | 7.8.6 | 位置 |
| --- | --- | --- | --- | --- |
| [#878](https://github.com/npm/node-semver/pull/878) `~1.2` に下限のプレリリースを含める | `1.2.0-alpha` | false | true | 3、2、なし、2、なし |
| [#872](https://github.com/npm/node-semver/pull/872) `^0.2.0` で明示した下限より前を除く | `0.2.0-alpha` | true | false | 3、2、なし、2、なし |
| [#874](https://github.com/npm/node-semver/pull/874) ワイルドカード後に数字を含む範囲を無効とする | `1.x.3` | true | false | 4、7、5、5、1 |
| [#867](https://github.com/npm/node-semver/pull/867) プレリリースを下限とする範囲の包含関係を判定する | `>=1.2.3-alpha <1.9.0` は `>=1.2.3-0 <2.0.0` の部分集合か | false | true | 3、2、なし、2、なし |

上の 2 行は `satisfies` に `includePrerelease: true` を指定した。
各規則について 8 種類の候補から重複を許して 8 回抽出した。1、2、4 行目では旧版が誤る入力はそれぞれ表の 1 種類だけで、
いずれも候補の 2 番目に置いた。seed 44 と 46 はこの位置を一度も選ばず、計 6 条件で不具合が発生しなかった。
観測した違反をランナーが見逃した事例はなかった。
同じ候補位置を共有する履歴には相関があり、既知の修正に合わせて候補を選んだ。未知の不具合に対する検出確率は推定できない。

## 再実行

リポジトリ直下で次を実行する。

```sh
npm ci --ignore-scripts
bash scripts/build-npm.sh
npm ci --prefix benchmarks/oracles --ignore-scripts
npm ci --prefix benchmarks/oracles/history-cases/matched --ignore-scripts
node benchmarks/oracles/history-matched.mjs --check
node benchmarks/oracles/history-audit.mjs
```

[実行スクリプト](history-matched.mjs)は各候補を semver に直接渡して修正前後の挙動を確かめる。
[期待値表](history-cases/matched/cases.mjs)と[共通テスト](history-cases/matched/matched.test.mjs)を使い、
1 条件ごとに別の Vitest プロセスで両ランナーを実行する。入力は文字列だけの読み取り専用配列で、仮想時計は使わない。
各回の予算は 1 履歴、8 操作、path `0`、縮小なし。判定前に 8 件すべてを実行する。
同じ seed の 2 版と 2 ランナーで同一の入力と期待値を照合し、観測値も直接実行した結果と照合する。

[実測値](history-matched.json)の `index` は判定関数が見つけた最初の不一致の位置で、0 始まり。不一致がなければ `null`。
`status` は Vitest の結果。判定関数が違反を返してもランナーが通過した場合は、位置を残したまま `passed` を記録する。
`--check` は Node.js のバージョンと実行時間を除く全項目を実測値と照合する。別ファイルに保存するには `--check` の代わりに出力先を指定する。引数を省くと実測値を更新する。
[集計スクリプト](history-audit.mjs) は保存した値を Rust の判定関数に渡し、入力で違反が発生しなかった組を `notTriggered`、発生した違反を両者が見逃した組を `neither` に分ける。

## 実行時間

Node.js 24.24.0、Vitest 4.1.12、fast-check 4.10.2、Tenkei のローカルビルド（基準コミット `93cdfb8` に `classifyPairedRegression` を追加）で測定した。
各ランナーで 4 件 × 5 種類の seed × 2 版を各 1 回、計 40 回実行し、seed と版に応じて先に実行するランナーを入れ替えた。
表は実時間の中央値と最小値、最大値を ms で示す。

| ランナー | 起動込み wallMs | Vitest 報告 testMs |
| --- | ---: | ---: |
| TanStack Oracles | 394（325〜856） | 8.35（5.26〜15.37） |
| Tenkei | 427.5（351〜754） | 10.99（7.77〜17.07） |

測定開始時の 1 分間の平均負荷は 10 論理コアで 8.20。プロセスの起動や依存関係の読み込みなど、テスト本体以外に大半の時間がかかった。
条件ごとの反復がなく、所要時間の幅が中央値の差よりも大きいため、速度の優劣は判断できない。
