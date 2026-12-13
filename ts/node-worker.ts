import { EventEmitter, on } from "node:events";
import { PassThrough } from "node:stream";
import { deserialize, Serializer } from "node:v8";
import { MessageChannel, MessagePort, type Worker, type WorkerOptions } from "node:worker_threads";
import { IOReplayError, type Session } from "./io-session.ts";
import { WorkerMemory } from "./node-worker-memory.ts";
import { Channel, channelInput, type Channels } from "./node-channel.ts";

type WorkerEvent = ["online"] | ["error" | "messageerror" | "stdinError", Error]
  | Incoming | ["stdout" | "stderr", Buffer] | ["exit", number];

function compactViews(value: unknown, seen = new Map<object, unknown>(), ports?: MessagePort[]): unknown {
  if (!value || typeof value !== "object") return value;
  if (seen.has(value)) return seen.get(value);
  if (ports && value instanceof MessagePort) {
    const token = {};
    ports.push(value);
    seen.set(value, token);
    return token;
  }
  if (ArrayBuffer.isView(value)) {
    if (!(value.buffer instanceof ArrayBuffer)) return value;
    if (value.byteLength === value.buffer.byteLength) return value;
    const bytes = value.buffer.slice(value.byteOffset, value.byteOffset + value.byteLength);
    const view = Buffer.isBuffer(value) ? new Uint8Array(bytes) : Reflect.construct(value.constructor, [bytes]);
    seen.set(value, view);
    return view;
  }
  if (value instanceof Map) {
    const copy = new Map();
    seen.set(value, copy);
    for (const [key, item] of value) copy.set(compactViews(key, seen, ports), compactViews(item, seen, ports));
    return copy;
  }
  if (value instanceof Set) {
    const copy = new Set();
    seen.set(value, copy);
    for (const item of value) copy.add(compactViews(item, seen, ports));
    return copy;
  }
  if (!Array.isArray(value) && Object.getPrototypeOf(value) !== Object.prototype && Object.getPrototypeOf(value) !== null) {
    return value;
  }
  const copy = Array.isArray(value) ? new Array(value.length) : {};
  seen.set(value, copy);
  for (const key of Object.keys(value)) {
    Object.defineProperty(copy, key, {
      value: compactViews(Reflect.get(value, key), seen, ports),
      enumerable: true, writable: true, configurable: true,
    });
  }
  return copy;
}

function serialize(value: unknown) {
  const serializer = new Serializer();
  serializer.writeHeader();
  serializer.writeValue(value);
  return serializer.releaseBuffer();
}

type Transfer = ArrayBuffer | MessagePort;
type PortEvent = ["send"] | Incoming | ["close"];

type Incoming = ["message" | "ports", Buffer];

function incoming(io: Session, channels: Channels, send: (event: Incoming) => void, memory?: WorkerMemory) {
  const pending: MessagePort[][] = [];
  function capture(message: unknown) {
    const ports: MessagePort[] = [];
    try {
      const seen = new Map<object, unknown>();
      const graph = compactViews(message, seen, ports);
      if (!ports.length) return send(["message", serialize(graph)]);
      const data = serialize([graph, ports.map(port => seen.get(port))]);
      pending.push(ports);
      send(["ports", data]);
    } catch {
      for (const port of ports) port.close();
      channels.reject(new IOReplayError("invalid", "Unsupported worker message"));
    }
  }
  function restore(name: Incoming[0], data: Buffer) {
    const decoded = deserialize(data);
    if (name === "message") return { message: decoded, ports: [] };
    if (!Array.isArray(decoded) || decoded.length !== 2 || !Array.isArray(decoded[1])) {
      return io.unsupported("invalid worker port frame");
    }
    const [graph, tokens] = decoded;
    if (!tokens.length || new Set(tokens).size !== tokens.length ||
      !tokens.every(token => token && typeof token === "object")) {
      return io.unsupported("invalid worker port references");
    }
    const live = pending.shift();
    const replacements = new Map<object, MessagePort>();
    for (const [index, token] of tokens.entries()) {
      const pair = new MessageChannel();
      relayPort(io, channels, pair.port2, live?.[index], memory);
      replacements.set(token, pair.port1);
    }
    const ports = [...replacements.values()];
    const message = compactViews(graph, new Map<object, unknown>(replacements));
    return { message, ports };
  }
  function close() {
    for (const ports of pending) for (const port of ports) port.close();
  }
  return { capture, restore, close };
}

function relayPort(io: Session, channels: Channels, source: MessagePort, peer?: MessagePort, memory?: WorkerMemory) {
  const port = structuredClone(source, { transfer: [source] });
  const events = new Channel<PortEvent>(io, channels, "worker.port");
  const inbox = incoming(io, channels, events.send, memory);
  peer?.on("message", inbox.capture);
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
      const ports: MessagePort[] = [];
      compactViews(message, new Map(), ports);
      try {
        transferMessage(io, channels, events, "relay", [], message, ports,
          (value, list) => peer!.postMessage(value, list), memory);
      } catch (error) {
        for (const port of ports) port.close();
        throw error;
      }
      return true;
    } finally {
      clearTimeout(timer);
    }
  }
  port.on("close", () => peer?.close());
  const close = () => {
    inbox.close();
    port.close();
    peer?.close();
  };
  events.listen(([name, value]) => {
    if (name === "send") return send();
    memory?.checkpoint(io, events, name, peer !== undefined);
    if (name === "close") {
      if (queued) throw new IOReplayError("drift", "Extra Worker port message");
      close();
      return false;
    }
    if (name !== "message" && name !== "ports") return io.unsupported("invalid port event");
    const { message, ports } = inbox.restore(name, value);
    port.postMessage(message, ports);
    return true;
  }, close);
}

function transferMessage<T, E extends WorkerEvent | PortEvent>(io: Session, channels: Channels, events: Channel<E>,
  op: "send" | "start" | "relay", settings: unknown[], message: unknown, list: readonly unknown[],
  send: (message: unknown, transfer: Transfer[]) => T, memory?: WorkerMemory) {
  const ports = list.filter((item): item is MessagePort => item instanceof MessagePort);
  const buffers = list.filter((item): item is ArrayBuffer => item instanceof ArrayBuffer);
  if (buffers.length + ports.length !== list.length || new Set(list).size !== list.length) {
    return io.unsupported("worker transfer type or duplicate entry");
  }
  let data: unknown;
  try {
    const tokens = new Map(ports.map((port, index) => [port, { index }]));
    const graph = compactViews(op === "relay" && !ports.length ? message : [message, list], tokens);
    data = memory ? memory.encode(graph, op === "relay" ? "port" : "worker") : serialize(graph);
  } catch {
    return io.unsupported("worker shared memory or uncloneable data");
  }
  let pairs: MessageChannel[] | undefined;
  const result = events.sync(op === "relay" ? "send" : op, op === "start" ? [...settings, data] : data, () => {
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
  ports.forEach((port, index) => relayPort(io, channels, port, pairs?.[index].port1, memory));
  return result;
}

export function launchWorker(io: Session, channels: Channels, prototype: object, file: string | URL,
  options: WorkerOptions = {}, launch: (options: WorkerOptions) => Worker, shared?: WeakSet<SharedArrayBuffer>) {
  const memory = shared && new WorkerMemory(shared);
  const events = new Channel<WorkerEvent>(io, channels, "worker");
  const inbox = incoming(io, channels, events.send, memory);
  const { workerData, transferList = [], ...settings } = options;
  let live: Worker | undefined;
  const info = transferMessage(io, channels, events, "start", [file, settings], workerData, transferList,
    (workerData, transferList) => {
      const peer = live = launch({ ...settings, workerData, transferList });
      peer.on("online", () => events.send(["online"]));
      peer.on("message", inbox.capture);
      peer.on("messageerror", error => events.send(["messageerror", error]));
      peer.on("error", error => events.send(["error", error]));
      peer.on("exit", code => events.send(["exit", code]));
      peer.stdin?.on("error", error => events.send(["stdinError", error]));
      for (const name of ["stdout", "stderr"] as const) {
        peer[name].on("data", chunk => events.send([name, chunk]));
      }
      return { id: peer.threadId, name: peer.threadName, limits: peer.resourceLimits };
    }, memory);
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
        (value, list) => live!.postMessage(value, list), memory);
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
    memory?.checkpoint(io, events, name, live !== undefined);
    switch (name) {
      case "online": events.emit(worker, name); break;
      case "message":
      case "ports": events.emit(worker, "message", inbox.restore(name, value).message); break;
      case "error": case "messageerror": events.emit(worker, name, value); break;
      case "stdout": stdout.push(value); break;
      case "stderr": stderr.push(value); break;
      case "stdinError": stdin?.destroy(value); break;
      case "exit":
        memory?.close();
        exited = true;
        stdin?.destroy();
        stdout.push(null);
        stderr.push(null);
        events.emit(worker, name, value);
        return false;
      default: return io.unsupported("invalid worker event");
    }
    return true;
  }, () => { memory?.close(); inbox.close(); void live?.terminate(); });
  return worker;
}
