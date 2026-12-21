import { anchorScanner } from "./gap-catalog.ts";
import { fork } from "node:child_process";
import { createHash } from "node:crypto";
import { lstatSync, mkdirSync, realpathSync, statSync, unlinkSync } from "node:fs";
import { createConnection, createServer } from "node:net";
import { fileURLToPath } from "node:url";
import { loadTenkei } from "./node.ts";

type Request = { op: "analyze"; vitest: boolean; file: string; source: string } | { op: "stop" };
const entry = fileURLToPath(import.meta.url);
const digest = (text: string) => createHash("sha256").update(text).digest("hex");
const maxRequest = 16 << 20;

function address(pkg: string) {
  const uid = process.getuid?.();
  if (uid === undefined) throw new Error("The gap daemon requires Unix sockets");
  const dir = "/tmp/tenkei-" + uid;
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  const info = lstatSync(dir);
  if (!info.isDirectory() || info.uid !== uid || (info.mode & 0o077)) {
    throw new Error("Expected a private daemon directory at " + dir);
  }
  const wasm = statSync(new URL("../target/tenkei-wasm/tenkei_bg.wasm", import.meta.url));
  const id = digest(JSON.stringify([realpathSync(pkg), entry, wasm.mtimeMs, wasm.size]));
  return dir + "/" + id.slice(0, 40) + ".sock";
}

async function serve(pkg: string) {
  const path = address(pkg);
  const wasm = await loadTenkei();
  let normalize: ReturnType<typeof anchorScanner>;
  const cache = new Map<string, string>();
  let bytes = 0;
  const idle = setTimeout(() => server.close(), 60_000);
  const server = createServer({ allowHalfOpen: true }, socket => {
    idle.refresh();
    let body = "";
    socket.setTimeout(10_000, () => socket.destroy());
    socket.on("error", () => socket.destroy());
    socket.setEncoding("utf8").on("data", chunk => {
      body += chunk;
      if (body.length > maxRequest) socket.destroy();
    });
    socket.on("end", () => {
      try {
        const request = JSON.parse(body);
        if (request?.op === "stop") {
          server.close();
          socket.end("{}");
          return;
        }
        if (request?.op !== "analyze" || typeof request.file !== "string" || typeof request.source !== "string") {
          throw new Error("Invalid gap daemon request");
        }
        const key = digest(body);
        let result = cache.get(key);
        if (result === undefined) {
          result = wasm.analyzeOracleSource(request.file, request.source, request.vitest ? (normalize ??= anchorScanner(pkg)) : undefined);
          bytes += Buffer.byteLength(result);
          cache.set(key, result);
          for (const [oldest, value] of cache) {
            if (cache.size <= 128 && bytes <= (16 << 20)) break;
            bytes -= Buffer.byteLength(value);
            cache.delete(oldest);
          }
        }
        socket.end(JSON.stringify({ result }));
      } catch (error) {
        socket.end(JSON.stringify({ error: String(error) }));
      }
    });
  });
  const ready = () => process.send?.("ready", () => process.disconnect());
  server.once("listening", ready);
  server.once("close", () => clearTimeout(idle));
  server.once("error", (error: NodeJS.ErrnoException) => {
    clearTimeout(idle);
    if (error.code !== "EADDRINUSE") throw error;
    ready();
  });
  server.listen(path);
}

async function exchange(path: string, request: Request): Promise<string | undefined> {
  const body = JSON.stringify(request);
  if (body.length > maxRequest) throw new Error("Gap daemon request too large");
  const previous = lstatSync(path, { throwIfNoEntry: false });
  if (!previous) return undefined;
  if (!previous.isSocket() || previous.uid !== process.getuid?.()) throw new Error("Invalid daemon socket");
  const socket = createConnection(path);
  socket.setTimeout(30_000, () => socket.destroy(new Error("Gap daemon timed out")));
  try {
    socket.end(body);
    let response = "";
    for await (const chunk of socket.setEncoding("utf8")) response += chunk;
    const reply = JSON.parse(response);
    if (typeof reply.error === "string") throw new Error(reply.error);
    if (request.op === "stop") return "";
    if (typeof reply.result !== "string") throw new Error("Invalid gap daemon reply");
    return reply.result;
  } catch (error) {
    const code = (error as NodeJS.ErrnoException).code;
    if (code === "ENOENT") return undefined;
    if (code !== "ECONNREFUSED") throw error;
    if (lstatSync(path, { throwIfNoEntry: false })?.ino === previous.ino) unlinkSync(path);
    return undefined;
  }
}

export async function analyzeInDaemon(pkg: string, file: string, source: string, vitest = false): Promise<string> {
  const path = address(pkg);
  const request: Request = { op: "analyze", file, source, vitest };
  const result = await exchange(path, request);
  if (result !== undefined) return result;
  await new Promise<void>((resolve, reject) => {
    const child = fork(entry, ["--serve", realpathSync(pkg)], {
      detached: true, stdio: "ignore", execArgv: [], env: {},
    });
    const timeout = setTimeout(() => {
      child.kill();
      reject(new Error("Timed out starting the Tenkei gap daemon"));
    }, 15_000);
    child.once("error", reject);
    child.once("disconnect", () => clearTimeout(timeout));
    child.once("exit", () => reject(new Error("Could not start the Tenkei gap daemon")));
    child.once("message", () => {
      child.unref();
      resolve();
    });
  });
  const reply = await exchange(address(pkg), request);
  if (reply === undefined) throw new Error("Tenkei gap daemon stopped during startup");
  return reply;
}

export async function stopDaemon(pkg: string): Promise<boolean> {
  return (await exchange(address(pkg), { op: "stop" })) !== undefined;
}

if (process.argv[1] === entry && process.argv[2] === "--serve") await serve(process.argv[3]);
