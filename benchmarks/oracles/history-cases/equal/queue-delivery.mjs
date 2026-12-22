import assert from "node:assert/strict";
import Old from "queuefixed";
import Fixed from "p-queue";

const versions = ["9.3.5", "10.0.0"];

function race({ input, before, publish, event }) {
  const queue = new (before ? Old : Fixed)();
  const reason = new Error("job");
  queue.add(() => {
    event({ start: 0 });
    if (input.kind === "sync") throw reason;
    return Promise.reject(reason);
  }).catch(error => {
    assert.equal(error, reason);
    event({ settled: 0 });
  });
  Promise.race([queue.onError(), queue.onIdle()]).then(
    () => publish("first", "idle", false),
    error => publish("first", error.message, error === reason),
  );
}

function drain({ input, before, publish, event }) {
  const queue = new (before ? Old : Fixed)({ concurrency: input.concurrency });
  const first = queue.add(() => {
    event({ start: 0 });
    return 1;
  });
  const second = queue.add(async () => {
    event({ start: 1 });
    return (await first) + 1;
  });
  queue.onEmpty().then(() => publish("pending", queue.pending, queue.pending > 0));
  first.then(value => {
    assert.equal(value, 1);
    event({ settled: 0 });
  });
  second.then(value => {
    assert.equal(value, 2);
    event({ settled: 1 });
  });
}

export const queueCases = [
  ...["sync", "async"].map(kind => ({
    id: "race-" + kind, input: { kind }, operations: 1, versions, expected: [["first", "job"]], run: race,
  })),
  ...[1, 2].map(concurrency => ({
    id: "drain-" + concurrency, input: { concurrency }, operations: 2, versions, expected: [["pending", concurrency]], run: drain,
  })),
];
