import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { createServer } from "vite";

const chrome = process.env.CHROME_BIN ??
  (process.platform === "darwin" ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" : "chromium");
const run = promisify(execFile);
const server = await createServer({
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
      "--headless",
      "--disable-background-networking",
      "--disable-component-update",
      "--disable-sync",
      "--no-first-run",
      `--user-data-dir=${scratch}`,
      "--virtual-time-budget=10000",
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
} finally {
  try {
    await server.close();
  } finally {
    await rm(scratch, { recursive: true, force: true, maxRetries: 3 });
  }
}
