import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { once } from "node:events";
import { Worker } from "node:worker_threads";
import assert from "node:assert/strict";
import { queueCases } from "./history-cases/equal/queue-delivery.mjs";

const limitCases = ["ok", "reject"].map(outcome => ({
  expected: [["unhandled", []]],
  id: "map-" + outcome, input: { outcome }, operations: 1, versions: ["7.0.0", "7.3.3"],
  run({ before, input, publish, event }) {
    const worker = new Worker(new URL("./async-limit-worker.mjs", import.meta.url), {
      workerData: { version: before ? "before" : "after", input: [[0, input.outcome]] },
      execArgv: ["--unhandled-rejections=throw"],
    });
    const startedJob = Promise.withResolvers();
    const finished = (async () => {
      try {
        const [started] = await once(worker, "message");
        assert.deepEqual(started, [0]);
        event({ start: 0 });
        worker.postMessage(0);
        startedJob.resolve();
        const [result] = await once(worker, "message");
        assert.equal(result.i, 0);
        assert.equal(result.caught, "read");
        event({ settled: 0 });
        publish("unhandled", result.unhandled, result.unhandled.length === 0);
      } finally {
        await worker.terminate();
      }
    })();
    return { ready: Promise.race([startedJob.promise, finished]), finished };
  },
}));

const multi = [["first-release", 0], ["last-release", 1], ["closed", true]];
const tokioCases = Object.entries({
  release: [["release", 1]],
  "release-control": [["release-control", 1]],
  receive: [["receive", "Empty"]],
  "receive-control": [["receive-control", "Disconnected"]],
  readers: [["readers", true]],
  "readers-control": [["readers-control", false]],
  multi,
  "multi-control": multi,
}).map(([scenario, expected]) => ({
  expected,
  id: "tokio-" + scenario, input: { scenario }, operations: 1, versions: ["1.52.2", "1.52.3"],
  run({ before, input, publish, event }) {
    const version = before ? "before" : "after";
    const file = process.platform === "win32" ? "tokio-delivery.exe" : "tokio-delivery";
    const binary = fileURLToPath(new URL("../../target/tokio-delivery/" + version + "/debug/" + file, import.meta.url));
    event({ start: 0 });
    const result = JSON.parse(execFileSync(binary, [input.scenario], { encoding: "utf8", timeout: 5000 }));
    event({ settled: 0 });
    const values = Array.isArray(result.value) ? result.value : [result.value];
    assert.equal(values.length, expected.length);
    const checks = expected.map(([, owed], i) => values[i] === owed);
    assert.equal(result.ok, checks.every(Boolean));
    expected.forEach(([name], i) => publish(name, values[i], checks[i]));
  },
}));

export const cases = [...queueCases, ...limitCases, ...tokioCases];
