import type { ChildProcess } from "node:child_process";
import { EventEmitter } from "node:events";
import { PassThrough, Writable } from "node:stream";
import { promisify } from "node:util";
import { IOReplayError, type Session } from "./io-session.ts";
import { Channel, type Channels } from "./node-channel.ts";

type Output = Buffer | string;
type Exit = [number | null, NodeJS.Signals | null];
type Result = [Error | null, Output, Output];
type ChildEvent =
  | ["spawn"] | ["error", Error] | ["exit", ...Exit] | ["close", ...Exit, Result?]
  | ["message", unknown] | ["disconnect"] | ["sent", number, Error | null]
  | ["stdout" | "stderr", Output | null] | ["stdinError", Error];

function output(encoding: BufferEncoding | null | undefined) {
  if (encoding === undefined) return null;
  const stream = new PassThrough();
  if (encoding) stream.setEncoding(encoding);
  return stream;
}

export function launchChild(io: Session, channels: Channels, method: string, args: unknown[],
  launch: (params: unknown[]) => ChildProcess) {
  const events = new Channel<ChildEvent>(io, channels, "child." + method);
  const exec = method === "exec" || method === "execFile";
  const callback = exec && typeof args.at(-1) === "function" ? args.pop() as (...values: Result) => void : undefined;
  const options = args.at(-1);
  if (options && typeof options === "object" && !Array.isArray(options)) {
    if ("detached" in options && options.detached) return io.unsupported("detached child");
    if ("stdio" in options && Array.isArray(options.stdio) && options.stdio.length > (method === "fork" ? 4 : 3)) {
      return io.unsupported("extra child pipes");
    }
  }
  let live: ChildProcess | undefined;
  let result: Result | undefined;
  const info = events.sync("start", args, () => {
    const params = exec ? [...args, (...values: Result) => { result = values; }] : args;
    const proc = live = launch(params);
    proc.on("spawn", () => events.send(["spawn"]));
    proc.on("exit", (code, signal) => events.send(["exit", code, signal]));
    proc.on("error", error => events.send(["error", error]));
    proc.on("message", (message, handle) => {
      if (handle) {
        channels.reject(new IOReplayError("invalid", "Unsupported IPC handle"));
        return;
      }
      events.send(["message", message]);
    });
    proc.on("disconnect", () => events.send(["disconnect"]));
    proc.on("close", (code, signal) => events.send(["close", code, signal, result]));
    proc.stdin?.on("error", error => events.send(["stdinError", error]));
    for (const name of ["stdout", "stderr"] as const) {
      proc[name]?.on("data", chunk => events.send([name, chunk]));
      proc[name]?.on("end", () => events.send([name, null]));
    }
    return {
      pid: proc.pid, spawnfile: proc.spawnfile, spawnargs: proc.spawnargs, connected: proc.connected,
      stdin: !!proc.stdin, stdout: proc.stdout?.readableEncoding, stderr: proc.stderr?.readableEncoding,
    };
  });
  const stdin = info.stdin ? new Writable({
    write(bytes, _encoding, done) {
      events.call<void>("write", bytes, () => new Promise((resolve, reject) =>
        live!.stdin!.write(bytes, error => error ? reject(error) : resolve()))).then(() => done(), done);
    },
    final(done) {
      events.call<void>("end", null, () => new Promise(resolve => live!.stdin!.end(resolve))).then(() => done(), done);
    },
  }) : null;
  stdin?.on("error", error => {
    if (error instanceof IOReplayError || stdin.listenerCount("error") === 1) channels.reject(error);
  });
  const stdout = output(info.stdout);
  const stderr = output(info.stderr);
  let nextSend = 0;
  const callbacks = new Map<number, (error: Error | null) => void>();
  const child = Object.assign(new EventEmitter(), {
    ...info, stdin, stdout, stderr, stdio: [stdin, stdout, stderr], killed: false,
    exitCode: null as number | null, signalCode: null as NodeJS.Signals | null,
    kill(signal: NodeJS.Signals | number = "SIGTERM") {
      const sent = events.sync("kill", signal, () => live!.kill(signal));
      if (sent) child.killed = true;
      return sent;
    },
    disconnect() {
      events.sync("disconnect", null, () => live!.disconnect());
      child.connected = false;
    },
    send(message: unknown, cb?: (error: Error | null) => void) {
      if (cb !== undefined && typeof cb !== "function") return io.unsupported("IPC handle");
      const id = nextSend++;
      if (cb) callbacks.set(id, cb);
      return events.sync("send", [message, !!cb], () => {
        const data = message as Parameters<ChildProcess["send"]>[0];
        return cb ? live!.send(data, error => events.send(["sent", id, error])) : live!.send(data);
      });
    },
  });
  events.listen(frame => {
    const [kind, value] = frame;
    switch (kind) {
      case "stdout": case "stderr":
        child[kind]?.push(value);
        break;
      case "stdinError":
        stdin?.destroy(value);
        break;
      case "spawn": child.emit(kind); break;
      case "disconnect": child.connected = false; child.emit(kind); break;
      case "message": child.emit(kind, value); break;
      case "sent": {
        const callback = callbacks.get(value);
        if (!callback) return io.unsupported("unexpected IPC acknowledgement");
        callbacks.delete(value);
        callback(frame[2]);
        break;
      }
      case "error":
        if (!exec || child.listenerCount(kind)) child.emit(kind, value);
        break;
      case "exit":
        child.exitCode = value;
        child.signalCode = frame[2];
        child.emit(kind, value, frame[2]);
        break;
      case "close":
        stdin?.destroy();
        if (callback && frame[3]) callback(...frame[3]);
        child.emit(kind, value, frame[2]);
        return false;
      default: return io.unsupported("invalid child event");
    }
    return true;
  }, () => {
    if (live && live.exitCode === null && live.signalCode === null) live.kill();
  });
  return child;
}

export function supportPromisify(wrapped: (...args: unknown[]) => unknown) {
  Object.defineProperty(wrapped, promisify.custom, { value: (...args: unknown[]) => {
    let child: unknown;
    const promise = new Promise((resolve, reject) => {
      child = wrapped(...args, (error: Error | null, stdout: Output, stderr: Output) => {
        if (error) reject(Object.assign(error, { stdout, stderr }));
        else resolve({ stdout, stderr });
      });
    });
    return Object.assign(promise, { child });
  } });
}
