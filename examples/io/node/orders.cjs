const { Worker, isMainThread, parentPort, workerData } = require("node:worker_threads");
const { once } = require("node:events");
const { readFileSync, appendFileSync } = require("node:fs");

const capacity = 2;

async function run() {
  const shared = new SharedArrayBuffer(Int32Array.BYTES_PER_ELEMENT);
  const used = new Int32Array(shared);
  const worker = new Worker(__filename, { workerData: shared });
  try {
    for (const command of JSON.parse(readFileSync(process.argv[2], "utf8"))) {
      worker.postMessage(command);
      const [status] = await once(worker, "message");
      console.log("order", capacity - Atomics.load(used, 0), status);
    }
  } finally {
    await worker.terminate();
  }
}

if (isMainThread) {
  run().catch(error => {
    console.error(error);
    process.exitCode = 1;
  });
} else {
  const reserve = require("./reserve.node");
  const used = new Int32Array(workerData);
  const file = "/tmp/orders.ndjson";
  let orders;
  parentPort.on("message", ({ kind, id }) => {
    if (kind === "open") {
      appendFileSync(file, "");
      orders = new Set(readFileSync(file, "utf8").split("\n").filter(Boolean).map(line => JSON.parse(line)));
      Atomics.store(used, 0, orders.size);
      parentPort.postMessage("ready");
      return;
    }
    const duplicate = orders.has(id);
    if (reserve(capacity, Atomics.load(used, 0), duplicate)) {
      appendFileSync(file, JSON.stringify(id) + "\n");
      orders.add(id);
      Atomics.add(used, 0, 1);
      parentPort.postMessage("accepted");
    } else {
      parentPort.postMessage(duplicate ? "replayed" : "soldOut");
    }
  });
}
