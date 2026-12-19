---
name: tenkei-replay
description: Reproduce a Tenkei mismatch using saved ITF, a reduced campaign, or recorded external I/O. Use for offline drift, cross-runtime differences and regression isolation.
---

# Reproduce a failure

Identify the artifact before choosing a command. Preserve the original failure, runtime, law, seed and driver revision. Check that the driver runs against isolated resources before invoking it. Recording can perform real writes or send requests. A replay can still execute unsupported operations.

For the generated Rust starter, run `cargo test --locked saved_history` after the initial build. Confirm one test ran. Use `cargo run --locked` to see the first mismatch as JSON. Both use the saved ITF without Node or Quint. For an existing crate run its focused integration test or use the native CLI with `tenkei conform <law> --trace <file> -- <driver>`.

| Input | Command in a Node consumer with an initialized stock fixture |
| --- | --- |
| ITF containing `states` | `./node_modules/.bin/tenkei replay stock.no_oversell stock/stock.itf.json stock/driver.js` |
| Recording containing `law`, `trace` and `tape` | `./node_modules/.bin/tenkei offline recording.json stock/driver.js` |

A reduced campaign belongs to its original runner. For the Tenkei Todo example use `cargo run --locked --example campaign -- --replay target/todo-replay.json`. Preserve the original and reduced histories. When shortening a history, rerun the model for each candidate. Deleting steps from a trace leaves stale expectations.

## Keep a reduced law input

For `.tenkei/cases/*.json` use `tenkei replay-case <file>`. Require the same law, checkpoint and difference before editing. Exit 1 reproduces the original failure. Exit 2 indicates an invalid or different failure. After a fix require exit 0, inspect for sensitive data and use `tenkei promote <file>` to add a regression. Run `tenkei verify-laws --strict --require regressions` and check that the new file ran. The saved JSON input is independent of the generator. It does not record external effects.

## Capture a failing Oracles history

In a project created by `tenkei init`, run `npm run test:record`. In an existing `quintChecks` test, add `capture: { mode: "node", directory: ".tenkei/failures" }`. Use `"web"` for web APIs and explicit `io.call` effects. Keep recordings out of version control. Tenkei saves Quint observation mismatches and exceptions from driver creation or execution. Generated inputs and calibrations alone do not capture external I/O.

For generated histories, select the file by law, `failure.historyIndex`, `failure.seed` and either `failure.mismatch` or `failure.exception`. For exceptions, check the step, name and message. A step of `"setup"` identifies driver creation. A step of `"callback"` identifies a tracked Node callback, such as a timer, abort handler, file read, DNS request or child process callback. Reproduce the same error with the audit file removed, then fix the handler and replay the same recording. Verify that the file stays absent in both runs. Replay through `quintChecks({ id, recording, createDriver })` or `./node_modules/.bin/tenkei offline <recording.json> driver.js`. For CLI captures with `failure.source === "itf"`, use the default driver and skip seed selection. For generated histories with factory setup export `createDriver(io)` from the replay module. Remove a disposable input file and confirm the original mismatch or exception before editing the driver. Replay the same file after the fix and require exit 0. A change to a later I/O call can produce exit 2 even after an earlier observation failed. If the fix needs I/O beyond the original throw, rerun the live test with disposable inputs. Never treat exit 2 alone as evidence of the same exception.

Check outstanding calls when a batch fails. A late read can trigger a write after the first failure. Remove the disposable input and output, replay and check that the output stays absent. Tenkei waits up to five seconds for tracked operations in the CLI and `quintChecks`. If a known operation needs longer, use `--settle-timeout-ms 10000` or `settleTimeoutMs` on capture and replay. A timeout produces no partial file. For Node drivers, include a write scheduled by a timer in the replay check. Return the write promise from the callback, especially if it waits on a promise created before the run. Check that a rejected callback leaves a complete recording and stops a repeating timer. Change the payload and require input drift on the saved tape. Timers run on the real clock, so check the I/O sequence independently of elapsed time. Clear intervals, close handles and await work scheduled outside the driver. For Node timeout signals, create `AbortSignal.timeout()` in the driver and register the listener there. Check the audit write after rejection and confirm the replay leaves the file absent. Await listeners attached to host-created signals yourself.

For callback-based Node I/O, return the promise for follow-up work from both success and error paths. Record an async `fs.readFile` callback that awaits an earlier promise before writing an audit. Remove the input and audit, replay, and verify neither file appears. For a recorded missing input, create the file before replay and verify the callback still receives the original error.

For browser timers, isolate the driver in a dedicated page or Worker. Use `{ timers: "realm", settleTimeoutMs: 5000 }` on both `recordIO` and `replayIO`. Count server requests across both runs. A single recorded POST should reach the server once. This option wraps the whole realm. Exercise frame and idle callbacks where available, and test abort handlers on new `AbortSignal.timeout()` signals and their `AbortSignal.any()` combinations. Change the replayed POST body and require `drift` with no extra server request. Await host-created controllers and cached scheduler functions explicitly.

For manual cancellation in Node or a dedicated browser realm, construct `new AbortController()` inside the driver. Register an async handler, call `abort()` before returning and return the audit promise from the handler. Verify the audit was captured even if the handler awaited an earlier promise. Leave a second controller unused to confirm the run can finish without its cancellation.

## Capture a new recording

Use a new output file. In a disposable Node project with the stock fixture, run the following in separate processes.

```sh
./node_modules/.bin/tenkei capture-node stock.no_oversell stock/stock.itf.json stock/driver.js recording.json
./node_modules/.bin/tenkei offline recording.json stock/driver.js
```

Use `capture` for explicit `io.call` effects and supported web APIs. Use `capture-node` for supported Node operations. A pure driver exercises the recording format but provides no evidence for real I/O. For a file-backed test, read a disposable fixture inside the driver, record, remove that fixture and replay in a fresh process. Confirm no new external writes. Change the requested path and expect drift. Avoid saving sensitive payloads in tapes.

For file notifications, start `fs.watch`, `fs.promises.watch` or `fs.watchFile` inside the driver. Have another process update a disposable file during capture. Close the watcher, finish the iterator or call `fs.unwatchFile`. Stop the writer and remove the directory before offline playback. Compare the events the driver received, since an OS can coalesce several writes. Change the watched path and confirm that playback reports drift.

For a filtered copy, put one accepted file and one rejected file in a disposable source directory. Use `await using stage = await fs.promises.mkdtempDisposable(prefix)` and `await fs.promises.cp(source, stage.path, { recursive: true, filter })` inside the driver. Read the result before the scope exits. Remove the source after capture and replay in another process. Swap the two filter decisions while keeping the file count constant. Expect exit 2 and the first changed I/O index. Playback checks the decisions without copying files or removing a live directory.

For an async Worker or child process listener, return the audit promise from the listener. Record two messages, then delete the worker script and audit file. Replay and verify the listener order, a single invocation for `once`, and no new file. Change only the delayed write and require drift. Await work from stream `data` events, transferred MessagePorts and custom emitters explicitly.

For a Node worker, create a `MessageChannel` in the worker and send one port to the driver with `parentPort.postMessage({ port }, [port])`. Exchange a request and response through that port. Wait for closure and worker exit. Remove the scratch worker file, replay and verify that the reply and exit code match. Change a request on the transferred port and expect drift. Repeat for any reply port sent through another port.

For a growing buffer, create `new SharedArrayBuffer(4, { maxByteLength: 8 })` in the parent. Make two `Int32Array` views over it, one with the length omitted and one with length 1. Have the worker call `grow(8)` on the buffer and write the second element before replying. After replay, check that the first view has both elements and the second still has one. Change only `maxByteLength` to 12 and expect input drift.

For a shared counter, pass a `SharedArrayBuffer` from the parent to one worker in `workerData` or `postMessage`. Have the worker update it, reply and wait. Read the counter after the reply. Use `--worker-memory` immediately after both `capture-node` and `offline`, or set `workerMemory: "messages"` in the Node options and `quintChecks`. Delete the scratch worker file before playback. Check the reply and counter against the trace, then change the initial counter and expect drift. Use disposable data because snapshots contain the whole buffer, including bytes outside views. Keep a single wrapper per store. Use whole-guest replay for concurrent access, parent waits, or shared buffers sent in replies or port payloads.

To combine shared memory with ports, supply the buffer directly in `workerData` or `worker.postMessage`. Transfer a request port, then send a reply port through it. Write the counter before sending a request and wait for a reply before reading it. Close the ports and await worker exit. Change only the counter before the second request and expect drift on the port send.

For binary files, open the descriptor or `FileHandle` inside the driver. Read into a sliced typed array or `DataView` with known bytes on both sides. Compare those bytes, the read count and the remaining data from `fs.promises.readFile(handle)` with a native run. Delete the scratch file and replay. Change one written byte and check for drift. Close the handle in `finally`.

For file uploads, read an index with `FileHandle.readLines()` and pass each payload’s `readableWebStream({ autoClose: true })` to `fetch` with `duplex: "half"`. Confirm the server received the expected bytes during capture. Stop the server, delete the test index and payloads, then replay. Change the index reader’s `highWaterMark` to check that playback detects a different read. Keep files open until their uploads finish. Close handles explicitly if you stop reading lines early.

## Diagnose the first divergence

Node exit 1 indicates an observation mismatch. Inspect `law`, `step`, `path`, `expected` and `actual`. Step zero is reset. An omitted value means the key was missing. A JSON Pointer uses `~1` for a slash and `~0` for a tilde. Exit 2 requires inspecting stderr for malformed input, driver failure, unsupported operations or tape drift. At the drift index, compare the original driver revision with the current one. When the tape contains only an argument hash, recover the inputs from the fixture or a controlled rerun.

For native versus Wasm differences, run identical ITF bytes and compare the first divergent observation. If both implementations match each other, check the model independently. Report a replay command, observed failure and the smallest retained evidence.
