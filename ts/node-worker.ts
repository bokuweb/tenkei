import { EventEmitter, on } from "node:events";
import { PassThrough } from "node:stream";
import { deserialize, Serializer } from "node:v8";
import { MessageChannel, MessagePort, type Worker, type WorkerOptions } from "node:worker_threads";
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

function encode(value: unknown, ports?: Map<object, unknown>) {
  const serializer = new Serializer();
  serializer.writeHeader();
  serializer.writeValue(compactViews(value, ports));
  return serializer.releaseBuffer();
}

type Transfer = ArrayBuffer | MessagePort;
type PortEvent = ["send"] | ["message", Buffer] | ["close"];

function relayPort(io: Session, channels: Channels, source: MessagePort, peer?: MessagePort) {
  const port = structuredClone(source, { transfer: [source] });
  const events = new Channel<PortEvent>(io, channels, "worker.port");
  peer?.on("message", message => {
    try {
      events.send(["message", encode(message)]);
    } catch {
      channels.reject(new IOReplayError("invalid", "Unsupported port message"));
    }
  });
  peer?.on("messageerror", error => channels.reject(error));
  port.on("messageerror", error => channels.reject(error));
  peer?.on("close", () => events.send(["close"]));
  const outbound = on(port, "message", { close: ["close"] });
  let queued = 0;
  port.on("message", () => {
    queued++;
    if (peer) events.send(["send"]);
  });
  async function send() {
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      const next = await Promise.race([outbound.next(), new Promise<never>((_, reject) => {
        timer = setTimeout(() => reject(new IOReplayError("pending", "Missing Worker port message")), 5000);
      })]);
      if (next.done) throw new IOReplayError("drift", "Worker port closed before a recorded message");
      queued--;
      const [message] = next.value;
      events.sync("send", encode(message), () => peer!.postMessage(message));
      return true;
    } finally {
      clearTimeout(timer);
    }
  }
  port.on("close", () => peer?.close());
  const close = () => {
    port.close();
    peer?.close();
  };
  events.listen(([name, value]) => {
    if (name === "send") return send();
    if (name === "close") {
      if (queued) throw new IOReplayError("drift", "Extra Worker port message");
      close();
      return false;
    }
    if (name !== "message") return io.unsupported("invalid port event");
    port.postMessage(deserialize(value));
    return true;
  }, close);
}

function transferMessage<T>(io: Session, channels: Channels, events: Channel<WorkerEvent>,
  op: "send" | "start", settings: unknown[], message: unknown, list: readonly unknown[],
  send: (message: unknown, transfer: Transfer[]) => T) {
  const ports = list.filter((item): item is MessagePort => item instanceof MessagePort);
  const buffers = list.filter((item): item is ArrayBuffer => item instanceof ArrayBuffer);
  if (buffers.length + ports.length !== list.length || new Set(list).size !== list.length) {
    return io.unsupported("worker transfer type or duplicate entry");
  }
  let data: Buffer;
  try {
    data = encode([message, list], new Map(ports.map((port, index) => [port, { index }])));
  } catch {
    return io.unsupported("worker shared memory or uncloneable data");
  }
  let pairs: MessageChannel[] | undefined;
  const result = events.sync(op, op === "start" ? [...settings, data] : data, () => {
    pairs = ports.map(() => new MessageChannel());
    if (!pairs.length) return send(message, buffers);
    const endpoints = pairs.map(pair => pair.port2);
    const replacements = new Map(ports.map((port, index) => [port, endpoints[index]]));
    try {
      return send(compactViews(message, replacements), [...buffers, ...endpoints]);
    } catch (error) {
      for (const pair of pairs) pair.port1.close();
      throw error;
    }
  });
  if (!pairs && buffers.length) structuredClone(null, { transfer: buffers });
  ports.forEach((port, index) => relayPort(io, channels, port, pairs?.[index].port1));
  return result;
}

export function launchWorker(io: Session, channels: Channels, prototype: object, file: string | URL,
  options: WorkerOptions = {}, launch: (options: WorkerOptions) => Worker) {
  const events = new Channel<WorkerEvent>(io, channels, "worker");
  const { workerData, transferList = [], ...settings } = options;
  let live: Worker | undefined;
  const info = transferMessage(io, channels, events, "start", [file, settings], workerData, transferList,
    (workerData, transferList) => {
      const peer = live = launch({ ...settings, workerData, transferList });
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
    postMessage(message: unknown, transfer: Transfer[] = []) {
      if (exited) return;
      transferMessage(io, channels, events, "send", [], message, transfer,
        (value, list) => live!.postMessage(value, list));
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
