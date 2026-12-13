import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { createServer } from "vite";
import { WebSocketServer } from "ws";
import { browserResult, chrome, chromeFlags } from "./browser-result.mjs";

const run = promisify(execFile);
let feed;
let subscriptions = 0;
let acknowledgements = 0;
const audits = [];
const timerPage = await readFile(new URL("../examples/browser/timers.html", import.meta.url));
const server = await createServer({
  plugins: [{
    name: "stock-events",
    configureServer(vite) {
      // Serve the page without Vite's injected HMR client. Its WebSocket ping
      // interval can start during realm recording and keep the session pending.
      // Vite still transforms the imported TypeScript modules.
      vite.middlewares.use("/examples/browser/timers.html", (_request, response) => {
        response.writeHead(200, { "Content-Type": "text/html; charset=utf-8" }).end(timerPage);
      });
      vite.middlewares.use("/timer-audit", async (request, response) => {
        let body = "";
        for await (const chunk of request) body += chunk;
        audits.push(body);
        response.writeHead(204).end();
      });
      vite.middlewares.use("/stock-ack", (_request, response) => {
        acknowledgements++;
        feed.end("data: sold\n\n");
        response.writeHead(204).end();
      });
      vite.middlewares.use("/stock-events", (_request, response) => {
        subscriptions++;
        feed = response;
        response.writeHead(200, { "content-type": "text/event-stream" });
        response.write("data: ready\n\n");
      });
    },
  }],
  configFile: fileURLToPath(new URL("../examples/browser/vite.config.mjs", import.meta.url)),
  logLevel: "error",
  server: { host: "127.0.0.1", port: 0, strictPort: true },
});
const scratch = await mkdtemp(join(tmpdir(), "tenkei-chrome-"));
try {
  await server.listen();
  const address = server.httpServer.address();
  assert.ok(address && typeof address === "object");
  const example = `http://127.0.0.1:${address.port}/examples/browser/`;

  async function render(path) {
    const { stdout } = await run(chrome, [
      ...chromeFlags(join(scratch, "wasm")), "--virtual-time-budget=10000",
      "--dump-dom",
      path,
    ], { timeout: 30_000, maxBuffer: 1024 * 1024 });
    return stdout;
  }

  const passing = await render(example);
  assert.match(passing, /<output[^>]+data-state="pass"[^>]*>6 個のチェックポイントが一致しました。/, passing);
  assert.doesNotMatch(passing, /<tr data-mismatch/);

  const failing = await render(example + "?fault=duplicate");
  assert.match(failing, /<output[^>]+data-state="violation"[^>]*>手順 3 \/status の不一致。期待 duplicate、観測 added/, failing);
  assert.match(failing, /<tr data-mismatch=""><td>3<\/td><td>Add<\/td><td>duplicate<\/td><td>added<\/td>/);
  console.log("Chrome replayed the Quint ITF in Wasm and confirmed the injected Todo mismatch.");

  const timers = await browserResult(server.httpServer, join(scratch, "timers"), example + "timers.html");
  const pair = [204, 204, "drift"];
  const result = JSON.parse(timers);
  assert.ok(!result.error, result.error);
  assert.deepEqual(result, {
    calls: 1, events: [204, 204, "drift", "drift", "pending", "callback failed"], restored: true,
    page: [...pair, ...pair, ...pair, ...pair, ...pair, "pending"],
    workerEvents: { events: [204, 204], scheduled: [...pair, ...pair, ...pair, ...pair, "pending"] },
  });
  assert.deepEqual(audits, [
    "rejected", "page-signal", "page-handler", "page-manual", "page-frame", "page-idle",
    "worker", "worker-signal", "worker-handler", "worker-manual", "worker-frame",
  ]);
  console.log("Chrome replayed timers, abort listeners, frames and idle callbacks without duplicate requests.");

  const sockets = new WebSocketServer({ host: "127.0.0.1", port: 0 });
  await once(sockets, "listening");
  let calls = 0;
  sockets.on("connection", peer => {
    peer.on("message", bytes => {
      calls++;
      peer.send(bytes.toString() === "reserve" ? "accepted" : "unexpected");
      peer.close(4001, "done");
    });
  });
  try {
    const value = await browserResult(server.httpServer, join(scratch, "socket"), example + "websocket.html?port=" + sockets.address().port);
    const expected = "data: ready/accepted/4001/done/data: sold";
    assert.equal(value, expected + " " + expected);
    assert.equal(subscriptions, 1);
    assert.equal(acknowledgements, 1);
    assert.equal(calls, 1);
    console.log("Chrome recorded and replayed one live fetch stream, a WebSocket request and a 204 acknowledgement.");
  } finally {
    feed?.destroy();
    for (const client of sockets.clients) client.terminate();
    sockets.close();
  }
} finally {
  try {
    await server.close();
  } finally {
    await rm(scratch, { recursive: true, force: true, maxRetries: 3 });
  }
}
