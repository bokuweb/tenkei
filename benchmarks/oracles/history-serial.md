# 複数キーの更新を直列実行で説明できるか

[Fjall #346](https://github.com/fjall-rs/fjall/pull/346) の修正前には、楽観的トランザクションが
`size_of` で読んだキーの競合を見落とした。[前回](history-db-version.md)と同じ不具合 1 件を
複数キーの更新で 5 通り再現した。[修正前](https://github.com/fjall-rs/fjall/commit/f133f08f639380da4eb2c7013feaf1012e508520)
と[修正後](https://github.com/fjall-rs/fjall/commit/75afff379c8466541d112f59a18d0e091f9652c3)
はともに 3.1.13。両エンジンとも履歴で 5/5 を検出し、単独検出は 0 件だった。

| [実測結果](history-serial.json) | TanStack Oracles 0.0.7 | Tenkei |
| --- | ---: | ---: |
| 最終状態で検出 | 4/5 | 4/5 |
| 読み取りと書き込みを含めて検出 | 5/5 | 5/5 |
| 正常例の誤検出（各判定） | 0/9 | 0/9 |
| 28 回の Vitest 起動を含む合計時間の中央値 | 8.656 秒 | 9.264 秒 |

正常例は修正後 7 例と修正前の get、independent。macOS arm64、Node 24.24.0 で 3 周した合計時間は
上流が 8.675、8.516、8.656 秒、Tenkei が 9.264、9.098、9.344 秒。プロセス起動と一時 DB の作成を含み、
監査単体の性能差は分からない。

## 何を検出したか

[ドライバー](fjall-version/serial.rs)は全員が読み終えてから順にコミットする。
A は y、B は x を読み、未作成または長さが 2 未満なら自分のキーとその複製に同時に 22 を書く。
毎回、独立した一時 DB を使い、各試行直後に全キーのバイト列を同じ読み取りトランザクションで確認する。

- skew、reverse、missing は通常順、逆順、全キー未作成。修正前は双方が成功し、修正後は後続が拒否された。
- repair は skew の後で全キーを 1 に戻す。最終状態は同じでも、修正前の A と B が共に古い値を読んだ事実は残る。
- cycle は A が y、B が z、C が x を読み、それぞれ x、y、z と複製を更新する。修正前は A → B → C → A の順序が必要になる。1 件ずつ除いてその書き込みも取り除いた 3 組はすべて直列化できる。3 件全体では 6 通りとも成立しない。修正後は C が拒否された。
- get は読み取りを get に替え、両版で B が拒否された。independent は自分のキーを読み、両版で両方が成功した。

[共通の Vitest テスト](history-cases/serial.test.mjs)は seed 42、path 0、固定入力 1 回、DB プロセスの完了待ち上限 5 秒。
7 ケース × 2 版 × 2 判定を各エンジンで実行し、全試行の成否、スナップショット、履歴の一致を確認する。
最終状態では複製の一致と、相互依存する全員が同時に更新していないことを調べる。
履歴では JS がコミット済み取引の順列を列挙し、全読み取りと最終値を説明できるかを判定する。
Rust の監査結果と返された順序は別に照合する。両者が共通の判定を報告できるかを測ったもので、自動探索の比較は残る。

## 任意のアプリの履歴を調べる

[SerialHistory](../../src/verification/serial.rs) を Rust で JSON から直接デシリアライズして
`audit()` を呼ぶ。Wasm では同じ JSON 文字列を `auditSerial` に渡す。

```json
{"initial":{"x":1,"y":1},"transactions":[
  {"id":"a","reads":{"y":1},"writes":{"x":2}},
  {"id":"b","reads":{"x":1},"writes":{"y":2}}
],"final":{"x":2,"y":2}}
```

この例は `{"serializable":false,"order":null}` を返す。成立するときは説明できる ID 順を 1 つ返す。
全キーを初期・最終状態に列挙し、値を u64、未作成と削除を null で表す。JS の安全整数範囲を超える値は元の JSON 文字列で渡す。
中止した試行は除き、コミット済みの 1〜8 件を対象とする。各取引は全更新前の状態を一度読み、一括で書く。
この比較では同じ値に写る変更、途中の再読み取りを扱わない。[範囲検索と実時間順序](history-range.md)は別途 redb で検証した。各試行直後の観測ではコミット中の一時的な部分更新を排除できない。

## 再実行

```sh
npm ci --ignore-scripts
npm ci --prefix benchmarks/oracles --ignore-scripts
npm run oracle:typecheck
cargo test --locked --lib verification::serial
cargo test --locked --test fjall_serial -- --ignored
CI=true node benchmarks/oracles/history-serial.mjs --check
```

最後のコマンドは単一キーの初期値・最終値を null、0、1、2 取引の各読み書きを省略または同じ 3 値とした
3² × 4⁴ = 2,304 通りも照合する。これらは OSS の検出数から除いた。
