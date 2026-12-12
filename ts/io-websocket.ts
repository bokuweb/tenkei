import { Channels } from "./io-channels.ts";
import { IOReplayError } from "./io-error.ts";

type Frame =
  | ["open", string, string]
  | ["message", string | ArrayBuffer]
  | ["error"]
  | ["close", number, string, boolean];

type Effect = <R>(name: string, input: unknown, live: () => R | PromiseLike<R>) => Promise<R>;

function endpoint(input: string | URL, protocols: string[]) {
  const url = URL.parse(input, globalThis.location?.href);
  if (url?.protocol === "http:") url.protocol = "ws:";
  if (url?.protocol === "https:") url.protocol = "wss:";
  if (!url || !["ws:", "wss:"].includes(url.protocol) || url.href.includes("#")
    || protocols.some(value => !/^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/.test(value))
    || new Set(protocols).size !== protocols.length) {
    throw new DOMException("Invalid WebSocket URL or protocols", "SyntaxError");
  }
  return url;
}

export async function withWebSockets<T>(driver: () => T | PromiseLike<T>, effect: Effect,
  outside: <R>(action: () => R) => R = action => action()): Promise<T> {
  const Native = globalThis.WebSocket;
  if (!Native) return driver();
  const channels = new Channels();
  class Socket extends EventTarget {
    readonly url: string;
    readyState: number = Native.CONNECTING;
    protocol = "";
    extensions = "";
    #buffered = 0;
    get bufferedAmount() { return this.#buffered; }
    binaryType: BinaryType = "blob";
    #id = channels.next++;
    #peer?: WebSocket;
    #writes = new Set<Promise<void>>();

    constructor(input: string | URL, protocols: string | string[] = []) {
      super();
      const list = typeof protocols === "string" ? [protocols] : protocols;
      const url = endpoint(input, list);
      this.url = url.href;
      let queue!: ReadableStreamDefaultController<Frame>;
      const reader = new ReadableStream<Frame>({ start(controller) { queue = controller; } }).getReader();
      const receive = async () => {
        await effect(this.#id + ".connect", [url.href, list], () => outside(() => {
          const peer = this.#peer = new Native(url, list);
          peer.binaryType = "arraybuffer";
          peer.onopen = () => queue.enqueue(["open", peer.protocol, peer.extensions]);
          peer.onmessage = event => queue.enqueue(["message", event.data]);
          peer.onerror = () => queue.enqueue(["error"]);
          peer.onclose = event => queue.enqueue(["close", event.code, event.reason, event.wasClean]);
        }));
        for (;;) {
          const frame = await effect(this.#id + ".next", null, async () => (await reader.read()).value!);
          if (!Array.isArray(frame)) throw new IOReplayError("invalid", "Invalid WebSocket event");
          const [type, data] = frame;
          if (type === "open" && typeof data === "string" && typeof frame[2] === "string") {
            if (this.readyState === Native.CLOSING) continue;
            this.readyState = Native.OPEN;
            this.protocol = data;
            this.extensions = frame[2];
            this.dispatchEvent(new Event(type));
          } else if (type === "message" && (typeof data === "string" || data instanceof ArrayBuffer)) {
            const payload = this.binaryType === "blob" && data instanceof ArrayBuffer ? new Blob([data]) : data;
            this.dispatchEvent(new MessageEvent(type, { data: payload, origin: url.origin }));
          } else if (type === "error") {
            this.readyState = Native.CLOSED;
            this.dispatchEvent(new Event(type));
          } else if (type === "close" && typeof data === "number" && typeof frame[2] === "string" && typeof frame[3] === "boolean") {
            if (this.#writes.size) await Promise.all(this.#writes);
            this.readyState = Native.CLOSED;
            this.dispatchEvent(new CloseEvent(type, { code: data, reason: frame[2], wasClean: frame[3] }));
            return;
          } else {
            throw new IOReplayError("invalid", "Invalid WebSocket event");
          }
        }
      };
      const done = receive();
      channels.pending.set(done, () => this.#peer?.close());
      done.then(() => channels.pending.delete(done), channels.reject);
    }

    #write(op: string, input: unknown, live: () => void, size = 0) {
      this.#buffered += size;
      const pending = effect(this.#id + "." + op, input, () => outside(live));
      this.#writes.add(pending);
      pending.then(() => {
        this.#buffered -= size;
        this.#writes.delete(pending);
      }, channels.reject);
    }

    send(data: string | Blob | BufferSource) {
      if (this.readyState === Native.CONNECTING) throw new DOMException("Socket is connecting", "InvalidStateError");
      if (this.readyState !== Native.OPEN) return;
      const payload = ArrayBuffer.isView(data)
        ? new Uint8Array(data.buffer, data.byteOffset, data.byteLength).slice().buffer : data;
      const size = typeof payload === "string" ? new TextEncoder().encode(payload).length
        : payload instanceof Blob ? payload.size : payload.byteLength;
      this.#write("send", payload, () => this.#peer!.send(data), size);
    }

    close(code?: number, reason = "") {
      if (code !== undefined && code !== 1000 && !(code >= 3000 && code <= 4999)) {
        throw new DOMException("Invalid WebSocket close code", "InvalidAccessError");
      }
      if (new TextEncoder().encode(reason).length > 123) throw new DOMException("Close reason too long", "SyntaxError");
      if (this.readyState >= Native.CLOSING) return;
      this.readyState = Native.CLOSING;
      this.#write("close", [code, reason], () => this.#peer!.close(code, reason));
    }
  }
  Object.setPrototypeOf(Socket.prototype, Native.prototype);
  for (const type of ["open", "message", "error", "close"]) {
    const handlers = new WeakMap<Socket, EventListener>();
    Object.defineProperty(Socket.prototype, "on" + type, {
      get() { return handlers.get(this) ?? null; },
      set(listener) {
        const prev = handlers.get(this);
        if (prev) this.removeEventListener(type, prev);
        handlers.delete(this);
        if (typeof listener === "function") {
          handlers.set(this, listener);
          this.addEventListener(type, listener);
        }
      },
    });
  }
  globalThis.WebSocket = new Proxy(Native, {
    construct(_target, [url, protocols]) { return new Socket(url, protocols); },
  });
  try {
    return await channels.run(driver);
  } finally {
    globalThis.WebSocket = Native;
  }
}
