import { EventEmitter } from "node:events";
import { PassThrough } from "node:stream";
import { deserialize, Serializer } from "node:v8";
import type { Worker, WorkerOptions } from "node:worker_threads";
import { IOReplayError, type Session } from "./io-session.ts";
import { Channel, channelInput, type Channels } from "./node-channel.ts";

type WorkerEvent = ["online"] | ["error" | "messageerror" | "stdinError", Error]
  | ["message", Buffer] | ["stdout" | "stderr", Buffer] | ["exit", number];

function compactViews(value: unknown, seen = new Map<object, unknown>()): unknown {
  if (!value || typeof value !== "object") return value;
  if (seen.has(value)) return seen.get(value);
  if (ArrayBuffer.isView(value)) {
    if (!(value.buffer instanceof ArrayBuffer)) throw new TypeError("Shared worker view");
    if (value.byteLength === value.buffer.byteLength) return value;
    const bytes = value.buffer.slice(value.byteOffset, value.byteOffset + value.byteLength);
    const view = Buffer.isBuffer(value) ? new Uint8Array(bytes) : Reflect.construct(value.constructor, [bytes]);
    seen.set(value, view);
    return view;
  }
  if (value instanceof Map) {
    const copy = new Map();
    seen.set(value, copy);
    for (const [key, item] of value) copy.set(compactViews(key, seen), compactViews(item, seen));
    return copy;
  }
  if (value instanceof Set) {
    const copy = new Set();
    seen.set(value, copy);
    for (const item of value) copy.add(compactViews(item, seen));
    return copy;
  }
  if (!Array.isArray(value) && Object.getPrototypeOf(value) !== Object.prototype && Object.getPrototypeOf(value) !== null) {
    return value;
  }
  const copy = Array.isArray(value) ? new Array(value.length) : Object.create(null);
  seen.set(value, copy);
  for (const key of Object.keys(value)) {
    Object.defineProperty(copy, key, { value: compactViews(Reflect.get(value, key), seen), enumerable: true });
  }
  return copy;
}

function encode(value: unknown) {
  const serializer = new Serializer();
  serializer.writeHeader();
  serializer.writeValue(compactViews(value));
  return serializer.releaseBuffer();
}

function payload(io: Session, message: unknown, transfer: readonly unknown[]) {
  if (!transfer.every(item => item instanceof ArrayBuffer)) return io.unsupported("worker transfer type");
  try {
    return encode([message, transfer]);
  } catch {
    return io.unsupported("worker shared memory or uncloneable data");
  }
}

export function launchWorker(io: Session, channels: Channels, prototype: object, file: string | URL,
  options: WorkerOptions = {}, launch: () => Worker) {
  const events = new Channel<WorkerEvent>(io, channels, "worker");
  const { workerData, transferList = [], ...settings } = options;
  const data = payload(io, workerData, transferList);
  let live: Worker | undefined;
  const info = events.sync("start", [file, settings, data], () => {
    const peer = live = launch();
    peer.on("online", () => events.send(["online"]));
    peer.on("message", message => {
      try {
        events.send(["message", encode(message)]);
      } catch {
        channels.reject(new IOReplayError("invalid", "Unsupported worker message"));
      }
    });
    peer.on("messageerror", error => events.send(["messageerror", error]));
    peer.on("error", error => events.send(["error", error]));
    peer.on("exit", code => events.send(["exit", code]));
    peer.stdin?.on("error", error => events.send(["stdinError", error]));
    for (const name of ["stdout", "stderr"] as const) {
      peer[name].on("data", chunk => events.send([name, chunk]));
    }
    return { id: peer.threadId, name: peer.threadName, limits: peer.resourceLimits };
  });
  if (!live && transferList.length) structuredClone(null, { transfer: transferList as ArrayBuffer[] });
  const stdin = options.stdin ? channelInput(events, channels, () => live!.stdin!) : null;
  const stdout = new PassThrough();
  const stderr = new PassThrough();
  let exited = false;
  const worker = Object.setPrototypeOf(new EventEmitter(), prototype) as Worker;
  Object.defineProperties(worker, {
    threadId: { get: () => exited ? -1 : info.id },
    threadName: { get: () => exited ? null : info.name },
    resourceLimits: { get: () => exited ? {} : info.limits },
    stdin: { value: stdin }, stdout: { value: stdout }, stderr: { value: stderr },
  });
  Object.assign(worker, {
    postMessage(message: unknown, transfer: ArrayBuffer[] = []) {
      if (exited) return;
      events.sync("send", payload(io, message, transfer), () => live!.postMessage(message, transfer));
      if (!live && transfer.length) structuredClone(null, { transfer });
    },
    terminate() {
      if (exited) return Promise.resolve();
      events.sync("terminate", null, () => { void live!.terminate(); });
      return new Promise<number>(resolve => worker.once("exit", resolve));
    },
    ref() { live?.ref(); },
    unref() { live?.unref(); },
  });
  events.listen(frame => {
    const [name, value] = frame;
    switch (name) {
      case "online": worker.emit(name); break;
      case "message": worker.emit(name, deserialize(value)); break;
      case "error": case "messageerror": worker.emit(name, value); break;
      case "stdout": stdout.push(value); break;
      case "stderr": stderr.push(value); break;
      case "stdinError": stdin?.destroy(value); break;
      case "exit":
        exited = true;
        stdin?.destroy();
        stdout.push(null);
        stderr.push(null);
        worker.emit(name, value);
        return false;
      default: return io.unsupported("invalid worker event");
    }
    return true;
  }, () => { void live?.terminate(); });
  return worker;
}
