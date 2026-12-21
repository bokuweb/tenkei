# p-queue の開始順とキャンセル理由を再生する

p-queue 9.3.0 の既知の不具合 2 件を 9.3.5 と比較した。[入力を消費する比較](history-queue.md)と同じ再入と中止の事例で、独立した不具合の総数には加えない。今回はドライバーが履歴を変更しない。モデルが出力を並べ替える場合と、呼び出し側がエラーの独自フィールドを使う場合を調べた。

[共通のテスト](history-cases/output.test.mjs)を [Vitest で実行](history-output.mjs)した。各条件は seed 42、path 0、固定履歴 1 件、縮小なし。各版・各エンジンで 5 回ずつ実行し、各回でドライバーと判定が 1 回ずつ走ったこと、実際の出力、判定時の値、失敗時の再生パスを検査した。表の各欄は旧版での検出回数と修正版での誤検出回数。分母はそれぞれ 5 回。

| 判定 | Oracles 0.0.7 | [Tenkei 修正前](history-output-before.json) | [Tenkei 修正後](history-output.json) |
| --- | ---: | ---: | ---: |
| copy　開始順をコピーしてソート | 5 / 0 | 5 / 0 | 5 / 0 |
| sort　開始順をその場でソート | 0 / 0 | 5 / 0 | 5 / 0 |
| count　開始件数のみ | 0 / 0 | 0 / 0 | 0 / 0 |
| project　ドライバーでエラーコードを抽出 | 5 / 0 | 5 / 0 | 5 / 0 |
| retry　タイムアウトなら再試行するか | 5 / 0 | 0 / 0 | 5 / 0 |
| code　キャンセルのコードと一致するか | 5 / 0 | 5 / 5 | 5 / 0 |

並列数を 1 にしてジョブ 0 を投入し、最初の active イベントでジョブ 1 を投入した。開始順は旧版で [1, 0]、修正版で [0, 1]。モデルは開始したジョブの番号を昇順にして期待値を作る。Oracles ではモデルと判定が同じ配列を読むため、モデルが sort すると旧版の順序も書き換わった。Tenkei は別々にコピーする。これはモデルの副作用への耐性の差で、モデルが toSorted を使えば両者とも検出する。どちらのモデルも欠落や重複を検査しない。

中止の例では開始時にジョブ自身がキャンセルし、次のイベントループでタイムアウトを返した。旧版の呼び出し側には ETIMEDOUT、修正版には CANCELLED が届いた。修正前の Tenkei は structuredClone で Error.code を失い、どちらも undefined として判定した。retry は両版で再試行不要と判断し、code は両版で失敗した。Tenkei は観測値と判定用のコピーに列挙履歴と同じ処理を使うよう修正した。[回帰テスト](observation.test.mjs)ではエラーのサブクラス、非列挙の cause、Map 内の同じ参照、モデルと校正の独立性も検査する。

## 実行時間

Node.js 24.24.0、Vitest 4.1.12、fast-check 4.10.2 を使った。各行は 6 条件 × 2 版 × 5 回の計 60 実行の中央値と範囲。各回で新しい Vitest プロセスを起動し、エンジンの順を交互に入れ替えた。修正前後の測定は一部並行した。ホストの負荷が高く、起動時間のばらつきが大きい。失敗報告の回数も異なるため速度差は判定できない。

| 測定 | エンジン | 起動込み ms | Vitest 報告 ms |
| --- | --- | ---: | ---: |
| 修正前 | Oracles | 731.5（566〜2281） | 7.84（5.92〜92.33） |
| 修正前 | Tenkei | 823（626〜1985） | 20.18（10.12〜103.38） |
| 修正後 | Oracles | 777.5（557〜2941） | 7.67（5.41〜166.10） |
| 修正後 | Tenkei | 840.5（622〜2827） | 21.93（10.27〜177.73） |

## 再実行

[準備手順](README.md)に沿って依存関係と npm ビルドを用意し、ルートで実行する。

```sh
node --test benchmarks/oracles/observation.test.mjs
node benchmarks/oracles/history-output.mjs
```

修正前は同じワークスペースの別ディレクトリで npm/laws.ts だけを元に戻してビルドする。LOCAL_CORE は比較に使うモジュールを指定する。--baseline は検査する期待値と出力先を切り替える。

```sh
base=$(mktemp -d target/output.XXXXXX)
mkdir -p "$base/target"
cp -R npm ts "$base/"
cp -R target/tenkei-wasm "$base/target/"
git show 773ba63014abee57a50afe0fe62a6a7fe778563f:npm/laws.ts > "$base/npm/laws.ts"
node_modules/.bin/tsc -p "$base/npm/tsconfig.json"
LOCAL_CORE="$base/npm/dist/npm/oracle-core.js" node benchmarks/oracles/history-output.mjs --baseline
```
