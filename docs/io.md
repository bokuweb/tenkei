# 外部 I/O を記録してオフラインで再生する

Node.js 24 以降、または Web Crypto を使えるブラウザーの HTTPS ページか localhost で実行する。テスト用のサービスとデータを使う。記録時には実際にリクエストや書き込みが発生する。

## ドライバーを記録する

`recordIO` の中では通常の `fetch` を使う。ファイルやデータベースなどの操作は `io.call` に渡す。操作名と入力に、結果や副作用を左右する引数をすべて含める。

```ts
import { readFile } from "node:fs/promises";
import { recordIO, replayIO, type IOContext } from "tenkei/io";

async function driver(io: IOContext) {
	const path = "package.json";
	const [file, response] = await Promise.all([
		io.call("readFile", { path }, async () => new Uint8Array(await readFile(path))),
		fetch("data:application/octet-stream,%00%FF"),
	]);
	return [file.length, ...new Uint8Array(await response.arrayBuffer())];
}

const { value, tape } = await recordIO(driver);
const saved = JSON.stringify(tape);
const replayed = await replayIO(JSON.parse(saved), driver);
console.log(value, replayed);
```

両方の配列にファイルのバイト数、0、255 が並ぶ。再生時はファイルを読まず、通信もしない。ブラウザーではファイル読み込みの代わりに IndexedDB などの操作を渡せる。実際の HTTP サーバーを停止してから再生する例は [テスト](../ts/io.test.ts) にある。

`io.call` のコールバックは再生時に一度も実行されない。コールバックの中で別の `io.call` やグローバルの `fetch` を呼ぶと、その内側の記録が余る。外部操作を一度だけ包む。ドライバー内部の状態更新はコールバックの外で行う。

## 失敗と順序を再生する

すべての操作の完了をスコープ内で待つ。失敗も残したい場合は、ドライバー内で例外を捕捉して観測値に変換する。ドライバー自身が例外を投げると `recordIO` も例外を返す。

並列処理の一部が失敗すると、ほかの読み込みが続いている場合がある。`quintChecks` と CLI の `capture`、`capture-node`、`offline` は、ドライバーが終了してから、記録対象の操作とその完了時に続けて開始した操作を既定で最大 5 秒待つ。例外が再発しても、再生時に入力の変更や未消費の操作を検出する。時間切れの場合は `pending` で失敗し、途中の記録は保存しない。実行済みの書き込みは取り消せない。

CLI では位置引数の前に `--settle-timeout-ms 10000` を指定する。`quintChecks` では記録時は `capture` 内、再生時は `recording` と同じ階層に `settleTimeoutMs` を指定する。`recordIO`、`recordNodeIO`、`replayIO`、`replayNodeIO` は既定では未完了の操作を待たない。最後の引数に `{ settleTimeoutMs: 10000 }` を渡すと、記録と再生の両方で待機できる。指定できる値は 1 から 2147483647 までの整数。リソースの解放はドライバー側で待つ。

待機を有効にした Node アダプターは、ドライバー内の `setTimeout`、`setInterval`、`setImmediate` と `node:timers/promises` が開始する I/O も追跡する。`unref()` したタイマーも対象になる。予約処理が例外で終わってから監査ログを書き込む場合も、再生中はファイルを作らず、パスや内容の変更を検出する。コールバックから Promise を返すと、実行前に作成した Promise を待つ処理も含めて完了まで追跡する。例外を投げた場合や返した Promise が拒否された場合、該当する繰り返しタイマーを停止する。正常時は終了時に繰り返し処理を停止する。期限を過ぎた場合は追跡中のタイマーを解除し、実行を失敗とする。

コールバックの追跡には Node.js 24 のタイマー内部の書き換え可能なフィールドを使う。タイマーは実時間で動く。テープには I/O を記録し、発火時刻は保存しない。実行順序が変わると再生が失敗することがある。ホスト側で予約した処理や独自スケジューラーを使う場合はドライバー側で完了を待つ。

ファイル、記述子、ディレクトリ、DNS、`exec`、`execFile`、`child.send` のコールバックが返す Promise も追跡する。たとえば `fs.readFile` の成功時や失敗時に別の処理を待って監査ファイルを書き込む場合、その完了まで待つ Promise を返す。再生時は監査ファイルを書き込まない。UDP の送信完了と `server.getConnections()` のコールバックも対象になる。

Tenkei が配信する Worker、子プロセス、ファイル監視、UDP、ソケットの接続・切断イベントでは、各リスナーが返す Promise を追跡する。先のリスナーの完了を待たずに次を呼ぶ。Promise の拒否は実行失敗として扱い、I/O が完了していれば `"callback"` として保存できる。同期例外はイベント配信を中断する。Node の `captureRejections` による転送は再現しない。ストリームの `data`、転送した MessagePort、独自の `emit`、切り離した処理は自分で完了を待つ。

Node では、ドライバー内で生成した `AbortSignal.timeout()` と、それを含む `AbortSignal.any()` の `abort` リスナーや `onabort` が開始する I/O も追跡する。リスナーが返した Promise の完了を待つ。通知前にリスナーをすべて解除すると待機を終了する。完了済みの fetch のキャンセル用シグナルだけでは待機しない。待機期限が先に来た場合は、追跡中のリスナーを解除して失敗する。スコープ外で生成したシグナル、事前に保存した関数やプロトタイプ経由の直接呼び出しは追跡を外れる場合がある。

Node とブラウザーの両方で、実行中に `new AbortController()` で作成したコントローラーは、実行が終わる前に `abort()` を呼ぶ。発火したリスナーが返す Promise を待つ。中断されないコントローラーは待機を延ばさない。`AbortSignal.any()` の入力に追跡中の期限付きシグナルがあれば、組み合わせたシグナルも期限付きとして扱う。

### ブラウザーのタイマー

[専用ページ](../examples/browser/timers.html) または [Worker](../examples/browser/timer-worker.js) で、`recordIO(driver, options)` と `replayIO(tape, driver, options)` の両方に `{ timers: "realm", settleTimeoutMs: 5000 }` を渡す。`setTimeout`、`setInterval` と、環境が対応していれば `requestAnimationFrame`、`requestIdleCallback` を追跡する。実行中に作成した `AbortSignal.timeout()` と、それを含む `AbortSignal.any()` の `onabort` と `abort` リスナーも対象になる。fetch の期限指定にだけ使うシグナルは、期限まで待たずに終了できる。

ブラウザーの時計で動作し、関数コールバックが返した Promise の完了まで待つ。ページや Worker 全体に作用するので、ほかの処理と分離する。終了時に未実行の予約と追跡中のリスナーを解除して元の関数に戻す。開始済みの処理は取り消せない。事前に保存した関数や、実行前に作成した AbortController による処理は自分で完了を待つ。既定ではブラウザーのタイマーは追跡しない。

テープは呼び出し順に入力を照合し、記録した完了順に値や失敗を返す。同じ入力が複数回あっても個別に消費する。経過時間は再現しない。

### 失敗の種類

`IOReplayError.kind` で検査の失敗を区別する。ドライバーが照合エラーを捕捉しても再生全体は失敗する。実際の I/O への切り替えは行わない。

| kind | 原因 |
| --- | --- |
| `drift` | 呼び出し順、操作名、または入力が異なる |
| `exhausted` | テープの末尾を超えて呼び出した |
| `unused` | ドライバーが終了しても記録が余った |
| `pending` | 未完了の操作があるか、先に完了するはずの操作を 5 秒待っても進まなかった |
| `invalid` | 未対応の値、不正なテープ、または変換エラー |
| `busy` / `closed` | スコープが重複したか、終了後にハンドルを使った |

## 値を変換する

入力と結果には JSON の基本値、通常のオブジェクトと配列、`undefined`、`bigint`、特殊な数値、`Uint8Array`、`ArrayBuffer` を使える。キーの挿入順も照合する。Node.js の `Buffer` は Node.js で同じ型に戻る。ブラウザーでも使う記録には `Uint8Array` を使う。例外は名前、メッセージ、原因、コードを記録する。独自例外のクラスやスタックは復元しない。

独自の型は入力を事前に変換し、結果用の `IOCodec<T>` を第 4 引数に渡す。保存した値を `decode` で検証する。

```ts
const timestamp = await io.call("lastUpdated", { id }, () => db.lastUpdated(id), {
	encode: (date: Date) => date.getTime(),
	decode(value) {
		if (typeof value !== "number") throw new TypeError("Expected milliseconds");
		return new Date(value);
	},
});
```

## 記録の範囲と取り扱い

- 同じ JavaScript 環境内のグローバル `fetch` と `WebSocket` を一時的に置き換える。事前に保存した関数、別の Worker、子プロセス、低レベルのソケット、未登録の I/O は対象外。テストを同じ環境で並列実行しない。
- リクエストのメソッド、フラグメントを除く URL、明示的なヘッダー、本文のバイト列、各種オプションと、アダプターの操作名・入力は SHA-256 の照合値だけを保存する。ブラウザーが内部で付加する Cookie は照合できない。マルチパート境界など実行ごとに変わる値は固定する。
- 応答本文は読み出した分だけメモリーに保存する。ステータス、本文の有無とバイト列、公開ヘッダーを再生する。Cookie、認証情報、トークン、秘密鍵に関係する名前のヘッダーと `Location`、`Link` を除く。転送先 URL のクエリとフラグメントは省く。受信時刻、ネットワーク上のパケット境界、opaque 応答は再現しない。
- 応答本文、独自ヘッダー、アダプターの結果、エラーメッセージには秘密情報が含まれ得る。秘密情報を返すサービスではテスト専用データを使う。テープを公開する前に内容を確認し、信頼できる記録だけを再生する。

## fetch の応答を分割して読む

サーバーが応答を送信中でも、ヘッダーを受け取ったら `response.body` から読み出せる。[ブラウザーの例](../examples/browser/websocket.html) は在庫の通知を読み、WebSocket で予約を送信してから、同じ HTTP 接続で売り切れの通知を受け取る。1 回の読み出しが 1 件の通知とは限らないので、区切りまでデータを連結する。

ドライバー内で読み終えるか、不要になったら `await reader.cancel(reason)` を呼ぶ。再生では読み出したバイト列と完了順、途中の通信エラーを再現し、キャンセルの理由や応答受信中の `AbortSignal` による中断を照合する。読み出しと送信の順序が変わると、同じ本文でも照合に失敗することがある。記録済みのバイト列はテープに残るため、継続的な配信は件数を決めて打ち切る。

有限の応答を未読の `Response` のままドライバーの戻り値にした場合は、終了前に複製を最後まで読み、呼び出し元で本文を読めるようにする。以前の形式で本文全体を保存したテープも再生できる。

Node では `fetch(url, { method: "POST", body: stream, duplex: "half" })` に `ReadableStream` を渡すと、応答を読んでから次のデータを送信できる。[実サーバーのテスト](../ts/io.test.ts) では最初の 1 バイトを送り、サーバーから `ready` を受け取ってから最後の 1 バイトを送っている。ブラウザーで応答を読める時点は、その環境の Fetch 実装に従う。

送信ストリームと本文付きの `Request` は、チャンクの境界とバイト列を順にハッシュ化する。送信内容はテープに保存しない。再生中に応答を受け取れても、最後の照合で送信内容が違えばドライバー全体が失敗する。ドライバー内で送信を閉じること。終了後 5 秒以内に照合が終わらない場合は `pending` になる。

## WebSocket を再生する

ブラウザーと Node.js 24 以降で、ドライバー内からグローバルの `new WebSocket(url, protocols)` を呼ぶ。接続ごとに `close` まで待つ。[ブラウザーの例](../examples/browser/websocket.html) と [実サーバーを使うテスト](../ts/io-websocket.test.ts) を参照。

- 接続先、要求したサブプロトコル、送信した文字列・バイト列、クライアントからの切断引数は SHA-256 で照合する。変更があれば `drift` になる。
- 再生時には接続せず、`open`、`message`、`error`、`close` を記録順に通知する。受信したバイナリは `binaryType` に従って `Blob` または `ArrayBuffer` になる。受信データ、選択されたサブプロトコル、拡張名、切断理由はテープに残る。
- `bufferedAmount` は処理中の送信量を表す。実際の回線の詰まり、通信時間、エラーの詳細、独自の WebSocket ライブラリの挙動は再現しない。記録開始前に保存したコンストラクターや接続は対象外。

## Quint の履歴を保存する

リポジトリで `./scripts/build-npm.sh` を実行し、次のコマンドで動作を確認できる。ドライバーは既定のエクスポートで `(command, io)` を受け取る。

```sh
node npm/cli.js capture stock.no_oversell npm/template/stock.itf.json npm/template/driver.js stock.json
node npm/cli.js offline stock.json npm/template/driver.js
```

記録には法則 ID、元の ITF 履歴、テープが入る。`capture` と `capture-node` は操作中の例外で終了コード 2 を返す。対応する I/O が完了していれば、`failure.source` が `"itf"` のファイルに `failure.exception` として操作番号、例外名、メッセージを残す。再生にも既定エクスポートを使う。モジュールの読み込み失敗や不正な履歴ではファイルを残さない。再生では現在のドライバーを実行し、観測結果を履歴と照合する。実際に外部操作を行う例は [Vitest のテスト](../examples/oracles/recording.test.ts) を参照。登録していない操作は再生中も実行される。

## Oracles で失敗した履歴を記録する

`quintChecks` に `capture: { mode: "node", directory: ".tenkei/failures" }` を追加する。Web API と明示的な `io.call` のみを記録する場合は `mode: "web"` を使う。記録はドライバーの生成から始まる。Quint の期待値と実測値に差があった場合や、ドライバーの生成中または操作中に例外が発生した場合に保存する。対応する I/O がすべて完了していれば、保存後に元の例外を投げ直す。保存自体が失敗した場合は、元の例外と保存エラーを順に含む `AggregateError` を投げる。観測処理自体の例外や校正だけで発生した差は記録しない。

Node モードの `quintChecks` と `capture-node` では、追跡中のコールバックが例外を投げたり、返した Promise が拒否されたりすると、`failure.exception.step` を `"callback"` として保存する。ドライバーも例外を投げた場合は、その例外を優先する。追跡中の I/O が期限内に完了しない場合は記録を残さない。

ファイルには法則 ID、ITF、I/O の記録に加え、`failure.historyIndex` に生成した履歴の通し番号、`failure.seed` に Quint のシードが入る。完走時は `failure.mismatch` に最初の不一致を、例外時は `failure.exception` に例外名、メッセージ、操作番号（生成時は `"setup"`）を保存する。番号は 0 から始まる。再試行すると別ファイルができる。保存先を Git の対象から外し、実データを記録しない。

Vitest では JSON を読み込み、`quintChecks({ id, recording, createDriver })` に渡す。CLI の `offline` では、失敗時の記録に対して名前付きの `createDriver(io)` または既定の `(command, io)` を使える。例外までの I/O しか記録されないため、修正後に新しい I/O が必要になれば、再生はそこで止まる。その場合は実際の入力で再度検査する。観測値の不一致の後も履歴の最後まで実行し、後続の I/O に差があれば終了コード 2、観測値の不一致は 1、一致は 0 を返す。

## Node.js の既存ドライバーを記録する

Node.js 24 以降で `capture-node` を使うと、ドライバーが直接呼ぶファイル操作も記録できる。ドライバーに `io.call` を追加する必要はない。

```sh
node npm/cli.js capture-node stock.no_oversell npm/template/stock.itf.json npm/template/driver.js node.json
node npm/cli.js offline node.json npm/template/driver.js
```

`offline` と `quintChecks` は記録形式を判別する。通常の記録はバージョン 1、Node.js 専用はバージョン 2。API では `tenkei/io/node` の `recordNodeIO` と `replayNodeIO` を組み合わせる。

```ts
import { readFileSync } from "node:fs";
import { appendFile } from "node:fs/promises";
import { recordNodeIO, replayNodeIO } from "tenkei/io/node";

async function run() {
  const input = readFileSync("package.json", "utf8");
  await appendFile("audit.log", "read\n");
  return JSON.parse(input).name;
}

const { value, tape } = await recordNodeIO(run);
const replayed = await replayNodeIO(JSON.parse(JSON.stringify(tape)), run);
console.log(value, replayed);
```

`audit.log` への追記は記録中の一度だけ。再生時の読み取りは記録から値を返す。操作の引数や順序が変わると照合に失敗する。ソースの読み込みは対象外なので、コードを変更した後の検査には新しいプロセスで `offline` を実行する。

- 同期、コールバック、Promise のファイル操作を扱う。読み書き、コピー、移動、削除、属性取得、ディレクトリ一覧などの対応範囲は [実装](../ts/node-io.ts) と [テスト](../ts/node-io.test.ts) を参照。
- `opendirSync`、`opendir`、`fs.promises.opendir` は同じパスを複数回開いても別々のハンドルとして記録する。再帰走査、エントリーの種類、読み取り順、末尾の `null`、反復の途中終了を再生できる。`for await` による走査では自動で閉じる。手動で開いたハンドルはドライバーの終了前に閉じる。
- `fs.watch` と `fs.promises.watch` はファイル名、イベントの種類、`AbortSignal` による中止を記録する。`fs.watchFile` はポーリング時の変更前後のファイル情報を再生する。ドライバーが終了するまでに `close()`、非同期反復の終了、`fs.unwatchFile` のいずれかで監視を終える。OS が通知をまとめたり省略したりすることがある。再生対象は届いた通知で、実時間の間隔は再現しない。
- `globSync`、`glob`、`fs.promises.glob` はパターンとオプションを照合し、非同期反復を途中で止める位置の違いも検出する。`exclude` にはパターンの配列か、真偽値を返す同期関数を指定する。再生時には記録したパスまたは `Dirent` を順に現在の関数へ渡し、判定や例外の変化を検出する。Node 内部の `this` は再現しない。候補の情報には引数を使う。
- `createReadStream` と `createWriteStream` は既定のファイルシステムで使い、終了まで待つ。ストリームのデータも記録中はメモリーに残る。
- ドライバー内で開いたファイル記述子や `FileHandle` はストリームの `fd` に渡せる。`handle.createReadStream()` と `handle.createWriteStream()` も使える。既定ではストリームがハンドルを閉じる。複数のストリームで共有する場合は `autoClose: false` を設定し、すべての読み書きが終わってから `handle.close()` を呼ぶ。
- `fs.promises.open` のハンドルは必ず閉じる。`read`、`write`、`readv`、`writev`、`readFile`、`writeFile`、`stat`、`sync` などを扱う。明示的な `close()` とストリームによる自動クローズのどちらでも、ハンドルの `close` イベントが一度だけ発生する。
- ドライバー内で `fs.open` または `fs.openSync` したファイルは、終了前に `close` または `closeSync` で閉じる。`read`、`write`、`readv`、`writev`、`fstat`、`ftruncate`、`fsync`、`fdatasync` のコールバック版と同期版を混在させられる。再生時はファイルを開かず、記録された完了順でコールバックを呼ぶ。Buffer と Uint8Array は実際に読み込んだ範囲だけを復元し、書き込むバイト列を照合する。文字列の書き込みにも対応する。
- `execSync`、`execFileSync`、`spawnSync`、`exec`、`execFile`、`spawn`、`fork` は記録時だけ子プロセスを起動する。再生時は標準入力や送信メッセージを照合し、保存した標準出力、標準エラー、IPC メッセージ、終了イベントを返す。親から切り離したプロセスや IPC によるハンドルの転送は対象外。
- ドライバー内で起動した `node:worker_threads` の `Worker` は、親から見える入出力を記録する。再生時はスレッドを起動せず、`workerData`、`postMessage`、標準入力を照合し、受信メッセージ、標準出力、標準エラー、例外、終了コードを再現する。Worker 内の処理を変更した場合は記録を取り直す。
- 転送した `ArrayBuffer` は再生時も送信元から切り離す。バッファーの一部を指すビューはその範囲だけを保存するため、オフセットやビュー間のメモリー共有は保持されない。Worker と親の双方向で `MessagePort` を転送でき、別のポート経由でも渡せる。ポートごとに送信内容を照合し、受信メッセージを順に再生する。
- 固定長または伸長可能な `SharedArrayBuffer` を親と 1 つの Worker が交互に使う場合は、`capture-node` と `offline` の両方でサブコマンドの直後に `--worker-memory` を付ける。API では `recordNodeIO` と `replayNodeIO` の最後の引数に `{ workerMemory: "messages" }` を渡す。`quintChecks` にも同じ設定を指定できる。
- 親から `workerData` または `postMessage` で共有バッファーかビューを渡す。親は送信直前に書き込み、返信後に読み取る。Worker は更新後に返信し、次の要求を待つ。再生時は送信時の内容を照合し、各イベントを届ける前にバッファー全体を復元する。ビューの範囲外のデータも記録に含まれる。
- 伸長する場合は親が `new SharedArrayBuffer(4, { maxByteLength: 8 })` を作り、Worker が `grow(8)` で伸ばしてから書き込み、返信する。再生時は元のバッファーを伸ばすため、長さを省略して作ったビューには追加分が見え、長さを指定したビューは元の長さを保つ。最大容量や送信時の長さを変えると差分を検出する。
- ポートと共有メモリーを併用する場合は、バッファーを `workerData` または `worker.postMessage` で Worker に直接渡す。転送したポートやその先の返信用ポートでは、通常のメッセージで更新を依頼する。返信を待ってから次の書き込みを行う。すべてのポートを閉じ、Worker の終了を待つ。
- 同じ領域を指す `structuredClone` の複製は識別できないため使わない。競合、親側の `Atomics.wait` や `waitAsync`、共有バッファー自体を返信やポートのメッセージに含める処理には仮想マシンを使う。
- `node:dns` の `lookup`、`lookupService`、`resolve*`、`reverse` はコールバック版と Promise 版を扱う。問い合わせ先を指定するには専用の `Resolver` を使う。グローバルな `setServers` は検査中に使えない。
- `node:net` の TCP クライアントとサーバー、`node:dgram` の UDP 通信では、再生時にポートを開かずに送信内容を照合し、受信データを返す。子プロセスの終了を待ち、ソケットとサーバーを閉じてからドライバーを終了する。[再生テスト](../ts/node-channel.test.ts) では相手を停止した後の応答や、送信内容を変えたときの失敗を確認できる。
- `tls.connect` と `tls.createServer`、`node:http` と `node:https` の一般的な HTTP/1.1 通信も扱う。再生時は接続先に問い合わせず、記録した接続結果、プロトコル、相手のリーフ証明書、復号後のデータを使う。現在の証明書の有効性は確認できない。受信側で TLS ハンドシェイクが失敗した場合は記録を中止する。
- HTTP の接続プールをテスト間で共有しないよう、リクエストに `agent: false` を指定する。送信内容はバイト単位で比較するため、日時が検査対象でない場合はテスト用サーバーで `res.sendDate = false` を指定する。
- Node.js の組み込み関数を一時的に置換する。事前に変数へ保存した関数やコンストラクター、起動済みの Worker、ネイティブ拡張は記録を通らず実行され得る。TLS セッションの再開、証明書チェーン、独自の TLS コンテキストやソケットクラスは対象外。OS 全体を含める場合は次の仮想マシンを使う。
- 専用のプロセスでテストデータを使う。記録にはファイルの内容、起動引数、プロセスの出力、IPC メッセージ、復号後の通信内容が含まれるため、公開しない。

## 仮想マシン単位で記録する

ドライバーを変更できない場合や、子プロセス、ファイル、時計、TCP 通信をまとめて再現する場合は、Linux x86-64 ゲストで実行する。ホストには `qemu-system-x86_64` が必要。静的リンクした Linux x86-64 バイナリか BusyBox のシェルスクリプトを直接指定する場合は次のように実行する。

```sh
cargo build --locked --bin tenkei
./scripts/record-linux.sh session ./my-program
target/debug/tenkei io replay session
```

初回の記録には Alpine Linux のダウンロードとハッシュ検証が含まれる。入力ファイルは `TENKEI_INPUTS=./test-data` を指定するとゲストの `/inputs` にコピーされる。プログラムは引数なしで実行する。必要な引数や起動設定はシェルスクリプトに書ける。終了コード 0 で成功する。標準出力と標準エラーは `session/console.bin` に保存される。

### 共有メモリーとネイティブ拡張を使う Node.js アプリ

テスト用のディレクトリにエントリーファイル、入力、Linux x86-64 用の依存パッケージをまとめる。起動時にそのディレクトリが作業ディレクトリになる。**隠しファイルを含めてすべて記録される**ので、秘密情報を含むディレクトリを指定しない。`ar` と xz に対応した `tar` も必要になる。

```sh
node scripts/record-node-linux.mjs node-session ./app main.cjs -- "order trace.json"
target/debug/tenkei io replay node-session
```

- [起動スクリプト](../scripts/record-node-linux.mjs) が Node.js 24.24.0 と Debian の共有ライブラリを取得し、アーカイブの SHA-256 を照合する。取得済みのアーカイブを使う場合は `TENKEI_NODE_ARCHIVES` に保存先を指定する。Alpine のカーネルと initramfs は別途ダウンロードする。
- `--` 以降はアプリに渡す。既定のメモリーは 768 MiB。大きなアプリは `--` より前に `--memory-mib 1536` などを指定する。再生時は記録時のプログラムとメモリー設定を使う。コードを変更したら新しく記録する。
- `rustup target add x86_64-unknown-linux-musl` と `npm ci` の後に `node scripts/check-node-machine.mjs` で[在庫アプリ](../examples/io/node/orders.cjs)を検査できる。Worker が [Rust のネイティブ拡張](../examples/io/addon.rs) を呼び、`SharedArrayBuffer` 上の予約数を `Atomics` で更新する。ホストは各ステップを Quint と照合し、アプリや入力の元ファイルを削除した後で再生する。再現できるのは記録した実行であり、別のスレッド実行順序も正しいとは限らない。

### 独自のゲスト

独自のカーネルと initramfs を用意する場合はゲストがシリアルポートに成功時だけ `TENKEI_EXIT=0` と一行出力して電源を切るようにする。

```sh
cargo build --locked --bin tenkei
target/debug/tenkei io record custom-session --kernel vmlinuz --initrd initrd --disk data.raw --network
target/debug/tenkei io replay custom-session
```

- ゲストは 1 CPU、既定 256 MiB。記録時に `--memory-mib N` で変更できる。必要に応じて `--append` でカーネル引数全体、`--expect` で成功行、`--timeout-ms` で制限時間（既定 300000 ミリ秒）を指定する。
- ディスクと通信は省略可能。記録中のネットワーク操作は実際のサービスに届く。ディスクはスナップショットを使い、書き込みはゲストの終了時に破棄する。
- 再生には記録時と同じ QEMU と互換性のある環境を使う。入力ファイル、イベント列、シリアル出力の SHA-256 を照合し、一時コピーで再実行する。ゲストから見える結果をシリアル出力に含める。外部サービス自体の状態は復元しない。
- 記録にはディスクや通信内容が含まれる。信頼できる記録だけを扱う。ハッシュに署名はない。処理が失敗した場合は記録先を確認し、新しいディレクトリ名でやり直す。

[実行例](../scripts/check-machine.sh) は `rustup target add x86_64-unknown-linux-musl`、Node.js、`npm ci` で導入した Quint、cpio、curl、sha256sum を使う。Alpine Linux に [在庫アプリ](../examples/io/guest.rs) を組み込み、サーバー停止後にも同じ結果を検査する。
