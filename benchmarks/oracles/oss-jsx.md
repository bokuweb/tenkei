# React の実際の不具合と JSX の変異検査

React Paginate の既知の不具合 2 件を、@tanstack/oracles 0.0.7 と Tenkei の `oracleProperty` で再現した。
修正前は両者とも 2 件を検出し、修正後の同じ入力はすべて通った。
ただし、確認する値や入力を変えるとどちらも見逃す。

## 公開リリースでの再現

| 不具合 | 入力 | 修正前の表示 | 修正後の表示 | 両者が見逃す条件 |
| --- | --- | --- | --- | --- |
| [#395](https://github.com/AdeleD/react-paginate/pull/395) | 全 6 ページの 4 ページ目、両端に 1 ページずつ表示 | 8.0.0 で `1, 4, 4, 6` | 8.0.1 で `1, 4, 5, 6` | 数字のリンク数だけを検査すると、どちらも 4 件で通る |
| [#396](https://github.com/AdeleD/react-paginate/pull/396) | 全 2 ページの最終ページ、両端の表示数は 0 | 8.0.2 で `display` の読み取り時に TypeError | 8.0.3 で現在ページに `2` と表示 | 先頭ページだけを試すと、どちらも `1` と表示する |

[Vitest のテスト](oss-jsx-deps/paginate.test.mjs)は npm の公開版を React 17.0.2 でサーバー描画する。
`pageRangeDisplayed` はすべて 1 に固定した。#395 は数字のリンクの列、#396 は `aria-current="page"` のリンクの番号を調べる。
例外は #396 の既知の型とメッセージだけを観測値に変換する。
[実行コード](oss-jsx-history.mjs)は各条件で同じ入力を 1 件、シード 42、パス `0` で再生する。
毎回、ドライバーと検査が 1 回ずつ動き、失敗時に再生パスが残ることを確認する。
[記録](oss-jsx-history.json)の `labels` と `last` が不具合の再現、`count` と `first` が見逃しの例。
既知の不具合に合わせて入力を選んでいる。未知の不具合を自動で発見できる確率は測っていない。

## JSX と TSX の変異

[実行コード](oss-jsx.mjs)は React Paginate 8.3.0 のソースマップから `react_components/` の全 5 ファイルを読み、
TanStack React Table 8.21.3 の `src/index.tsx` も調べる。
JSX を含む `.js` の拡張子をそのまま使う。Tenkei が以前 `Unexpected JSX expression` で停止した 3 ファイルには 414 件の変異がある。
修正後、全 6 ファイルで Oracles の変異 453 件すべてのキーと位置が一致し、Tenkei の置換後の構文も通った。
Tenkei が列挙した全 656 件のうち、独自の 203 件は比較に含めない。

| ファイル | 対応数 | 両方検出 | Oracles のみ | Tenkei のみ | 両方未検出 | うち未到達 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| PageView.js | 30 | 14 | 0 | 0 | 16 | 0 |
| BreakView.js | 10 | 2 | 0 | 0 | 8 | 0 |
| utils.js | 4 | 4 | 0 | 0 | 0 | 0 |
| PaginationBoxView.js | 374 | 125 | 0 | 0 | 249 | 146 |
| index.js | 0 | 0 | 0 | 0 | 0 | 0 |
| src/index.tsx | 35 | 22 | 0 | 0 | 13 | 2 |
| 合計 | 453 | 167 | 0 | 0 | 286 | 148 |

1 件の変異につき 4 通りを描画する。
ページ数は 0、1、2、11 とし、11 ページのときはリンク先、ラベル、CSS クラスも指定した。
表では `useReactTable` でセルを作り、`flexRender` に文字列、関数、`React.memo`、`null` を渡した。
npm 公開版と、無改変のソースおよび Oracles の変異無効時の HTML が一致することを先に確認する。
Oracles は `mutationSwitch`、Tenkei は WASM が返すバイト範囲の置換で 1 件ずつ変異させる。
毎回新しい Node.js VM で対象モジュールを読み込み、描画の例外または HTML の差を検出とする。
1 秒の実行制限を超えた場合やコンパイルに失敗した場合は測定を中断する。

両者の検出率は 36.9% で、検出した 167 件のうち 38 件で例外が起きた。HTML と例外の種類に両者の差はなかった。
[記録](oss-jsx.json)の `groups` はファイル別の Oracles の変異番号、`unreached` は変異無効時に実行しなかった番号を示す。
未検出には出力が変わらない変異も含む。

たとえば PageView.js の M16 は、クリック処理の登録を省く。サーバーが出力する HTML は同じで、両者とも見逃した。
追加検査で React 要素の `onClick` を呼ぶと、通知回数は原版の 1 回から両者とも 0 回に減った。
この検査は `followup` に記録し、検出率と時間に含めていない。ブラウザーのイベント伝播は検査していない。

## 実行時間

Node.js v24.24.0、macOS arm64、TypeScript 5.9.3、Vitest 4.1.12 で先行側を交替し、各 5 回測定した。
他の処理も動く環境で測定したため、範囲が重なる結果から速度の優劣は判断しない。

| 対象 | Oracles 中央値と範囲（ms） | Tenkei 中央値と範囲（ms） |
| --- | ---: | ---: |
| 公開版の Vitest 起動から終了まで | 10,456（9,497〜10,801） | 11,154（9,681〜13,190） |
| うち Vitest が報告したテスト時間 | 287.41（251.97〜421.92） | 322.40（290.25〜501.62） |
| 変異 453 件の実行 | 1,110.01（939.10〜1,558.79） | 793.86（635.72〜1,141.56） |

公開版は 4 条件それぞれの修正前後で Vitest を別々に起動し、同じ回の 8 回分を合計した。
各プロセスでテスト本体は経過時間の 11% 未満だった。起動やモジュールの読み込みなどが大半を占める。

変異検査は各ファイルの同じ回の時間を合計した。VM の作成、モジュールの実行と描画を含む。
両者とも列挙、置換、TypeScript の変換、スクリプトのコンパイルは計測前に済ませた。
CLI 全体の時間は含まない。別の `node --cpu-prof` 実行では、VM の作成と `runInContext` が計 22,097 サンプル中 4,224 を占めた。

## 再実行

Node.js 24、Rust、wasm-bindgen を用意し、リポジトリのルートで実行する。

```sh
npm ci --ignore-scripts
bash scripts/build-npm.sh
npm ci --prefix benchmarks/oracles --ignore-scripts
npm ci --prefix benchmarks/oracles/oss-jsx-deps --ignore-scripts
node benchmarks/oracles/oss-jsx-history.mjs --check
node benchmarks/oracles/oss-jsx.mjs --check
```

`--check` は各条件を 1 回ずつ実行し、計時欄を除いて保存済み JSON と照合する。省略すると 5 回の測定結果を標準出力に書く。
[依存関係のロックファイル](oss-jsx-deps/package-lock.json)で公開パッケージの版と完全性を固定した。
