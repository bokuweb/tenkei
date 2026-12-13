# Tenkei で Playbook の実装を検証する

旧版の `tenkei replay <ITF>` と `tenkei decode` は専用の `playbook` 実行ファイルに移動した。差分の項目は `field` から JSON Pointer の `path` に変わった。

Quint で操作列と期待値を定義し、同じ操作を各実装で再生する。Rust の比較関数が初期状態をステップ 0 として、各ステップの実測値を期待値と照合する。

## 1. 検証環境を用意する

macOS または Linux で Node.js 24 以上、SQLite が使える Python 3、安定版 Rust と Cargo、rustfmt、Clippy を用意する。初回は npm と Cargo の依存関係の取得に加え、Quint が Rust 評価器を取得するために GitHub Releases への接続が必要になる。リポジトリのルートで次を実行する。

```sh
npm ci --ignore-scripts
npm run test:playbook
```

Quint 0.33.1 と TypeScript のバージョンは [package-lock.json](../package-lock.json) に固定している。[check-playbook.sh](../scripts/check-playbook.sh) は型検査とリリースビルドのテストを実行し、Rust、TypeScript、SQLite の順に各ケースを再生する。

| 固定ケース | 確認するルール |
| --- | --- |
| `revokedReplayTest` | 権限剥奪後の再送は 403 になり、保存状態と監査件数が変わらない |
| `authorizedReplayTest` | 後続の保存があっても、再送には最初のレシートを返す |
| `operationMismatchTest` | 操作 ID を再利用して名前や指定 revision を変えると、元のレシートを保持して拒否する |
| `conflictTest` | 古い revision で失敗しても、修正後に同じ操作 ID を使える |
| `unchangedTest` | 同じ名前の保存で revision は変わらず、再送を含めて監査記録は 1 件だけ増える |
| `revokedSaveTest` | 権限を繰り返し剥奪しても、保存時には競合より権限を先に判定する |

さらにシード 42 で最大 20 ステップの操作列を 40 回シミュレーションし、監査件数とレシート数の一致などを検査する。このうち 4 トレースを実装で再生する。最後の故障注入で両言語が同じ差分を検出し、全体が終了コード 0 で終われば成功。

## 2. 仕様にケースを追加する

例として、現在より先の revision を指定した保存を拒否するケースを作る。[playbook.qnt](../specs/playbook.qnt) の最後の `}` の直前に追加する。

```quint
  run futureRevisionTest = init("playbook.future_revision_conflicts")
    .then(save({ operationId: "future", expectedRevision: 2, name: "Other" }))
    .expect(observation == observe(409, "CONFLICT", NoReceipt, initial, 0))
```

名前の末尾を `Test` にすると `npm run test:playbook` が自動で再生する。ルール名は `init` に渡す。英数字、ピリオド、ハイフン、アンダースコアを使い、1～128 文字に収める。拒否時はステータスに加えて、レシート、保存状態、監査件数も確認する。

追加したケースだけを試すには次を実行する。

```sh
cargo build --locked --release --example playbook
node_modules/.bin/quint test specs/playbook.qnt --match='^futureRevisionTest$' \
  --seed=1 --out-itf=target/future.json
target/release/examples/playbook replay target/future.json
node examples/playbook/replay.ts target/future.json target/release/examples/playbook
```

両方で `verified 1 step (playbook.future_revision_conflicts)` と表示される。新機能なら、実装前に期待した差分が出ることを確認する。実装後も同じファイルを再生する。

| 変更内容 | 変更箇所 |
| --- | --- |
| 業務ルール | Quint の action、[Rust](../examples/playbook/playbook.rs)、[TypeScript](../examples/playbook/playbook.ts)、[SQLite](../examples/sqlite_driver.py) |
| 操作や入力形式 | [ITF の型](../examples/playbook/itf.rs)、[Rust CLI](../examples/playbook/main.rs)、[TypeScript ドライバー](../examples/playbook/replay.ts) と各実装 |
| 観測項目 | Quint の `Observation` と `observe`、ITF の変換、各実装の実測、[Observation](../examples/playbook/observation.rs) と [compare](../src/lib.rs)、[CLI テスト](../examples/playbook/cli.mjs) |

## 3. 自分の実装を接続する

[SQLite の例](../examples/sqlite_driver.py) を参考に、標準入力から JSON を読み取るプログラムを用意する。許可されたテスト専用環境を使う。各トレースで初期化や権限剥奪を行うため、実データとは分離する。

1. 標準入力から次のような操作の配列を読む。ドライバーには期待値を渡さない。

   ```json
   [{"tag":"Start"},{"tag":"Save","value":{"operationId":"save-1","expectedRevision":1,"name":"Updated"}},{"tag":"Revoke"}]
   ```

2. `Start` で初期状態を作る。操作を順番に実行し、実行直後の応答、保存先の状態、監査記録を取得する。初期状態も含めて 1 操作につき 1 件を返す。

   ```json
   [
     {"status":0,"code":"","responseRevision":null,"name":"Initial","revision":1,"version":1,"auditCount":0},
     {"status":200,"code":"","responseRevision":2,"name":"Updated","revision":2,"version":2,"auditCount":1},
     {"status":204,"code":"","responseRevision":null,"name":"Updated","revision":2,"version":2,"auditCount":1}
   ]
   ```

3. 標準出力にはこの配列だけを書き、終了コード 0 で終える。レシートがないときは `responseRevision` に `null` を指定する。数値は 0 以上の安全な整数、`status` の上限は 65535。ログは標準エラーに出し、測定不能なら非ゼロで終了する。
4. 次の例の `python3 examples/sqlite_driver.py` を自分の実行コマンドに置き換える。

   ```sh
   npm run test:playbook -- --driver python3 examples/sqlite_driver.py
   ```

ドライバーはトレースごとに別プロセスで起動する。子プロセスごとの制限時間は 30 秒。Rust の JSON 入力は期待値と実測値を合わせて 16 MiB まで。Node.js 側の子プロセス出力にも 16 MiB の上限がある。

## 4. 差分を調べる

次のコマンドは権限剥奪後に再送を許す不具合を再現する。

```sh
target/release/examples/playbook replay fixtures/playbook-revoked-replay.itf.json --allow-revoked-replay
```

```json
{"law":"playbook.replay_requires_current_access","step":3,"path":"/code","expected":"FORBIDDEN","actual":""}
```

- 終了コード 1 は不一致。標準エラーの `law` と `step` から、該当する ITF の `states[3]` と直前の状態を調べる。最初の差分だけを報告するので、修正後に再実行する。
- 終了コード 2 は入力や実行のエラー。ITF の形式、ドライバーの出力、バイナリのパスを確認する。
- Playbook の形式を検査して比較する場合は `target/release/examples/playbook compare` の標準入力に `law`、`expected`、`actual` を持つ JSON オブジェクトを渡す。Quint の既定の Rust 評価器が出力する `#meta.status = "ok"` の ITF を使う。旧形式の ITF には各状態の `law` がないため、更新済みの仕様から再生成する。Rust の関数は `compare(&law, &expected, &actual)` と呼ぶ。

生成ケースで失敗したら、次のコマンドで操作列を再生成する。ログに表示されたファイル名を使う。

```sh
node_modules/.bin/quint run specs/playbook.qnt --init=explore --invariant=consistent --seed=42 \
  --n-threads=1 --max-samples=40 --max-steps=20 --n-traces=4 --verbosity=1 \
  --out-itf='target/seq-{seq}.json'
target/release/examples/playbook decode target/seq-0.json
```

## 5. 変更を確認する

権限剥奪ケースの仕様や ITF 形式を意図して変更した場合だけ、[共有ファイル](../fixtures/playbook-revoked-replay.itf.json) を更新し、差分を確認する。

```sh
./scripts/generate-playbook.sh
git diff -- fixtures/playbook-revoked-replay.itf.json
```

最後に `npm run test:playbook` を実行する。[GitHub Actions](../.github/workflows/check.yml) も同じ検証を実行する。対象は逐次実行した操作列であり、並行更新や実サービスの永続性は別途検証が必要になる。
