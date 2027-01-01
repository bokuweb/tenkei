# TanStack Oracles の対応範囲

対応表は TanStack Oracles の公開版 `@tanstack/oracles@0.0.7` と `@tanstack/eslint-plugin-oracles@0.0.1` を基準にします。ソースの確認点は [8b8a3d1](https://github.com/TanStack/oracles/tree/8b8a3d1ee4dcfffcc331069c9d2026e39d054902) です。その後の `0.0.8`、`0.0.9` と lint `0.0.2` の変更は[次の表](#009-までの追加分)、`0.0.10` と `0.0.11` の変更は[その前の表](#0010-と-0011-の追加分)で扱います。

Tenkei は Node.js 24 の標準テストランナーと Rust/Wasm で法則を検査する。TanStack のパッケージやコードは同梱しない。Node.js はアプリの呼び出し、値の受け渡し、ファイル操作、子プロセスを担当する。ブラウザーでも履歴照合と仮想時計を利用できる。

## 0.0.10 と 0.0.11 の追加分

`@tanstack/oracles@0.0.11` を [a554455](https://github.com/TanStack/oracles/tree/a554455eb75338eaf9d2fd482b9fdd1b1e9a0711) のソースと照合した。npm 配布物の `src`、`oracle-replay`、`oracle-gaps/declarations.mjs` と `oracle-gaps --help` の出力は 0.0.9 と同一だった。公開 API とオプションに変更はない。lint プラグインの最新版は 0.0.2 のまま。

| 上流の変更 | Tenkei | 確認方法 |
| --- | --- | --- |
| 検査結果を worktree やクローンで共有する | 対応。両者とも既定で有効 | [Node、threads、forks で 2 つのチェックアウトを実行](../benchmarks/oracles/gaps-store.test.mjs) |
| 実行が読んだファイルだけを照合して再利用する | 対応。変異なしの実行も再利用する | [編集ごとの再実行の有無](../benchmarks/oracles/gaps-reads.test.mjs)と、`strace` で見たファイル操作との照合 |
| 条件を強制する変異では、条件の値が変わるテストを先に実行する | ファイル単位で対応。値が変わらないファイルも後から実行する。コードを担当するファイルを優先する順序は変えない | [実行回数を照合](../benchmarks/oracles/gaps-schedule.test.mjs) |
| 可視化のスキル | [tenkei-visualize](../skills/tenkei-visualize/SKILL.md) | 文章のみ。効果は測定していない |
| 失敗した目印ファイルの一時ファイルを残さない | 該当なし。Tenkei は対象パッケージに目印を書かない | ソースを確認 |

保存した結果を使う条件は両者で異なる。上流は依存パッケージをバージョンと lockfile の整合性ハッシュで識別し、`node_modules` 内の直接の編集を検出しないと明記している。Tenkei は中身も照合する。[同じ構成](../benchmarks/oracles/gaps-store.test.mjs)でバージョンを変えずに依存を書き換えると、上流 0.0.11 は古い `killed` を 2/2 件返した。`--no-store` では 2 件とも検出漏れになる。Tenkei は 2 件を再実行し、`survived` と報告した。上流の実行は手作業で、CI には含めていない。

どちらも、README など実行が読まないファイルの編集では全件を再利用する。Tenkei は `node:fs` の呼び出し、モジュールの解決と読み込み、Vite のモジュールグラフから読み取りを記録し、ファイルの内容、存在の確認、ディレクトリの一覧を照合する。読み込んだモジュールや import の指定と同じ名前のファイルが増えた場合も再実行する。`node_modules` と `package.json`、Vitest では JSON ファイルも、読んだかどうかにかかわらず照合する。

テストが起動した Node.js の子プロセスと Worker の中でも、両者は変異を適用する。Tenkei は `execFileSync`、`fork`、シェル経由、文字列から作る Worker、孫プロセスなど [12 通りの起動方法](../benchmarks/oracles/gaps-children.test.mjs)を Node、threads、forks で検査し、その中の読み取りも記録する。Node.js 以外のプロセス、ネイティブモジュール、`node:sqlite` など、読み取りを記録できない処理を使った実行は、リポジトリの全ファイルに依存するものとして扱う。

環境変数は、両者とも実行が読んだものだけを照合する。

次の差は残る。

- 保存した結果がない初回の検査は上流の方が速い。同じソースでも生成する変異の数は違う。4 コアの環境で 3 回ずつ測った中央値は次のとおり。並列数の既定値は両者とも同じ式で決まり、この環境では 2 になる。計測は手作業で、CI には含めていない。

  | ソース | 上流 0.0.11(既定値) | Tenkei(既定値) | Tenkei `--contexts 1` |
  | --- | --- | --- | --- |
  | 1 行 | 2.2 秒、変異 2 件 | 2.8 秒、変異 4 件 | 3.2 秒 |
  | 条件 5 つ | 3.9 秒、変異 18 件 | 9.0 秒、変異 33 件 | 15.1 秒 |

  上流は 1 つのワーカーの中で変異を切り替える。Tenkei は Vitest を起動したまま使い回すが、ワーカーは実行ごとに作り直し、変異がグローバルな状態を次の実行に残さないようにする。`globalSetup` がある場合、プールが threads と forks 以外の場合、タイムアウトや未処理のエラーの後は、Vitest も起動し直す。[どちらの方法でも判定が一致すること](../benchmarks/oracles/gaps-hosts.test.mjs)を確認している。Vite プラグインが内部に持つ状態は、実行をまたいで残る。
- 検査のたびにリポジトリと `node_modules` の全ファイルの状態を調べる。内容は、更新時刻などが前回と違うファイルだけを読む。
- 到達は法則ごとに記録し、検出漏れの理由に使う。法則の外で実行したコード(モジュールの読み込み、通常のテスト、子プロセス)は、そのファイルの全法則が到達したものとして扱う。変異の実行はファイル単位で、到達しない法則も同じファイルにあれば動く。
- Node.js 標準のテストランナーで動かす `tenkei/oracles` は、ドライバーの例外を法則違反に数えるので、`crashed` にならない。Vitest の入口は上流と同じ。上流に Node.js 標準ランナーの入口はない。
- チェックアウトの場所、時刻、通信に依存するテストの変化は検出しない。記録できない処理が読むリポジトリ外のファイル、`.git`、`target` の中も同じで、必要なら `--input` で指定する。

### 検出漏れの理由

検出漏れの分類は上流と同じ名前で、`results.json` の `class` と `summary.md` に出る。[分類ごとの例](../benchmarks/oracles/gaps-diagnosis.test.mjs)を Node と threads で検査する。両 CLI に同じ 6 ファイルを渡して比べ、両方が生成した変異では結果と理由が一致した。この比較は手作業で、CI には含めていない。上流の `unregistered-kill` に当たる分類はない。

型エラーのあるテストファイルと、どの `tsconfig.json` にも含まれないテストファイルは、両者とも表示だけして検査を続ける。上流は同梱の TypeScript 5、Tenkei はパッケージの TypeScript を使う。TypeScript がないパッケージでは、Tenkei はこの検査を省く。

以前の Tenkei では、Vitest が `node_modules/.vite/vitest` に書く所要時間を入力の変更と判定し、`--store` を付けた検査が必ず失敗していた。この版で修正した。

## 0.0.9 までの追加分

`@tanstack/oracles@0.0.9` と `@tanstack/eslint-plugin-oracles@0.0.2` を [04bc120](https://github.com/TanStack/oracles/tree/04bc120) のソースと照合した。0.0.7 で測定した以下の各節は再測定していない。

上流 0.0.9 のテストの import 先を Tenkei に替え、シード 42、Node.js 24.24.0、Vitest 4.1.12 で実行した。自己検査は `tenkei/oracles/compat` で **881/881 件**、フレームワークの 4 ファイルは `tenkei/oracles/vitest` で **90/90 件**成功した。0.0.7 から増えた自己検査は 4 件。そのうち `owns` の省略を拒否する 1 件は、省略を許す `tenkei/oracles/vitest` では失敗する。上流のギャップ検査の内部テストは対象外。

| 上流の変更 | Tenkei | 確認方法 |
| --- | --- | --- |
| `owns` が義務を課すのは指定した関数だけ。残りは `uncovered` | 対応。到達した法則なら、別ファイルを担当していても検出に数える | [同じ 9 変異を両 CLI で実行](../benchmarks/oracles/gaps-owners.test.mjs) |
| 関数とモジュールデータの名前 | 対応 | [公開ソースと構文例で範囲を照合](../benchmarks/oracles/gaps-units.test.mjs) |
| `--source` の省略、`--no-mutants`、ディレクトリを指す `owns` の拒否 | 対応 | 同じ CLI 比較と[引数の組み合わせ](../benchmarks/oracles/gaps-options.test.mjs) |
| 無関係なオラクルの失敗で検査を止めない | 対応。上流は実行せず、Tenkei は実行して判定から外す | 同じ CLI 比較 |
| `owns` の必須化 | `tenkei/oracles/compat` は登録時に拒否する。`tenkei/oracles/vitest` と `tenkei/oracles` では任意のまま残し、`oracle-gaps` と `tenkei lint` が指摘する | [互換入口のテスト](../benchmarks/oracles/compat.test.ts) |
| `@tanstack/oracles/declarations` | `tenkei/oracles/declarations` | [両者の読み取り結果を照合](../benchmarks/oracles/declarations.test.mjs) |
| lint の `oracle/owns` と `oracle/law-block` | `tenkei lint` と `tenkei lint --law-block`。後者は既存のテストを壊さないよう明示指定にした | 同じ照合 |
| lint の残り 7 規則(`oracle/no-disabled`、`no-oracle-disable`、`no-unit-test`、`oracle-property-only`、`pure-model`、`replayable-seed`、`probe-form`) | 対応。ファイル名に `oracle` を含むファイルには全規則、それ以外には `no-oracle-disable` と `probe-form` を適用する。import、別名、プロジェクト内の別モジュール、ワークスペースのパッケージをたどってテスト関数を判定する。`settings.oracles` の `envPrefix`、`implementationModules`、`replayWitnessModules`、`testPackages`、`nonTestPackages`、`unknownSources` は `--env-prefix`、`--implementation-module`、`--replay-witness-module`、`--test-package`、`--non-test-package`、`--unknown-sources` で指定する。`src/` の外では、プローブを設置するテストを `probe-form` の対象から外す | [両者の報告を規則、行、メッセージごとに照合](../benchmarks/oracles/lint-rules.test.mjs) |
| 変異中は最初の失敗で止め、縮小しない | 対応 | 変異検査の既存テスト |
| 説明用のスキル | [tenkei-explain](../skills/tenkei-explain/SKILL.md) | 文章のみ。効果は測定していない |
| `oracle-gaps start`・`watch`・`stop` | 対応。`stop` はプロセスの開始時刻を記録と照合し、特定できない pid には信号を送らない。停止した実行は `done stopped` を書かない | [`watch` の出力と位置、引数の拒否を照合](../benchmarks/oracles/gaps-background.test.mjs)。Windows と Linux では未実行 |
| 変異ごとに 10 秒の実行時間上限と、時間切れの再生コマンド | 対応。テストごとに変異なしの所要時間の 2 倍までは数えず、超過の合計が 10 秒に達すると止める。`--mutant-budget` で変更できる。上流は所要時間をすべて数える | [無限ループと遅い法則で確認](../benchmarks/oracles/gaps-schedule.test.mjs) |
| 到達したテストだけを速い順に実行する高速化 | ファイル単位で対応。変異のある関数に入らないファイルは実行せず、違反が 2 回再現した時点で止める。順番は所要時間ではなく、関数を担当するファイル、法則の少ないファイルの順。同じ検査が同じ法則名を報告するようにした | [ファイルごとの実行回数を照合](../benchmarks/oracles/gaps-schedule.test.mjs) |

法則が変異なしで失敗し、その法則だけが担当または到達する変異が残った場合、Tenkei は `blocked` とする。上流は同じ法則の決定性テストが成功すれば `survived` とする。どちらも検出には数えず、レポートを暫定扱いにする。

どの法則も担当していないコードの変異を、上流は `owns` に書いた関数から静的に呼び出しをたどれなければ、実行せず `uncovered` とする。Tenkei は実際に実行し、検出できれば `killed` とする。担当外のコードで変異が時間切れや非決定的になっても、両者とも `uncovered` と表示する。

到達の判定は、変異なしの実行で関数本体や分岐、ループの中に入ったかどうかによる。引数の既定値と手書きの変異は判定せず、すべてのファイルで実行する。計装した実行が失敗したファイルも省かない。別の `vm` 領域など記録できない場所で関数が動くと、その実行は失敗する。テストまたはソースがその例外を握りつぶすと、省いてしまう可能性がある。変異なしで入ったり入らなかったりする関数では、省いたファイルの検出を見逃す可能性がある。

構文エラーのあるファイルを、上流の `declarationsOf` は途中まで読み、Tenkei は拒否する。`.vue` など未知の拡張子も拒否する。

## 上位互換を判断する条件

[Vitest 入口の自己検査](../benchmarks/oracles/upstream-coverage.md#自己検査の全件再実行)では、上流 0.0.7 と Tenkei がともに **877/877 件成功**。Tenkei は #80 時点の 631 件から 246 件改善した。既存の検出を保ち、正常版の誤検出を増やさず、追加の故障も検出することを上位互換の条件にする。

[date-fns の再測定](../benchmarks/oracles/history-dates-self.json)で、浅いコピーの配列を消費するドライバーでは Tenkei だけが既知の 2 件を検出した。入力を保持すると両者が検出し、件数だけを観測すると両者が見逃した。[合成した注文の故障](../benchmarks/oracles/upstream-guards.json)は Tenkei が 3/3、上流が 2/3 検出。上流の全 API・型・CLI と未検査の実装にこの結果を一般化しない。

[追加の date-fns 3 件](../benchmarks/oracles/history-sampled.md)は双方で検出した。不具合と seed の組み合わせは双方 14/15。見逃したチェコ語の単数形は、32 入力のうち先頭 2 件を最小値と最大値に置き換えると双方で検出した。

[Day.js、qs、p-queue の 5 件](../benchmarks/oracles/history-queue.md)でも、浅いコピーの配列を消費すると Tenkei だけが 5 件を検出した。入力を保持すれば両者とも 5 件、件数だけの照合では両者とも 0 件。修正版での誤検出は両者とも 0/45 実行。

[p-limit の未処理の拒否](../benchmarks/oracles/history-limit.md)では、先頭を交換する条件を未使用の seed で再検査しても両者とも 6/10 のままだった。別の 10 seed でジョブ数を変えずに失敗の組を含めると、両者とも 3/10 から 9/10 へ改善した。分母は既知の 1 件に対する seed 数。

[p-queue の追加比較](../benchmarks/oracles/history-output.md)では、モデルが開始順をその場でソートすると Tenkei だけが旧版の順序違反を検出した。モデルがコピーを使うと双方で検出した。キャンセルの判定では Tenkei が観測した `Error.code` を失っていた。コピー処理を修正すると、旧版で再試行の誤りを 0/5 回から 5/5 回検出し、修正版でのエラーコードの誤検出は 5/5 回から 0/5 回に減った。いずれも同じ入力の反復である。[タイムアウト 0 の検証](../benchmarks/oracles/history-queue.md#タイムアウト-0-の追加比較)では、入力を消費する条件で Tenkei だけが旧版でのジョブ開始を検出した。

### 入力を変更せずに時間枠の遅れを検出する

[p-queue の固定時間枠](../benchmarks/oracles/history-immutable.md)をまたぐ 3 ジョブを使った。開始時刻を照合する同じ判定では、旧版の遅れを両者とも通常の生成で 1/5 seed、境界直後に最後のジョブを置くと 4/5 seed で検出した。件数だけなら両者とも 0/5。入力・観測値を変更しない共通の法則では片方だけが検出した例はなかった。

[p-queue 9.3.5 の時間枠の上限違反](../benchmarks/oracles/history-equal.md)では、入力を変更せず、同一の判定を使った。100 ms ごとに開始できるのは 1 件とした。登録が 0、100、100 ms のときは Tenkei core だけが、0、100、101 ms のときは Oracles だけが違反を再現した。両者が再現した場合と、どちらも上限を守った場合も各 1 件あった。修正版 10.0.0 では両者とも違反 0/4 件。入れ子の 0 ms タイマーを処理する時刻が違い、同じ時計では判定も一致した。Tenkei core に Vitest アダプターの時計を組み合わせても Oracles と同じ結果になった。

[4 ジョブの比較](../benchmarks/oracles/history-equal.md#4-ジョブで同じ上限違反を調べる)は各 8 履歴で Oracles が 6 件、Tenkei core が 4 件で再現した。Tenkei の `nestedZeroDelayMs: 1` でも 6 件になり、既定値 0 と両方で試すと 7 件で再現した。両方を試す場合は予算が 2 倍になる。

[削除、再作成、再試行を含む 4 履歴](../benchmarks/oracles/history-db-version.md)では、Fjall の同じ不具合を 3 通りで再現した。双方とも最終値で 2/3 例、競合と再試行を含めると 3/3 例を検出した。SQLite のアプリでは、履歴番号だけの監査で生じた誤検出 1 件と見逃し 1 件を、DB 版を使う監査で解消した。

[複数キーを更新する取引](../benchmarks/oracles/history-serial.md)では同じ Fjall #346 を 5 通りで再現した。双方とも最終値で 4/5、読み取りを含む履歴で 5/5 を検出し、各判定の誤検出は 0/9。Rust と Wasm の直列化可能性監査も一致した。単独検出はなかった。

[同じキーを使う 3 履歴](../benchmarks/oracles/history-key-reuse.md)では、quick_cache と p-queue の実バグ 2 件を 4 通りで再現した。双方が最終値で 2/4 例、書き込み列で 4/4 例を検出した。Rust の世代監査は別集計とした。

[連続する 2 履歴](../benchmarks/oracles/history-isolation.md)では、同じ待機条件で Tokio の通知消失と p-queue のキャンセル後の書き込みを両者が検出した。後者は次のジョブの戻り値だけでは双方が見逃した。Rust の追加監査は書き込みの発生元を記録した場合に有効で、単独検出には数えない。

[テスト終了前後の通知](../benchmarks/oracles/history-delivery.md)では Tokio の不具合 3 件（4 履歴）を両者と Rust ネイティブの Tenkei が検出した。全通知の順序と待機を揃えた比較では双方が 6 件すべてを検出した。p-queue と p-limit の 3 件は通知が判定後に届き、既定では双方が見逃した。Tenkei にだけ `observeUntil` を指定すると 3 件とも単独検出し、ドライバー内で両者が待つと双方が検出した。この拡張は `PortableOracleApi` の対象から外している。

[非同期処理の比較](../benchmarks/oracles/history-async.md)では、p-queue と p-limit の既知の不具合 10 件を双方が検出した。63 履歴で同じ版を使うランナー間の入力、完了順、タイマー操作、判定、予算を照合した。修正版までイベント列が同じ 39 履歴でも、発現した 32 履歴を双方が検出した。いずれの集計でも片側検出は 0 件だった。共有する判定関数が返した違反をランナーが報告するかを調べたもので、入力生成の優劣は扱わない。

[semver 7.5.4 と 7.8.6](../benchmarks/oracles/history-matched.md)では両者とも 4 件を検出した。入力、時計の不使用、判定、8 操作の予算を揃えた 20 履歴のうち、旧版で不具合が現れた 14 履歴はすべて両者が検出した。残る 6 履歴では旧版も期待値に一致した。単独検出も修正版の誤検出もなかった。

[Day.js と qs の読み取り専用の履歴](../benchmarks/oracles/history-readonly.md)では両者とも既知の不具合 3 件を検出し、旧版で 12/15 履歴、修正版で 0/15 履歴が違反になった。

Tenkei では開始時刻を判定に書かずに、[仮想時計に期限を指定](../benchmarks/oracles/window-deadline.test.mjs)できる。100 ms ごとに 2 件まで開始できるキューに 0、99、101 ms で登録すると、9.3.0 は最後のジョブを 199 ms に、9.3.5 は 101 ms に開始する。

```ts
import { windowBoundarySchedule, withOracleClock } from "tenkei/clock";

const times = windowBoundarySchedule(100, [0, 99]); // [0, 99, 101]
await withOracleClock(() => submitJobs(times), {
  now: 1000, maxElapsedMs: 101, maxTimers: 20, maxIdleTurns: 5
});
```

`submitJobs` は各相対時刻にジョブを登録し、すべての完了を待つアプリ側の関数。Rust の [window_boundary_schedule](../src/runtime/window.rs) は最初の到着を起点に、指定した幅と符号付きの差分（既定 +1 ms）を加えた時刻を末尾に追加する。順序を変える入力や最初の時間枠から外れた入力は拒否する。

`maxElapsedMs` は開始時点からの仮想時間。期限ちょうどのタイマーを許し、処理が未完了で次のタイマーが期限を超えると、そのコールバックの実行前に `OracleClockDeadlineError` を返す。実時間、同期処理、タイマーがない待機には別の制限が必要になる。保留中の外部処理をキャンセルする機能はない。

2 件目の時刻 1〜99 ms をすべて試した。コールバック数の上限だけなら両者とも全件完了した。Tenkei の期限を有効にすると旧版 98/99 で遅いジョブを開始前に止め、修正版では 0/99。Oracles でも開始時刻を明示して判定すると同じ 98 件を検出できた。差は期限検査を時計に任せられる点にある。

## 公開 API・型・CLI の照合

[上流 0.0.7 との照合結果](../benchmarks/oracles/upstream-surface.json)は上流の配布宣言を TypeScript 5.9.3 で読み、同名の値・型を入口別に探した。クラスは値にも型にも数える。値は実際にロードし、上流の名前と JavaScript の `typeof` が一致するか確認した。

| 上流 | Tenkei | 値 | 型 |
| --- | --- | ---: | ---: |
| `@tanstack/oracles` | `tenkei/oracles/vitest` | 33/33 | 23/23 |
| `@tanstack/oracles/route` | `tenkei/oracles/route` | 3/3 | 1/1 |

`tenkei/package.json` から配布情報を参照できる。固定シードの印を両パッケージの ESM と CommonJS で読み書きできるようにした。元のシードをコピーすると固定、値を変更するとランダム、パスを加えると固定履歴になる。旧 Tenkei の印も受け付ける。

上流の `property-inference.test-d.ts` は両者とも変更前から診断 0 件。[追加の型検査](../benchmarks/oracles/upstream-types-contract.ts)では、Tenkei の診断が 8 件から 0 件に減った。主入口の型 23 件を代表的な型引数で双方向に代入した。値の代入は固定シード関数を除く 32 件が Tenkei から上流へ通る。逆方向は Vitest で fast-check の RunDetails を公開し、OracleFailureReport の name をコンストラクターで設定したことで 21/32 から 24/32 に改善した。拡張入口 `tenkei/oracles/vitest` で差が残る 8 件は pass、violation、differs、withinTurns、oracleProperty、useOracleClock、oracleRandomParameters、oraclePropertyOptions。Tenkei 固有の戻り値や広い入力範囲を上流の型で代用できない。`oracleFixedSeed` の非公開 unique symbol はパッケージ間で TypeScript 上の同一性を持たないため、呼び出しと経路判定を個別に確認した。すべての型引数・引数の組み合わせを網羅していない。

上流と同じ型でテストを書く場合は `import { oracleProperty, pass } from "tenkei/oracles/compat"` を使う。この入口は上記 8 件と固定シード関数の公開型を共通範囲に絞る。`owns` を必須にした `oracleProperty` 以外は Vitest 入口と同じ関数を使う。[型契約](../benchmarks/oracles/compat-types-contract.ts)は上流から互換入口へ 33/33、互換入口から上流へ固定シード関数を除く 32/32 が通った。非公開の印を含む固定シードは[実行時に両方向から経路を確認](../benchmarks/oracles/compat.test.ts)した。上流の private symbol の型そのものは再現していない。

両ライブラリで同じテストを使うときは、[PortableOracleApi](../benchmarks/oracles/portable-types-contract.ts) を引数に指定できる。上流の公開値 33 件を含み、両モジュールを代入できる。この型では seed が省略される場合を扱い、時計は両方にある release だけを使う。Tenkei の直接インポートでは advanceBy などの拡張を使える。

```ts
import type { PortableOracleApi } from "tenkei/oracles/vitest";

export function fixedRoute(api: PortableOracleApi) {
  return api.oracleRouteOf(api.oracleFixedSeed(42, { numRuns: 3 }));
}
```

### 明示的な型注釈の移行

- Vitest の `GeneratedHistories` と生成型の `OraclePropertyOptions` には、固定シードを使わない場合も `fixedSeeds: []` を指定する。`oracleProperty` への直接の入力では省略できる。
- `OracleReplayConfig` には `campaignSeed`、`replayPath`、`replayProperty`、`OracleReplayWitness` には `path` が必要になった。値がない場合は `undefined` を渡す。

### 変異検査と再生

npm 配布物は `oracle-gaps` と `oracle-replay` を提供する。ヘルプに現れる長いオプション名は上流の 24/24 と 2/2 に対応する。[引数の比較](../benchmarks/oracles/gaps-options.test.mjs)では有効な package と source を共通に指定し、0.0.9 の 25 オプションから 2 個を選ぶ 300 組と 3 個を選ぶ 2,300 組で受理・拒否が一致した。共通引数による重複を除くと 2,048 通り。daemon と no-store の併用は拒否する。追加の不正値 15 件も双方で拒否した。パスの存在確認や 4 個以上の全組み合わせはこの検査の対象外。

[CLI 実行比較](../benchmarks/oracles/gaps-execution.test.mjs)では同じ価格計算に対し、両 CLI が threads と forks の両方で終了コード 0、誤った計算は killed、等価な書き換えは survived を返した。同じ手書き変異に対して上流のレポートを Tenkei の `--gaps-of` に渡すと、見逃した 1 件だけを実行する。`--only` と `--sample 1` も併用すると明示した 1 件を加えた 2 件を実行する。別パッケージのレポートは拒否する。出力形式全体や oracle-replay の転送オプションの一致は確認していない。

Vitest で対象パッケージから TypeScript を解決できる場合、[Rust の構文解析](../src/wasm/gaps/keys.rs)と TypeScript のスキャナーで自動変異のキーを作る。ファイル、関数、変異の種類、文のトークン列が同じ箇所には選択前に出現順で `~2` 以降の番号を付ける。既存の Tenkei ハッシュも `--only` と `--gaps-of` で使える。Node 実行や TypeScript がない場合は従来のハッシュを使う。キーが文のトークンを含むので、レポートの共有時にはソースと同様に扱う。

[照合結果](../benchmarks/oracles/generated-keys.json)は Oracles 0.0.7、TypeScript 5.9.3、固定リビジョンの `packages/oracles/src/*.ts` 全 9 ファイル。上流 12 種類の 1,912 件でキーと位置が一致した。比較は置換対象の開始位置を使い、二項演算では演算子を含む式の開始・終了位置を使った。1,912 件を個別に置換し、TypeScript の構文診断は 0 件。Tenkei の全 2,820 候補には上流キーのない 908 件も含む。従来の置換を残したため、同じ位置に複数の候補がある。[副作用のテスト](../benchmarks/oracles/generated-keys.test.mjs)では 12 種類を含む関数に 2 入力を渡し、上流の変異を有効にした結果と戻り値・例外名・イベント列を照合した。分岐を強制しても条件式を一度評価し、戻り値を捨てても呼び出しの効果を残す。全変異の実行結果や他の構文への一致は未確認。実 CLI では上流の `--gaps-of` と明示キーで合計 2 件を選び、コメント追加後にも加減算の変異が survived、戻り値の変異が killed になった。

```sh
npm ci --prefix benchmarks/oracles --ignore-scripts
./scripts/build-npm.sh
node benchmarks/oracles/upstream-coverage.mjs target/keys.json - --keys
node --test benchmarks/oracles/generated-keys.test.mjs benchmarks/oracles/gaps-execution.test.mjs
```

[JSX と計算プロパティの比較](../benchmarks/oracles/jsx-keys.test.mjs)では、Rust が OXC のトークン位置からメソッド名の角括弧を復元する。計算名の中の式と本体の式は別々に扱う。コメントを含む `?.`、繰り返し現れるイベントハンドラー、JSX 属性と子要素も照合する。両 CLI で TSX の `Price["total"]` の子要素内を変異させると同じキーで killed になった。小さな JSX ファクトリーを使い、ブラウザー描画は検査していない。

[OSS 4 件の変異実行](../benchmarks/oracles/oss-mutations.md)では 561 件すべての位置、戻り値、例外名、コールバック履歴が両者で一致した。検出は双方 243 件。残り 318 件中 153 件は元の入力が変異箇所に到達しなかった。上流の変異スイッチと Tenkei の置換結果を VM で比較した数字で、CLI 全体の実行時間や過去のバグ検出率は表さない。

```sh
node --test benchmarks/oracles/jsx-keys.test.mjs
node benchmarks/oracles/oss-mutations.mjs --check
(cd benchmarks/oracles && ORACLE_SEED=42 node_modules/.bin/vitest run window-deadline.test.mjs)
```

[追加の 18 履歴](../benchmarks/oracles/oss-reach.md)では、初回未到達の 153 件中 151 件に到達し、両者とも 143 件を検出した。旧環境向けの 2 件は別の VM 条件で両者とも検出した。追加履歴は変異箇所を確認してから選んだ。

[React Paginate と React Table](../benchmarks/oracles/oss-jsx.md)では、Rust の解析器が JavaScript として読めなかった `.js` を JSX として再試行するようにした。元の拡張子のまま 453 件のキー、位置、実行結果が一致し、サーバー描画で両者とも 167 件を検出した。さらに公開版のページ番号の重複と最終ページの例外を両者が再現し、各修正版では再現しなかった。

[操作と警告の追加検査](../benchmarks/oracles/oss-jsx.md#描画だけでは未到達だった-148-件)では、描画で未到達だった 148 件すべてに到達し、両者とも 106 件を検出した。[Chromium で残りの 42 件を再検査](../benchmarks/oracles/oss-focus.md)し、両者とも 37 件を検出した。うち 28 件は警告だけの変化だった。

[残り 5 件の検査](../benchmarks/oracles/oss-equivalence.md)では、更新前のハンドラーを保存して呼ぶと M194 で双方に差が出た。通常のクリックとは別に集計する。M164 と M217 の比較式は明記した条件で差がなく、M342 と M343 で削除するフィールドは参照されない。

Vitest の `--sample` は [Rust の OracleSurvey](../src/mutation/oracle.rs) で自動生成した変異だけを抽出する。複数ファイルを指定した順に乱数列を引き継ぎ、法則の seed は選択に使わない。同じ候補列で上流と照合した。各ツールが作る候補列が異なれば選択結果も異なる。Node ランナーと明示的な `--sample-seed` は従来の選択方式を維持する。

```sh
oracle-gaps --package . --source src/price.ts --config vitest.config.ts --pool forks --tsconfig tsconfig.json --no-store
```

`--config` または `--pool` を指定すると Vitest で実行する。設定に含まれる `*.oracle.test.*` と `*.oracle.property.test.*` が対象で、別名のファイルは `--test` で指定する。テストは `tenkei/oracles/vitest` を読み込み、`owns` に対象ソースを宣言する。ソースの置換は Vite の読み込み時に行う。インライン定義した複数プロジェクトでは同じファイルをプロジェクトごとに実行する。外部設定ファイルを列挙するプロジェクトは未検証。`--ordinary` で通常テストを含めると、その失敗は ordinary_evidence に記録し、法則の検出数から外す。Node.js ランナーの従来の判定は維持する。work.ratio は Rust で履歴列を照合して評価する。履歴が欠けたり順序が変わった場合は処理量違反の根拠に使わない。失敗の発生回数が再実行で変われば nondeterministic とし、通常テストの証拠もキャッシュの監査対象に含める。時計に依存する履歴も比較から外す。どちらのフラグもない場合は既存の Node.js ランナーを使う。`--tsconfig` は `--project` と同じく明示指定時に型を検査する。`--first-limit` と `--mutant-limit` は廃止済みで正の整数を検査し警告を出す。

[配布物テスト](../benchmarks/oracles/gaps-bin.test.mjs)では threads と forks の両方で価格計算の変異を検出し、元ファイルが変化しないことを確認する。別の入力が時間切れなら、先に違反が発生していても検出成功に数えない。

### 照合の再実行

ビルドと比較用の依存関係を準備し、リポジトリのルートから実行する。

```sh
node benchmarks/oracles/upstream-coverage.mjs target/surface.json - --surface
node --test benchmarks/oracles/upstream-types.test.mjs benchmarks/oracles/gaps-bin.test.mjs benchmarks/oracles/vitest-replay.test.mjs
```

## 公開テストと実プロジェクトでの比較

[上流全体の調査](../benchmarks/oracles/upstream-coverage.md)では本体の実行時テスト 37,000 件を収集した。import 先を差し替えて比較した 110 件のうち、TanStack は 110 件成功、Tenkei は 18 件成功、2 件不一致、90 件未登録。未登録の 4 ファイルは `tenkei/oracles/vitest` で上流と同じテスト名を照合し、90/90 件成功した。上流の型推論テストはこの入口で診断 0 件。法則を宣言した全 24 ファイルで 43 個の法則 ID が一致した。残る 38 法則を分割し、同じ 24 ファイルで完全な登録名が 36,798/36,798 件一致した。

重複を除く比較範囲は 37,000/37,000 件（100%）。これは複数の測定を合わせた実行範囲で、完全互換を示すものではない。追加 1,646 件での初回成功は上流 1,621 件、Tenkei 構成 1,619 件。[初回失敗の個別再検査](../benchmarks/oracles/upstream-coverage.md#実-cli-の失敗を再検査)では両者成功 9 件、両者失敗 20 件だった。[追加の比較](../benchmarks/oracles/upstream-coverage.md#残りの公開テスト)には共通ツールの 154 件と配布検査の移植 3 件を含む。上流の oracle-gaps は 35,831 件を両ランナーで実行した。うち 33,395 件が同じ上流の変異検査コードを使うため、独自のバグ検出性能は別に比較する。自己検査は既存の 174 件が双方で全件成功。[追加の 703 件](../benchmarks/oracles/upstream-coverage.md#追加の自己検査)は TanStack 703 件、Tenkei 修正前 398 件成功。うち 190 件を再実行し Tenkei は 119 件から 164 件成功に改善した。履歴指定の校正で WeakMap のキーを保持し、前回の不一致 5 件を解消した。変更可能なプランは resolve で実行ごとに生成する。以下の 107 件は上流ランナーを共用した対象実装の比較である。

[再生 CLI の公開テスト](../benchmarks/oracles/upstream-coverage.md#再生-cli)は生成側と再生側を入れ替え、4 通りで各 25/25 件成功した。Tenkei 同士では 2/25 から改善した。対象は macOS と Node.js 24。法則 ID、ファイル、シード、縮小パスの一致を検査し、対象が未実行なら失敗する。

[date-fns の旧版と修正版](../benchmarks/oracles/history-dates.md)では入力の共有方法によって検出結果が変わった。[シードと縮小パスの相互再生](../benchmarks/oracles/seed-replay.md)では反例に加えて再生記録の一致も検査した。

[再実行手順と結果](../benchmarks/oracles/README.md)では、選定した上流の 5 ファイルで両者とも 107/107 件成功した。設定変更の操作列 33 件と再生経路の分類 28 件は上流の生成器と判定を共用した。設定テスト config.test.ts は 17 件すべてを実行した。Tenkei の通過数は 5 件から 17 件になった。非同期の公開テストは上流の生成器と判定を共用し、両者とも withinTurns 13/13 件、scheduleFrom 16/16 件が成功した。呼び出し後の追加が waitOne の解放対象を変える問題も修正した。Day.js、qs、p-queue の既知の修正 7 件を両者が検出した。週数に丸めると月換算の差を両者が見逃した。

[p-limit の比較](../benchmarks/oracles/README.md#p-limit-の操作列)では両者とも未変更版の 768 履歴に違反がなく、操作を省いた 18 条件すべてで違反を検出した。
[同一ターン内の例外](../benchmarks/oracles/README.md#p-limit-の未処理の拒否)では 7.0.0 の未処理の拒否を両者が 3/3 シードで検出した。外側の Promise だけを判定すると両者が見逃した。
[履歴の登録テスト](../benchmarks/oracles/registration.test.ts)では構築履歴 4 条件、固定履歴の値域・検査順 3 条件、必須状態の宣言 3 条件が両者で一致した。Tenkei は `fastCheckCampaign` で必須状態に入る構築履歴がなければ登録時に拒否する。これらは独自の比較項目で、選定した公開テスト 107 件には含めない。

[状態到達の比較](../benchmarks/oracles/reach-run.mjs)では、構築履歴が宣言した状態に到達しなければ通常実行でも再生でも両者が失敗する。Tenkei は再生コマンドを含む `OracleModelError` で報告する。アプリの法則違反には加算しない。[固定シードと追加抽出を含む 3 条件](../benchmarks/oracles/replay.md#構築履歴が宣言した状態に到達しない場合)で両者の再生引数が一致した。

[生成した反例の相互再生](../benchmarks/oracles/README.md#生成した反例の相互再生)では、Day.js と qs の既知の障害を各 3 シードで探索し、両方向とも 6/6 件で縮小後の入力と観測値が一致した。

[生成器の変更後](../benchmarks/oracles/README.md#生成器を変更した後の再生)には、同じパスが別の入力を選び、両者が 6/6 件で旧版の違反を見逃した。Tenkei の `--expect-case` は保存入力との不一致を検知する。qs の別条件では TanStack が後続候補で 2/3 件を検出し、指定入力だけを再生した Tenkei は 0/3 件。同じ 2 入力を渡すと両者 2/3 件だった。

[後続候補の比較](../benchmarks/oracles/README.md#後続の縮小候補を探索する)では、qs と p-queue の旧版で、指定した入力のみの Tenkei は 0/6 件、`--siblings 1` では TanStack と同じ 5/6 件を検出した。`--siblings 31` で今回の入力列と失敗パスがすべて一致した。追加候補ではドライバーを再び呼び出すため、Tenkei では明示指定が必要となる。

[シード 1〜20 での追加比較](../benchmarks/oracles/README.md#後続候補の上限と再開)では、最初の縮小候補から最大 32 件を実行し、両者が 39/40 条件で既知の違反を再検出した。Tenkei は合計 5 件でも同じ 39 条件を検出した。上限到達後に未実行の候補から再開する機能は Tenkei 独自のため、公開テストの分母に含めない。

[縮小前の入力の比較](../benchmarks/oracles/README.md#縮小前の入力と先頭入力の比較)では、両者とも既知の失敗位置から 40/40 条件、位置を使わずシードの先頭から 20/40 条件で違反を検出した。両者が数値パスで同じ入力を再生できる。Tenkei CLI の `--root` は縮小パスからこの番号を選ぶ補助機能。

[同一プロセスでの比較](../benchmarks/oracles/README.md#同一プロセスでの連続実行)でも旧版での検出条件と修正版の観測値が一致した。80 条件で再現性確認を含めたドライバー実行は TanStack 560 回、Tenkei 140 回。副作用のあるテストを移植する際は追加実行の違いに注意する。

[値の比較と変換上限](../benchmarks/oracles/README.md#値の比較と変換上限)では、上流の自己検査から移植した 4 条件で Tenkei が 2/4 から 4/4 に改善した。深い観測値の変換上限はアプリの違反から除外する。独自のプリミティブ値比較も両者 400/400 組で一致した。これらは公開テスト 107 件の分母には含めない。

[入力配列を消費するドライバー](../benchmarks/oracles/README.md#ドライバーが入力を消費する場合)では、TanStack のモデル側でも配列が空になり、Day.js の既知の障害 2 件を見逃した。Tenkei は別々の配列を渡し、両方を検出した。両者で同じ判定を得るには、ドライバー内で `const pending = history.slice()` とし、`pending` を消費する。配列内のオブジェクトも変更する場合は変更対象も複製する。

[配列内のオブジェクトを書き換える比較](../benchmarks/oracles/README.md#入力オブジェクトへの書き戻し)では、配列だけのコピーで全項目を判定しても、TanStack では実測値がモデルの入力に混ざった。Day.js の 2 障害を各 2 形式で試し、TanStack は 0/4、Tenkei は 4/4 を検出した。入力を変更しない場合とドライバーで `structuredClone(history)` に書き戻す場合は両者 4/4。既知の障害の再検査として集計する。

[入れ子の履歴の CPU プロファイル](../benchmarks/oracles/README.md#入れ子の履歴の-cpu-プロファイル)を基に独立した子レコードのコピーを改善した。16,383 件の単発再生で検査中央値は TanStack 7.78 ms、Tenkei 変更前 48.58 ms、変更後 23.17 ms。検出結果は維持し、修正版の誤検出は各実装 0/12 件だった。

[初期コピーの最適化](../benchmarks/oracles/README.md#初期コピーの最適化)後も上の 72 判定は一致した。独立した子レコード 16,383 件を 32 回生成した検査中央値は TanStack 106.62 ms、Tenkei 変更前 469.39 ms、変更後 367.79 ms。初回と再測定で両方のレコード形式が改善した。平坦な入力の単発再生では遅くなった。
[行ごとの初期コピー](../benchmarks/oracles/README.md#行ごとの初期コピー)でも両者は公開テスト 107/107、既知の障害 7/7、生成した故障 47/47。呼び出し時点の入力を期待値とする追加試験では、処理後に元の配列の要素を変更すると修正版 Day.js で TanStack が 4/4 件、Tenkei が 0/4 件の違反を報告した。入力を変更しなければ両者 0/4 件。
[共有参照の初期コピー](../benchmarks/oracles/README.md#平坦な行と共有参照の初期コピー)の変更後も公開 107 件と既知の障害 7 件の結果は一致した。Day.js の同じ行を複数回参照し、浅いコピーに結果を書き戻す条件では Tenkei 新旧が 2/2 件、TanStack が 0/2 件を検出した。32 回生成の共有ありの検査時間中央値は TanStack 117.12 ms、Tenkei 変更前 244.55 ms、変更後 219.15 ms。
[親行を共有する入れ子](../benchmarks/oracles/README.md#同じ親行を繰り返す入れ子の履歴)では単発の検査中央値が TanStack 8.24 ms、Tenkei 変更前 43.99 ms、変更後 18.05 ms。Day.js の浅いコピーに書き戻す条件では Tenkei が 2/2 件、TanStack が 0/2 件を検出した。修正版では同条件で両者とも誤検出なし。
[親が別で子を共有する入力](../benchmarks/oracles/README.md#異なる親が同じ子を持つ履歴)で、Day.js の浅いコピーに結果を書き戻すと Tenkei 新旧は 2/2 件、TanStack は 0/2 件を検出した。修正版の読み取りと書き戻しで誤検出は各 0/6 件。32 回生成の検査時間中央値は TanStack 187.96 ms、Tenkei 変更前 1,040.51 ms、変更後 408.30 ms。
[複数の子を持つ親](../benchmarks/oracles/README.md#複数の子を持つ親からの参照)で、元の値を行ごとに保持し、処理用の値だけ共有した。Day.js の浅いコピーへの書き戻しでは Tenkei 新旧が 2/2 件、TanStack が 0/2 件を検出した。32 回生成の検査時間中央値は TanStack 263.22 ms、Tenkei 変更前 1,732.30 ms、変更後 673.36 ms。
[共有のない配列の添字検査](../benchmarks/oracles/README.md#共有のない配列の添字検査)を変更後も両者が公開 107 件を通過し、既知 7 件と生成入力の差 47 件を検出した。入れ子の 32 回生成は検査時間の中央値が TanStack 105.24 ms、Tenkei 変更前 355.71 ms、変更後 338.07 ms。単発では改善を確認できなかった。

[行数別の初期コピーと読み手への複製](../benchmarks/oracles/README.md#行数別の初期コピーと読み手への複製)でも両者が選定 107/107、既知障害 7/7、差のある生成入力 47/47。実プロジェクトの検査中央値は TanStack 17.5 ms、Tenkei 19.2 ms。浅いコピーを上書きする Day.js の 4 条件では TanStack が 0 件、Tenkei が 4 件検出した。

[同じ配列の再生と組み込み型の判定](../benchmarks/oracles/README.md#同じ配列の再生と組み込み型の判定)では、直前と同じ配列で一部の型判定を再利用した。両者が選定 107/107、既知障害 7/7、差が出る生成入力 47/47 を通過し、丸めた月換算の差を見逃した。実プロジェクトの検査中央値は TanStack 18.1 ms、Tenkei 18.8 ms。Day.js の浅いコピーを上書きする条件は TanStack 0/4、Tenkei 4/4。

[参照表の保持を遅らせる](../benchmarks/oracles/README.md#参照表の保持を遅らせる)変更でも両者が選定 107/107、既知障害 7/7、差が出る生成入力 47/47 で一致。実プロジェクトの検査中央値は TanStack 18.4 ms、Tenkei 18.9 ms。初回の GC 後のヒープは Tenkei 新旧で 920,168 バイト減ったが、毎回生成する入れ子の検査時間は 5/12 組で短縮にとどまった。

[参照順が変わらない配列の再生](../benchmarks/oracles/README.md#参照順が変わらない配列の再生)でも選定 107/107、既知障害 7/7、差が出る生成入力 47/47 で一致。実プロジェクトの検査中央値は TanStack 18.4 ms、Tenkei 19.1 ms。Day.js で同じ入れ子配列を使う 32 回生成は Tenkei が変更前より 12/12 組で短縮したが、配列を毎回作り直す場合の短縮は 4/12 組だった。

[行または子を一つ差し替える再生](../benchmarks/oracles/README.md#行または子を一つ差し替える再生)でも両者が選定 107/107、既知障害 7/7、差のある生成入力 47/47。実プロジェクトの検査中央値は TanStack 20.4 ms、Tenkei 21.6 ms。Day.js で末尾の子を交換すると変更後の Tenkei は 12/12 組で短縮したが、変更がない入れ子配列では 11/12 組で遅くなった。

[複数の行や子を差し替える再生](../benchmarks/oracles/README.md#複数の行や子を差し替える再生)でも両者が選定 107/107、既知障害 7/7、差のある生成入力 47/47。丸めで差を隠す例を含めた固定ケースは 7/8。実プロジェクトの再測定中央値は TanStack 19.0 ms、Tenkei 19.4 ms。Day.js で末尾の子 2 件を交換した Tenkei は変更前より 12/12 組で短縮したが、TanStack の方が速かった。

[差し替え件数と一時的な Set](../benchmarks/oracles/README.md#差し替え件数と一時的な-set)では、両者が選定 107/107、既知障害 7/7、差のある生成入力 47/47。丸めを含めると固定ケースは 7/8。実プロジェクトの検査中央値は TanStack 21.9 ms、Tenkei 24.2 ms。Day.js で末尾の子 4 件を交換した Tenkei は変更前より 12/12 組で短縮したが、再測定でも TanStack の 106.27 ms に対し 246.42 ms かかった。

[同じ配列内での並べ替え](../benchmarks/oracles/README.md#同じ配列内での並べ替え)でも両者が選定 107/107、既知障害 7/7、差のある生成入力 47/47。検査中央値は TanStack 17.9 ms、Tenkei 18.7 ms。合計値を変えずに再現入力の順番を変えた場合は、Tenkei 新旧だけが平坦・入れ子の 2/2 で入力の不一致を報告した。

[断続的に同じ参照を使う入力](../benchmarks/oracles/README.md#断続的に同じ参照を使う入力)でも両者が選定 107/107、既知障害 7/7、差のある生成入力 47/47。実プロジェクトの検査中央値は TanStack 18.4 ms、Tenkei 19.1 ms。Day.js で 3 回に 1 回だけ行を共有すると Tenkei は変更前より 12/12 組で短縮。子の共有では 7/12 組にとどまり、単独評価では CPU が増えた。

[共有を解除した直後の初期コピー](../benchmarks/oracles/README.md#共有を解除した直後の初期コピー)では両者が選定 107/107、既知障害 7/7、差のある生成入力 47/47。丸めの例を含めた固定ケースは 7/8。実プロジェクトの検査中央値は TanStack 18.3 ms、Tenkei 19.0 ms。Day.js で末尾付近の子を 3 回に 1 回共有すると Tenkei は変更前より 12/12 組で短縮した。再測定では TanStack 106.43 ms、Tenkei 255.76 ms。

[初期コピーで呼ぶ関数と V8 の脱最適化](../benchmarks/oracles/README.md#初期コピーで呼ぶ関数と-v8-の脱最適化)でも両者が選定 107/107、既知障害 7/7、差のある生成入力 47/47。実プロジェクト検査中央値は TanStack 17.8 ms、Tenkei 19.2 ms。Day.js の子 4 件差し替えは Tenkei が変更前より 12/12 組で短縮し、再測定では TanStack 105.09 ms、Tenkei 238.95 ms。平坦な配列は 10/12 組で悪化した。

[平坦な行のフィールド読み取り](../benchmarks/oracles/README.md#平坦な行のフィールド読み取り)では両者とも選定 107/107、既知障害 7/7、丸めを含めると 7/8。実プロジェクトの検査時間中央値は TanStack 17.9 ms、Tenkei 19.1 ms。Day.js の平坦な 4 件差し替えでは Tenkei の変更前より短縮したのは 6/12 組で、改善は確認できなかった。

[平坦な末尾行の参照共有](../benchmarks/oracles/README.md#平坦な末尾行の参照共有)でも両者が選定 107/107、既知障害 7/7、丸めを含めて 7/8。Day.js の断続的な共有では Tenkei が 10/12 組で短縮した。再測定の検査時間中央値は TanStack 108.28 ms、Tenkei 186.72 ms。

[同じ依頼を再送する比較](../benchmarks/oracles/README.md#同じリクエストへの複数の参照)でも、配列だけのコピーで TanStack 0/2、Tenkei 2/2、深いコピーで両者 2/2 を検出した。修正版での誤検出は両者 0/6。参照を分割して二重処理する故障も両者が検出した。共有時の検査中央値は TanStack 7.50 ms、Tenkei 16.85 ms。

[生成を 32 回指定した比較](../benchmarks/oracles/README.md#生成回数と実際の呼び出し数)では、再現性確認を含めて TanStack は 38 回実行して 32 回判定し、Tenkei は 33 回実行して 33 回判定した。外部に書き込むドライバーは実行ごとに状態を初期化する。全件独立の入力を各 1 回再生した検査中央値は TanStack 9.02 ms、Tenkei 18.18 ms。

[同じ入力でクエリの順序が変わる比較](../benchmarks/oracles/README.md#同じ入力でクエリの順序が変わる場合)では、既定でドライバー側の変化を TanStack 3/6、Tenkei 1/6、モデル側を TanStack 0/6、Tenkei 1/6 検出した。Tenkei の `repeatFirst: 6` では双方 6/6 を検出した。この設定は Tenkei 独自で、先頭の履歴を訪問直後に再検査する。

[再生対象の選択](../benchmarks/oracles/README.md#再生対象の選択)では両者とも上流から移植した未実行の診断 2/2 件に成功した。指定パスを含む別ファイルも同じ ID を持つ場合、TanStack + Vitest は両方を実行し、Tenkei は指定ファイルだけを実行した。

[接頭辞の選択](../benchmarks/oracles/README.md#接頭辞を選んで実プロジェクトの失敗を再生する)は上流の 1/1 件に両者が成功した。Tenkei は再生条件が 1 組あれば自動選択し、複数あれば `--env-prefix` を求める。プロジェクト設定と一致しないときはドライバーの実行前に拒否する。2 組から明示選択して既知の障害 7 件をすべて両者で再現した。

[再生時の ID と履歴名](../benchmarks/oracles/replay.md#posix-シェルでの履歴名)も比較した。上流から移植した ID の一意性 2 条件と独自の POSIX シェルの引用 3 条件が両者で成功した。Tenkei の再生行は環境変数の代入を出力する。TanStack が続けて出力するパッケージマネージャーと CLI の引数は移植していない。

- [投入失敗後の観測](../benchmarks/oracles/README.md#投入と実行の両方が失敗する場合)には Tenkei の `settleQueue` を使える。投入ごとの失敗理由を残し、受け付けたジョブの終了も確認する。[待機上限](../benchmarks/oracles/README.md#待機上限と検出漏れ)に達した場合は `OracleQueueTimeoutError.producers` で未完了と完了済みの投入を区別できる。
- [遅延ジョブの比較](../benchmarks/oracles/README.md#遅れて届く拒否)では両者のドライバーで Tenkei の `waitForIdle` を使った。同期述語で 2 回続けて空きを確認し、上限内に確認できない場合は例外を投げる。[あとのターンで追加する処理](../benchmarks/oracles/README.md#キューが空になった後の追加)は `producers` に Promise を渡して追跡できる。TanStack の互換 API の集計には含めない。
- [Vitest の例](../examples/oracles/compat.test.ts)では `oracleProperty(options, (name, body, timeout) => test(name, body, timeout))` と書くと、ほかの法則の登録先を変更せずに実行できる。
- 法則と非同期制御だけを使う場合は `tenkei/oracles/core` から読み込める。同じ法則を両方の入口で実行し、既知の違反の検出結果が一致することを CI で確認する。
- [fastCheckCampaign](../benchmarks/oracles/replay.md) で fast-check の生成器を渡すと、探索、縮小、再生を実行できる。p-queue の同時実行数違反で 3 シードの履歴と縮小パスが両ランナーで一致した。構築履歴は第 2 引数に元の生成器を渡すと使える。[比較実験](../benchmarks/oracles/README.md#構築履歴の効果)では最初の違反が一致した。TanStack は違反後も残りのテスト単位を実行する。Tenkei はその法則の最初の違反で停止する。
- [既存の縮小パス](../benchmarks/oracles/replay.md)を使うときは元の fast-check 生成器を渡す。生成した履歴を再生する単位に対応する。
- `oracle-gaps --project tsconfig.json` は対象プロジェクトの TypeScript で変異前と各変異後の型を検査する。パス別名と再エクスポートを通じて利用側で型エラーになる変異は診断とともに `results.json` の `excluded` に残す。元から型エラーがあれば停止する。候補ごとにプロジェクトを再検査するため、大きい場合は `--only` で絞る。

## 機能別の対応範囲

| 機能 | Rust ネイティブ | Node.js と Wasm |
| --- | --- | --- |
| 法則、モデル、ドライバー、チェックポイント | `tenkei::registry` の法則メタデータと `tenkei::campaign` の名前付きチェックポイント、同期と非同期のモデルおよびドライバー、計画と途中観測の決定性検査 | Todo の `oracleProperty` が Quint の期待値を使う。TypeScript からは Wasm のキャンペーンにも接続可能 |
| 固定、構築、列挙、シード付きの履歴 | `History` と `History::generated`、Quint の `simulate` による固定シードの履歴生成 | `arbitrary`、固定履歴、構築履歴、列挙履歴。Wasm のシード付き生成器を使う |
| 実行設定と再生対象 | `tenkei::config` が接頭辞、法則 ID の登録、廃止変数、シード、倍率、法則・生成器・故障の選択を検証します。ネイティブのプロセス設定は最初に読み取った再生対象を保持します | Wasm が環境設定を検証し、Node が対象の法則、シード、パス、実行単位の実行記録を確認する |
| 順番に公開される状態 | `campaign::forward_cut` が前回の観測位置以降で最初に一致する状態を探します | TypeScript の `forwardCut` は Wasm を使い、公開状態の後戻りを検出します |
| 到達と故障校正 | 実装ドライバーの到達報告、変異ドライバー、名前付きチェックポイント。プローブの欠落、強制値、独立した到達予測を比較。観測列を改変して同じ違反を再現する校正と、計測箇所の評価回数の比率上限も検査する | Todo が重複の到達、故障ドライバー、観測列の改変を検査。Wasm のプローブと処理回数検査も利用可能 |
| 縮小と再現 | 独立モデルで再計算する操作列の削除と引数の縮小、元と縮小後の履歴を持つ JSON。別の失敗を記録し、元の失敗と一致した候補を採用する縮小 API を備える。Todo 例では候補を表す Quint の実行を組み立てて再評価。`tenkei replay` は指定したテストアダプターが履歴と目的のチェックポイントを評価したことを確認 | `oracle-replay` でシード、単位、縮小パスを再生。縮小では法則とチェックポイント、失敗理由の一致を要求する |
| 時計、順序の摂動、実行の上限 | コールバック版の `Scheduler` と Future を実行する `Runtime`。仮想時刻の上限、ターン数、同時刻の順序、キャンセルを制御する。整数の選択列による I/O ゲートの順序を Rust と Wasm で共有する。Linux の `collect --io` でテストと子プロセスのファイル・ネットワークのシステムコールを集計。Linux ゲストでは [tenkei io](io.md) で通信やディスクを含む実行を記録・再生できる | `useOracleClock` と `withOracleClock` は Wasm のタイマーキューを使う。操作順の再生は `scheduleFrom` を使う |
| ソース変異と証拠の管理 | `tenkei gap` が明示した Rust ファイル、関数、および同じクレート内で静的に解決できる関数参照の範囲内の変異を cargo-mutants で実行し、検出、生存、時間切れ、コンパイル不可を区別。明示した法則・チェックポイントをテスト出力から記録。再現経路付きの証拠で判定するモードを備える。`tenkei authored-gap` は著者と意図を記録するカタログ、一意なソース置換、既存ファイルへの unified diff を隔離したコミット済みツリーに適用し、指定した法則の違反を確認。レポート単位と変異単位の再利用、全件・抽出監査、監査不一致時の隔離、Unix ソケットのローカル実行サービスと、生存通知付きの監視。通常の完了レポートから `--gaps-of` で検出漏れを再実行し、一意な変異候補の行移動を追跡。ビルドとテストの時間上限は個別に指定。上流と同じパッチ検出規則、動的なメソッド参照やマクロ展開後の参照の追跡は未移植 | Wasm 内の Oxc が JS/TS の構文を解析する。各変異を別プロセスで適用し、再現した失敗の証跡を Wasm で判定する |
| 変異候補の選択 | `--only` が候補 ID、安定キー、実行ツールの名前で絞り込み、`--sample` と `--sample-seed` がファイル別にサンプルを選びます。`--seed` はテストキャンペーンに渡します。`--diff-base` は Git の差分に重なる候補を選びます。レポートで全候補と実行した候補を確認できます | `--source`、`--test`、`--only`、`--sample`、`--gaps-of`、`--diff-base` で対象を選択する |
| 実行時の変異計測と観測による診断 | `runtime-gap` は再現経路単位で観測や処理量を照合します。`cargo-runtime-gap` は Cargo bin/example や登録済み法則をビルドして比較を検査します。法則の自動検出では登録ファイルごとの最大比較回数から実行中の上限を設定します。一つのテストに属する経路の比較回数を通算し、同じ変異を担当する法則間の累積上限も適用します。実行中の上限を超えた場合、未変異実行の一致、時計の記録、変異の作用を検証して検出を判定します | Wasm と TypeScript で同じスイッチ、ダイジェスト、診断器、ライブおよび累積の回数上限を使えます。Node.js のアダプターはタイマーと I/O の状態に基づく無進捗を判定します。実時間、I/O、子プロセスや Worker の起動に依存する実行を比較回数による検出から除外します |
| 観測値のデータ型 | ITF と通常のキャンペーンで JSON の操作と観測値を比較する | Node.js の `encodeOracleData` で JavaScript 固有の値を Wasm に渡せる。配列・キー順・Map・Set・Error・特殊な数値に対応 |
| Lint とエージェントスキル | `tenkei lint` で無効・空のテスト、`oracleProperty` を通さない登録、モデルの環境依存、再現できないシード、プローブの形、検査を無効にするコメントを構文検査。テスト関数は import と別名、プロジェクト内のモジュールをたどって判定する | `tenkei lint` は Wasm で構文と法則を検査する。上流の推奨規則と同じ箇所を報告し、上流と同じく型解決は行わない。`oracleProperty` に `owns` がない呼び出しと空の `owns` を報告し、`--law-block` を付けるとオラクルファイル先頭の law block と契約行も検査する。`owns` の静的な読み取りは `tenkei/oracles/declarations` の `declarationsOf(path, text)` で公開する。Skills は Tenkei に同梱する |

## 新規プロジェクト

[npm 版の手順](npm.md#tenkei-と-quint-を組み合わせる)で `tenkei init orders` を実行する。依存パッケージは Tenkei のみ。既存のプロジェクトでは `tenkei/oracles` から関数を読み込み、入力生成には `arbitrary` を使う。古い生成器のシードと縮小パスは別の入力を指すことがある。移行前に反例を固定履歴に保存する。Vitest と fast-check を使う場合は [専用の入口](node.md#register-a-vitest-campaign) を参照。Vitest は [oracle-replay](node.md#replay-a-vitest-failure)、Node.js の標準テストは `tenkei oracle-replay` を使う。変異検査には Node.js のテストファイルを指定する。

## Todo の検査を再現する

依存関係と Wasm のビルド環境を用意し、リポジトリのルートで実行します。

```sh
node scripts/check-oracles.mjs
```

[検査スクリプト](../scripts/check-oracles.mjs) は Wasm をビルドし、Tenkei の lint、型検査、法則、比較・時計のテストを実行する。シード 42、パス 0 で `todo.remove_target` の履歴を再生し、同じシードで 2 回、キャッシュなしで変異を検査する。変異の識別キーと検出した法則の組み合わせを照合する。

実行ごとに `target/oracles/check-*/` の `first/` と `repeat/` に `summary.md` と `results.json` を保存する。検査が完了しても生存した変異が残る場合がある。生成プロジェクトの `npm run verify:oracles` は検出漏れがあると失敗する。

[Todo の法則](../examples/todo.oracle.test.ts) が対象とするのは `examples/todo.ts` です。

| 法則 | 検査する内容 |
| --- | --- |
| `todo.unique_ids` | Quint の履歴を実行し、重複 ID の拒否を含む各応答を Wasm で照合します。 |
| `todo.reject_invalid` | エラーメッセージと分類を検査する。コマンド全体が JSON オブジェクトでないときは `TodoCommandError.kind` が `shape`、タグや引数が不正なときは `payload` になります。拒否後も既存の Todo を更新できます。 |
| `todo.remove_target` | 2 つの非同期追加の完了順を入れ替えます。片方の削除で他方が残り、再削除では `missing` を返すことを確認します。 |
| `todo.duplicate_controls` | CLI と実行時の故障注入機能が、ともにステップ 3 で `/status` の不一致を起こすことを確かめます。 |

不正な入力は形式の検査で打ち切ります。`todo.reject_invalid` では変異によって計測地点の評価回数が増えた場合も検出するため、`work.ratio` を 1 に設定しています。出力末尾の `by work bound alone` は処理量だけで判別した件数です。処理量は実行時間と異なります。検出漏れが 0 件でも、ほかのアプリや未生成の変異については判断できません。

## 比較と再現性

[動作テスト](../examples/oracles/compat.test.ts) は値の比較、前進だけを許す状態照合、再生設定、キューの解放順、仮想時計を検査する。[法則のテスト](../examples/oracles/laws.test.ts) は固定・生成・構築履歴の再生、校正、失敗の縮小、プローブの欠落を検査する。

Node.js でTenkei の `differs` と同じくオブジェクト、Map、Set の挿入順を無視したい場合は、期待値と実測値の両方を `tenkei/data` の `encodeOracleComparison` に渡します。配列の順序、`undefined` とキーの欠落、`-0` と `0` は区別します。挿入順を検証する場合は `encodeOracleData` を使います。どちらも循環参照やアクセサーなど対応外のデータを拒否します。

## コンパイル後の法則と実行記録

[`tenkei collect`](../README.md#collect-rust-runtime-evidence) を使うと、マクロから生成された `oracle_test!` も実行時に登録できる。成功したテスト実行から `laws.json` と `tests.json` を出力し、既存の `gap --manifest ... --law-tests ...` に渡す。登録されなかったテスト、実行されなかった分岐は推測しない。法則 ID は収集する範囲で一意にする。`--exact` で一つのテストに絞ると計測結果をその実行に対応付けられる。

`--coverage` は LLVM の実測結果を `coverage.lcov` に保存する。トレイトオブジェクトの呼び出し先も記録できる。Linux の `--io` は strace の集計を `io.txt` に保存する。どちらも実際に通った経路だけが対象で、静的な所有範囲を広げない。

## Anneal と Quint

[在庫の検証例](../examples/oracles/stock.test.ts) は `tenkei/oracles` から法則登録 API と `quintChecks` を使う。Quint と Wasm で履歴を照合し、任意の `proof` にネイティブ版 Tenkei と Anneal のリクエストを指定できる。証明エラー時はテスト登録前に失敗する。公式ツールの検査に合格したレシートを返す。この例の証明範囲は売り切れ状態の Rust 関数が 0 を返すことに限る。JavaScript の予約処理は履歴と変異で検証する。

[予約アプリ](../examples/reservation/stock/src/lib.rs) で外部クレートを使う場合は、同じ関数を構成ごとに検査できる。[`check-anneal-features.sh`](../scripts/check-anneal-features.sh) は外部依存を外して予約条件を証明する。[`check-kani-features.sh`](../scripts/check-kani-features.sh) は外部クレートを有効にし、定員と予約数をそれぞれ `u32`、二重予約の有無を `bool` として全組み合わせを検査する。定員に達した状態で予約を受け付ける誤りを外部クレート側に入れた場合も検出する。

通常は Rust をそのまま Anneal に渡す。外部依存などで対象外の処理は、元の実装を呼ぶ Kani ハーネスで検査する。`quintChecks` と `runRustChecks` は `rustChecks` に検証結果を一件ずつ返す。再構成を明示した場合、`bounded_comparison` は元の呼び出しと判定結果を比較した Kani の有界検査、`reconstructed_decision` は再構成した関数に対する Lean 証明を表す。元のクレート全体の証明には、直接検証したレシートのスコープを確認する。

## 継続している移植

- Rust の変異検査は Cargo のテスト実行単位でベースラインを判定します。明示した法則と libtest の対応から、法則別にベースラインを検査して失敗した法則の候補を保留できます。`--discover-laws` で Cargo のソースから `tenkei::oracle_test!` による登録を検出できます。検出した法則はソースファイルと法則 ID で識別します。Cargo が対象のハーネスに渡す `cfg` を使い、条件付き登録やモジュールを解決します。同一スコープで一意に解決できる `use` の別名を扱います。任意のマクロ展開は継続課題です。
- Rust の所有範囲の解決は、同じクレート内で構文から一意に追える経路を扱います。明示した型やフィールドから一意に判別できる inherent メソッドも追跡します。モジュール直下のワイルドカードは、同一クレート内で一意に解決できる場合に追跡します。関数の所有範囲は Cargo 本体ターゲットの `cfg` を使って解決します。cargo-mutants 27.1.0 の候補列挙では `cfg_attr` の `path` だけで到達するファイルが対象から外れます。動的ディスパッチ、一般の型推論、マクロ展開後の参照は引き続き照合しています。
- TypeScript はスコープ内のグローバルタイマーと `fetch` を制御できます。明示的に連携した子プロセスと Worker から、途中経過と完了時の比較回数や変異の作用を親の経路に取り込みます。計測済みの子は、ラッパーで比較回数の自動公開と独立した打ち切りを有効にできます。入れ子の起動では各親が直近の子の打ち切りを検証し、ルートへ伝えます。Node.js では、ファイルとトークンの位置を指定して子の ESM に比較、論理演算子（`&&`、`||`、`??`）、前置 `!`、真偽値リテラルの変異を挿入できます。親が指定した Node.js 起動引数を使えば、子のエントリーポイントより先に計測を設定し、静的 import も対象にできます。Node.js のファイルとストリームの読み込み、ESM、ファイル属性、ディレクトリ一覧、環境変数をランナーが記録し、記録した入力に変更があるか CLI で確認できます。`runtime-gap --node-cache` を指定すると、入力と実行計画が一致するベースラインと変異実行を個別に再利用します。`--audit-reuse` または `--audit-sample` で再実行と証跡の照合ができ、食い違った実行のキャッシュを隔離します。起動引数も環境も指定できない子への変異設定の伝播、その他の変異演算子とモジュール形式、渡されたファイルディスクリプター経由のアクセスなどの追跡は移植を続けています。

CLI のオプションは `tenkei oracle-gaps --help` で確認する。検証範囲は該当する法則とテスト入力に限られる。旧ランナーの設定ファイル、履歴や変異の識別キーの互換性は保証しない。

[マクロで生成する予約判定](../examples/anneal/diagnostics.rs) は `node scripts/check-anneal-diagnostics.mjs` で検証する。エラー表示などの実装が証明対象から到達不能だと Anneal が確認できる場合に限り、`--exclude-trait` で `core::fmt::Debug`、`core::fmt::Display`、`core::error::Error` を個別に除外できる。TypeScript では `excludeTrait` に名前または配列を渡す。関数選択や `wholeCrate: true` との併用はできない。結果が `crate_verified` でも除外した実装は未証明なので、`scope.excluded_traits` と `excluded_items` を確認する。

外部依存を有効にしたまま[手続きマクロが生成した関数](../examples/reservation/generated/src/lib.rs)を検証するには、[実験的な検証手順](expanded-proofs.md#prove-a-function-generated-by-a-procedural-macro)で `tenkei prove-expanded` を使う。TypeScript では `quintChecks` の `expandedProof` に設定し、`expansion.receipt` で証明範囲を確認する。信頼できるパッケージで実行する。オフラインでもビルドスクリプトや手続きマクロは動作する。

[別クレートを呼ぶ予約判定](../examples/reservation/checkout/src/lib.rs)には [`--inline-scalar`](expanded-proofs.md#check-a-rule-that-calls-another-crate) を指定できる。TypeScript は `inlineScalar: true` を渡す。真偽値と 64 ビットまでの固定幅整数を使った判定を MIR から取り出す。生成した関数を再コンパイルし、両方の MIR から同じ式が得られることを確認する。

最適化後も呼び出しが残る場合は Cargo に依存先の MIR を出力させ、呼び出し元の MIR が変わっていないことを確認する。別クレートの `#[inline(never)]` 関数もたどれる。`--function dispatch` の例では、予約済みかどうかで関数ポインターの参照先が変わる。各分岐で選ばれた関数の MIR は `callees` に残る。呼び出しの深さは 24 段、基本ブロックの訪問回数は合計 128 回まで。

`--function cart_route --inline-scalar` は、値を受け取る固有メソッド `Cart::decide` から `fn(&Cart) -> bool` の呼び出しをたどる。重複なら `Cart::reject`、新規なら `<Cart as Book>::pending` を選ぶ。コンパイラがインライン化しなくても、展開後の実装と受け手の型、メソッド名を照合し、特定できた各関数を `callees` に記録する。同じクレート内の非ジェネリックな構造体と実装が対象で、MIR の候補が複数ある場合は証明前に停止する。

`--function policy` の例では、`&dyn Policy` の具体型を分岐ごとに特定し、マクロ展開後の実装と照合する。検証対象のクレート内に構造体と実装があり、メソッドを一意に特定できる場合に対応する。共有参照 `&self` から真偽値や整数の名前付きフィールドを読み出せる。ローカル変数の構造体を `&mut dyn Book` として借りた場合、`&mut self` による入れ子のフィールドへの書き込みも分岐ごとに追跡する。

`optional` と `checked` では、呼び出し元で分岐ごとに組み立てた `Option<bool>` と `Result<bool, u8>` をトレイトのメソッドに渡す。Tenkei は実際のバリアントに対応する `match` の分岐をたどり、中の値を取り出す。中身は対応するスカラー型に限る。検証対象の公開関数の戻り値は真偽値とする。

`cart_owned`、`cart_shared`、`cart_update` は `Cart`、`&Cart`、`&mut Cart` を直接受け取る。公開モジュールまたはクレート直下で定義した型引数のない公開構造体の名前付き公開フィールドを宣言順にたどり、入れ子の `cart.stock.ready` と `cart.duplicate` を証明の引数にする。Kani は同じ値から元の引数を作り、戻り値を比較する。

`--function cart_update --inline-scalar --changed 0.stock.ready` を指定すると、最初の可変参照引数の在庫フラグが呼び出し前後で変化したかを検証する。先頭の番号は展開前の引数を 0 から数える。TypeScript では `inlineScalar: true` と `changed: "0.stock.ready"` を指定する。付属の仕様では、在庫があり重複予約でない場合に限りフラグが変化する。`0.duplicate` も同様に検証できる。戻り値と各フィールドは別々に検証する。`--changed` は整数の変化量や増減の方向を区別しない。

[倉庫の例](../examples/reservation/checkout/src/warehouse.rs) では、型の宣言と実装が異なるモジュールにある。`--function warehouse::prelude::reserve --inline-scalar --changed 0.allocation.available` を使うと、在庫があり新規注文のときだけ在庫フラグが変化することを検証する。Kani は公開名の `reserve` を呼び出す。レポートの `definition` は MIR の宣言元 `warehouse::orders::claim` を示し、Anneal は再構成した `reserve` を証明する。

`equivalence.harness` の型が `original::warehouse::orders::Cart` と `original::warehouse::prelude::Allocation` であることを確認する。後者は非公開モジュールで宣言した `warehouse::inventory::Stock<bool>` の公開名である。Kani が外部から構造体を作れるように、各フィールドを公開し、型には公開パスを用意する。`crate`、`self`、`super` のほか、同じクレート内の名前変更、ワイルドカード、再エクスポートの連鎖をたどる。スカラー、構造体、メソッドの実装対象には型エイリアスを使える。型引数を具体化できる場合は、型エイリアスと完全修飾した関連型をたどれる。倉庫の例では `Allocation` → `OnHand<Warehouse, 0>` → `<Warehouse as Supply<0>>::Item<Stock<Available>>` の順に解決する。ゾーン 0 では `Registered` の実装と `Tracking<0, State = bool>` の制約を確認する。ゾーン 0 の実装は `Stock<bool>` と `bool`、ゾーン 1 の実装は `u32` と `u8` を使う。型エイリアスとジェネリック関連型には型、ライフタイム、整数・真偽値のリテラルを渡せる。実装の型・定数パラメーターはレシーバー、レシーバーの型引数、トレイト引数から直接決まる必要がある。対応するスカラー型の `Copy` を認識し、それ以外の境界はクレート内で実装が一意に決まることを確認する。同じクレート内のトレイト境界と `where` 句の関連型の等値制約をたどり、入れ子の構造体のフィールド型を具体化できる。内部の呼び出しや関連型を解決する際は、高階トレイト境界や外部トレイト実装、任意の定数式を一般には扱えない。MIR の直接変換ではデストラクターの後処理に未対応。複数のワイルドカードから同名の異なる型が見つかる場合は、使う型を明示的にインポートする。

公開関数自体がジェネリックな場合は、`--function 'warehouse::prelude::accept::<bool, false>' --inline-scalar` のように型と定数を指定する。TypeScript の `proveExpanded` でも同じ文字列を `function` に渡し、`inlineScalar: true` を指定する。`mir` は `warehouse::inventory::decide` の元の MIR、`specialized_mir` は引数を代入した結果。Kani は指定した公開関数の呼び出しと再構成した判定の一致を調べる。第2引数を `true` にすると Kani の比較は通るが、重複注文を要求するため Anneal の仕様検証に失敗する。

公開関数の定数引数には `{ warehouse::prelude::is_retry(1 + 1) }` のような式を渡せる。信頼できる式に限り、型や関数はクレートのルートから公開パスで指定する。Cargo のメタデータを使って Rust コンパイラが定数を評価し、公開関数の高階トレイト境界や外部トレイトの制約も検査する。`function` に指定した式と `selected_item` の評価結果を照合する。Kani の `same_item` は両者が同じ関数項の型であることを要求する。`{ cfg!(kani) }` などで値が異なれば、証明前にコンパイルエラーになる。具体化後の型と値、および関数本体は MIR の対応範囲に限られる。

具体化した公開関数から、同じクレート内のジェネリックなメソッドや関数をたどれる。倉庫の例では `Stock::<bool>::can_take::<bool>` が在庫と重複を判定する。`callees` にはコンパイラの出力、`specializations` には呼び出しごとに型・定数を代入した MIR を記録する。`matches` の `const EXPECTED` が在庫では `const true`、重複では `const false` になることを確認する。証明の範囲は検査した具体的な呼び出しに限られる。

`--function finalize --synthesize --changed 0.ready` は、別クレートのトレイト実装が `Drop` で在庫を更新する例を検証する。TypeScript では `proveExpanded` に `synthesize: true` と `changed: "0.ready"` を指定する。Kani が各入力で真と偽の両方の到達可能性を調べ、結果が一意に決まる場合だけ判定関数を生成する。`synthesis.inputs` の先頭を上位ビットとして `00`、`01`、`10`、`11` の順に `synthesis.outcomes` を読む。在庫があり重複がない `10` だけが真になる。別の Kani ハーネスが元の関数と生成した判定を比較し、Anneal が判定を Lean 仕様と照合する。更新を削除すると戻り値の検証は通ってもフィールドの検証は失敗する。

`--nonzero` は各整数をゼロか否かで分類する。元の整数型で検査し、同じ分類で両方の結果が生じる場合や到達不能な行がある場合は停止する。検証範囲は Kani の前提と展開上限内で選択した観測に限られる。任意のパニック時の後処理や外部 I/O 全体は保証しない。

`--function transfer --inline-scalar` は移動元と移動先の在庫を別々の可変参照で受け取る。`--changed 0.ready` と `--changed 1.ready` で、移動元に在庫があり移動先が空のときだけ両方のフラグが変わることを個別に確かめる。`&mut dyn Relocate` の実装が引数の順序を入れ替えてヘルパーに渡しても、更新を元の引数まで追跡する。`callees` で実装と2つのヘルパーを確認できる。呼び出し先を特定でき、各可変参照が別の構造体を指す場合が対象。

数量同士を比較する場合は `--function reserve_online --synthesize --predicate 'arg0 > arg1' --predicate arg2` と指定する。TypeScript では `synthesize: true, predicates: ["arg0 > arg1", "arg2"]` を使う。Kani は在庫総数と予約済み件数を元の `u32` 型で検証し、Lean には空きの有無と重複フラグをこの順で渡す。`equivalence.harness` で入力順と比較式を確認する。重複フラグを省くと結果が一意に決まらないため検証は停止する。`--nonzero` とは併用しない。

条件が7個以下なら `synthesis.prefixes` に全行を記録する。8個以上なら先頭3ビットから始め、結果が一意に決まらないグループを分割する。例えば `010` は先頭が `010` の全入力を表し、結果は `synthesis.outcomes` の同じ位置にある。分割後のグループ数が128を超える場合は証明を停止する。先に判定できる条件を前に置くか、論理式で条件をまとめる。

`--function ship --inline-scalar --delta 0.units=-1 --nonzero` では、成功時に在庫が 1 個減り、拒否時に在庫が変わらないことを Kani で検証する。更新前後の値をそれぞれ `i128` に拡張してから差を求めるため、0 個から 255 個への折り返しも検出できる。`--nonzero` を指定すると、Kani は元の `u8` 全域で戻り値を照合し、Anneal は `units != 0` と重複フラグを受け取る判定式を証明する。増減量の検証は Kani が担当する。数量の大小によって判定が変わる場合は `--nonzero` を外し、整数を受け取る Lean の仕様と証明を用意する。

`stock_option` は値と `None` を選ぶ真偽値、`stock_result` は共通の値と `Err` を選ぶ真偽値を受け取る形に展開する。`stock_code` のように成功値とエラー値の型が異なるときはエラー値を3番目に渡す。対応は `equivalence.harness` で確認できる。各 `Option` または `Result` 引数につき経路数は2倍になり、全経路で128ブロックの上限を共有する。

補助関数はスカラー値、名前付き構造体、スカラーを持つ `Option` と `Result` を返せる。`via_option` と `via_result` は `?` による早期リターンを扱い、在庫がないときは呼び出し元の `unwrap_or(false)` で予約を拒否する。コンパイラが挿入する `assume` の条件がその経路で真だと確認できなければ、証明を停止する。`via_record` は在庫を値渡しし、`via_count` は補助関数が返した予約数がゼロかを判定する。

`twice` は予約後の再予約を拒否できるか、`after` は共有参照から更新後の状態を読めるかを検証する。ローカル変数の更新を確かめるには `observe` のように予約済みフラグと在庫の値を戻り値の条件に含める。任意の参照の別名関係やヒープ上の構造は対象外。

`--function all_rules` はループ、`--function recursive` は再帰で在庫と重複を検査する。固定された整数カウンターの加減算を追跡し、到達する分岐をすべて展開できる場合に検証する。カウンターのオーバーフロー、呼び出しの深さや基本ブロックの訪問回数の上限超過があれば、途中の結果で証明書を発行せずに終了する。任意の反復回数について停止性を証明する機能はない。

[予約の実装例](../examples/reservation/checkout/src/lib.rs)で `--function order` を指定すると、引数とは逆の順序で宣言したフィールドから在庫と予約済みフラグを読み出す。`--function gate` は定数のゲートと入力から構築したゲートを切り替える。`inventory` の整数フィールドは Kani で等価性を検査する。同梱の Lean 仕様は真偽値 2 個を引数に取るため、整数版の証明には別の仕様と証明が必要になる。

このモードでは公開関数を指定し、Kani 0.68.0 もインストールする。元のパッケージを一時プロジェクトから参照し、同じ入力に対する戻り値または指定フィールドの変化の有無を Kani で照合する。生成したコードは `equivalence.harness` で確認できる。不一致があれば Anneal の実行前に終了する。CI では在庫の比較を変更すると不一致になることを確認する。

Lean が証明する対象は再構成した関数に限る。Kani の検査はホスト環境や `cfg(kani)`、一時プロジェクトでの依存解決に影響される。MIR 変換自体の正しさや副作用まで証明するものではない。

Tenkei は Cargo のリリースビルドと展開後の関数を単独でコンパイルし、関数名のモジュール部分を除いてコンパイラーが出力した MIR のテキストを照合する。変数の参照先が変わった場合などに差を検出できる。この照合はコンパイラーの等価性証明ではない。Anneal の証明対象は切り出した関数に限られる。外部呼び出しを含む経路は別途 Kani などで検査する。

[予約判定](../examples/anneal) は Anneal で crate 全体を検証する。[在庫管理](../examples/kani/inventory.rs) は Kani で注文履歴と各遷移を検査する。両者は別の検証で、Kani の成功は Anneal の証明範囲を広げない。記録済みの履歴は [quintChecks](../examples/oracles/recording.test.ts) に渡せる。
