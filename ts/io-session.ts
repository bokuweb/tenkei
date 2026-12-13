import { IOReplayError } from "./io-error.ts";
import { withWebSockets } from "./io-websocket.ts";

type Entry = {
  key: string;
  upload?: string;
  finish: number;
  outcome: "return" | "throw";
  data: string;
};

export type IOTape = { version: 1; calls: Entry[] };

export type IOCodec<T> = {
  encode(value: T): unknown;
  decode(data: unknown): T;
};

export type IOOptions = { settleTimeoutMs?: number };
export type CallbackFailureMapper<T> = (value: T, error: unknown) => T;

export type IOContext = {
  call<T>(name: string, input: unknown, live: () => T | PromiseLike<T>, codec?: IOCodec<T>): Promise<T>;
};

export type Session = IOContext & {
  readonly failed: boolean;
  readonly tracksCallbacks: boolean;
  track(promise: Promise<unknown>): void;
  callback(action: () => unknown, onFailure?: () => void): void;
  run<T>(driver: () => T | PromiseLike<T>, onCallbackFailure?: CallbackFailureMapper<T>): Promise<Result<T>>;
  dispatchFirst(): void;
  sync<T>(name: string, input: unknown, live: () => T, hash: (text: string) => string, codec?: IOCodec<T>): T;
  onSync<T>(name: string, input: unknown, hash: (text: string) => string, receive: (value: T) => unknown, codec?: IOCodec<T>): () => void;
  unsupported(name: string): never;
};

export { IOReplayError };

function invalid(): never {
  throw new IOReplayError("invalid", "Invalid I/O tape or unsupported value. Use a codec for custom types.");
}

function base64(bytes: Uint8Array): string {
  let text = "";
  for (let i = 0; i < bytes.length; i += 8192) text += String.fromCharCode(...bytes.subarray(i, i + 8192));
  return btoa(text);
}

const errorFields = ["errno", "syscall", "path", "dest", "address", "port", "hostname", "killed", "cmd", "status", "signal", "output", "pid", "stdout", "stderr"];

function tagValue(value: unknown): unknown {
  if (value === undefined) return ["undefined"];
  if (typeof value === "bigint") return ["bigint", String(value)];
  if (typeof value === "number" && (!Number.isFinite(value) || Object.is(value, -0))) {
    return ["number", Object.is(value, -0) ? "-0" : String(value)];
  }
  if (typeof value === "function" || typeof value === "symbol") invalid();
  if (value === null || typeof value !== "object") return value;
  if (typeof Buffer !== "undefined" && Buffer.isBuffer(value)) return ["nodeBuffer", base64(value)];
  if (value instanceof Uint8Array) return ["bytes", base64(value)];
  if (value instanceof ArrayBuffer) return ["buffer", base64(new Uint8Array(value))];
  if (value instanceof Date) return ["date", tagValue(value.getTime())];
  if (value instanceof URL) return ["url", value.href];
  if (value instanceof Error) {
    const fields = Object.entries(value).filter(([key]) => errorFields.includes(key));
    const tagged = [value instanceof DOMException ? "dom" : "error", value.name, value.message,
      tagValue(value.cause), tagValue("code" in value ? value.code : undefined)];
    if (fields.length) tagged.push(tagValue(Object.fromEntries(fields)));
    return tagged;
  }
  if (Array.isArray(value)) {
    if (Object.keys(value).length !== value.length || Object.keys(value).some((key, i) => key !== String(i))) invalid();
    return ["array", value.map(tagValue)];
  }
  if (Object.getPrototypeOf(value) !== Object.prototype || Object.getOwnPropertySymbols(value).length) invalid();
  return ["object", Object.getOwnPropertyNames(value).map(key => {
    const descriptor = Object.getOwnPropertyDescriptor(value, key);
    if (!descriptor?.enumerable || !("value" in descriptor)) invalid();
    return [key, tagValue(descriptor.value)];
  })];
}

function unpack(data: unknown): unknown {
  if (data === null || ["string", "number", "boolean"].includes(typeof data)) return data;
  if (!Array.isArray(data)) invalid();
  const [tag, value, message, cause, code] = data;
  switch (tag) {
    case "undefined": return undefined;
    case "bigint": return BigInt(value);
    case "number": return Number(value);
    case "date": return new Date(Number(unpack(value)));
    case "url": return new URL(value);
    case "nodeBuffer":
      if (typeof Buffer === "undefined") invalid();
      return Buffer.from(value, "base64");
    case "bytes":
    case "buffer": {
      const bytes = Uint8Array.from(atob(value), char => char.charCodeAt(0));
      return tag === "bytes" ? bytes : bytes.buffer;
    }
    case "array": return value.map(unpack);
    case "object": return Object.fromEntries(value.map(([key, item]: [string, unknown]) => [key, unpack(item)]));
    case "dom": return new DOMException(message, value);
    case "error": {
      const Type = [TypeError, RangeError, ReferenceError, SyntaxError, URIError, EvalError]
        .find(type => type.name === value) ?? Error;
      const error = new Type(message);
      if (error.name !== value) error.name = value;
      const reason = unpack(cause);
      if (reason !== undefined) error.cause = reason;
      const id = unpack(code);
      if (id !== undefined) Object.assign(error, { code: id });
      if (data.length > 5) {
        const fields = unpack(data[5]);
        if (!fields || typeof fields !== "object") invalid();
        for (const key of Object.keys(fields)) {
          if (!errorFields.includes(key)) invalid();
          Object.assign(error, { [key]: Reflect.get(fields, key) });
        }
      }
      return error;
    }
    default: invalid();
  }
}

function encode(value: unknown): string {
  return JSON.stringify(tagValue(value));
}

function parse(tape: unknown): Entry[] {
  if (!tape || typeof tape !== "object" || !("version" in tape) || tape.version !== 1 ||
      !("calls" in tape) || !Array.isArray(tape.calls)) invalid();
  const size = tape.calls.length;
  const seen = new Set<number>();
  return Array.from(tape.calls, entry => {
    if (!entry || typeof entry !== "object") invalid();
    const { key, upload, finish, outcome, data } = entry;
    if (upload !== undefined && (typeof upload !== "string" || !/^[A-Za-z0-9+/]{43}=$/.test(upload))) invalid();
    if (typeof key !== "string" || !/^[A-Za-z0-9+/]{43}=$/.test(key) ||
        !Number.isInteger(finish) || finish < 0 || finish >= size || seen.has(finish) ||
        (outcome !== "return" && outcome !== "throw") || typeof data !== "string") invalid();
    seen.add(finish);
    try {
      if (encode(unpack(JSON.parse(data))) !== data) invalid();
    } catch {
      invalid();
    }
    return { key, upload, finish, outcome, data };
  });
}

function fingerprint(input: unknown): Promise<string> {
  const bytes = new TextEncoder().encode(encode(input));
  return crypto.subtle.digest("SHA-256", bytes).then(hash => base64(new Uint8Array(hash)));
}

function headersOf(headers: Headers, response = false): [string, string][] {
  const pairs: [string, string][] = [];
  headers.forEach((value, key) => {
    if (response && /cookie|auth|token|secret|credential|session|password|api[-_]?key|^location$|^link$/i.test(key)) return;
    pairs.push([key, value]);
  });
  return pairs;
}

function snapshot(response: Response, method: string) {
  const empty = method === "HEAD" || [204, 205, 304].includes(response.status);
  return {
    status: response.status, statusText: response.statusText, headers: headersOf(response.headers, true),
    body: !empty && response.body ? "stream" : null,
    redirected: response.redirected, type: response.type,
    url: response.redirected ? response.url.split(/[?#]/)[0] : null,
  };
}

function restore(data: unknown, url: string, responses: WeakSet<Response>, stream: () => ReadableStream<Uint8Array>): Response {
  if (!data || typeof data !== "object" || !("status" in data) || typeof data.status !== "number" ||
      !("statusText" in data) || typeof data.statusText !== "string" ||
      !("headers" in data) || !Array.isArray(data.headers) ||
      !("body" in data) || !(data.body === null || data.body === "stream" || data.body instanceof ArrayBuffer) ||
      !("redirected" in data) || typeof data.redirected !== "boolean" ||
      !("type" in data) || typeof data.type !== "string" ||
      !("url" in data) || !(data.url === null || typeof data.url === "string")) invalid();
  const body = data.body === "stream" ? stream() : data.body;
  const decorate = (response: Response): Response => {
    if (data.body === "stream") responses.add(response);
    return Object.defineProperties(response, {
      url: { value: data.url ?? url }, redirected: { value: data.redirected }, type: { value: data.type },
      clone: { value: () => decorate(Response.prototype.clone.call(response)) },
    });
  };
  return decorate(new Response(body, { status: data.status, statusText: data.statusText, headers: data.headers }));
}

type Result<R> = { outcome: "return"; value: R } | { outcome: "throw"; error: unknown };

async function invoke<R>(live: () => R | PromiseLike<R>): Promise<Result<R>> {
  try {
    return { outcome: "return", value: await live() };
  } catch (error) {
    return { outcome: "throw", error };
  }
}

function eventTurn(): Promise<void> {
  return new Promise(resolve => {
    const { port1, port2 } = new MessageChannel();
    port1.onmessage = () => {
      port1.close();
      port2.close();
      resolve();
    };
    port2.postMessage(null);
  });
}

let active = false;

async function scope<T>(
  mode: { record: Entry[] } | { replay: Entry[] },
  driver: (io: Session) => Promise<Result<T>>,
  { settleTimeoutMs }: IOOptions,
  deliveryTurn?: () => Promise<void>,
  outside?: <R>(action: () => R) => R,
): Promise<T> {
  if (active) throw new IOReplayError("busy", "An I/O scope is already active");
  if (settleTimeoutMs !== undefined &&
      (!Number.isInteger(settleTimeoutMs) || settleTimeoutMs < 1 || settleTimeoutMs > 2_147_483_647)) {
    throw new IOReplayError("invalid", "settleTimeoutMs must be an integer from 1 to 2147483647");
  }
  const pending = settleTimeoutMs === undefined ? undefined : new Set<Promise<unknown>>();
  const setTimeout = globalThis.setTimeout.bind(globalThis);
  const clearTimeout = globalThis.clearTimeout.bind(globalThis);
  const original = Object.getOwnPropertyDescriptor(globalThis, "fetch");
  const liveFetch = globalThis.fetch;
  let started = 0;
  let finished = 0;
  let closed = false;
  let failure: IOReplayError | undefined;
  const waiting = new Map<number, { release(): void; reject(error: Error): void }>();

  function fail(error: IOReplayError) {
    failure ??= error;
    for (const gate of waiting.values()) gate.reject(failure);
    waiting.clear();
    return failure;
  }

  function start() {
    if (closed) throw new IOReplayError("closed", "The I/O scope ended");
    if (failure) throw failure;
    return started++;
  }

  function save<R>(entries: Entry[], index: number, key: string, result: Result<R>, codec?: IOCodec<R>) {
    const data = encode(result.outcome === "throw" ? result.error : codec ? codec.encode(result.value) : result.value);
    entries[index] = { key, finish: finished++, outcome: result.outcome, data };
  }

  function lookup(entries: Entry[], index: number, key: string) {
    if (failure) throw failure;
    const entry = entries[index];
    if (!entry) throw new IOReplayError("exhausted", `No recorded I/O call at index ${index}`);
    if (entry.key !== key) throw new IOReplayError("drift", `I/O input changed at index ${index}`);
    if (entry.upload !== undefined && !uploads.has(index)) invalid();
    return entry;
  }

  const listeners = new Map<string, () => void>();

  let scheduled = false;

  function dispatch(firstOnly = false) {
    if (!("replay" in mode) || closed || failure) return;
    while (listeners.size) {
      const next = mode.replay[started];
      if (next?.finish !== finished) return;
      const receive = listeners.get(next.key);
      if (!receive) return;
      receive();
      if (firstOnly) return;
    }
  }

  function callbackFailed(error: unknown) {
    fail(error instanceof IOReplayError ? error : new IOReplayError("invalid", "Invalid replay callback"));
  }

  function resume(firstOnly = false) {
    try {
      dispatch(firstOnly);
    } catch (error) {
      callbackFailed(error);
    }
  }

  function consume<R>(entry: Entry, codec?: IOCodec<R>): Result<R> {
    const data = unpack(JSON.parse(entry.data));
    const result: Result<R> = entry.outcome === "throw"
      ? { outcome: "throw", error: data }
      : { outcome: "return", value: codec ? codec.decode(data) : data as R };
    finished++;
    waiting.get(finished)?.release();
    if (!scheduled && listeners.size && "replay" in mode && listeners.has(mode.replay[started]?.key)) {
      scheduled = true;
      queueMicrotask(() => {
        scheduled = false;
        resume();
      });
    }
    return result;
  }

  function sync<R>(name: string, input: unknown, live: () => R, hash: (text: string) => string, codec?: IOCodec<R>): R {
    const index = start();
    let result: Result<R>;
    try {
      const key = hash(encode(["sync", name, input]));
      if ("record" in mode) {
        try {
          result = { outcome: "return", value: live() };
        } catch (error) {
          result = { outcome: "throw", error };
        }
        save(mode.record, index, key, result, codec);
      } else {
        const entry = lookup(mode.replay, index, key);
        if (finished < entry.finish) dispatch();
        if (finished !== entry.finish) throw new IOReplayError("drift", `Synchronous I/O order changed at index ${index}`);
        result = consume(entry, codec);
      }
    } catch (error) {
      throw fail(error instanceof IOReplayError ? error : new IOReplayError("invalid", `Invalid I/O call at index ${index}`));
    }
    if (result.outcome === "throw") throw result.error;
    return result.value;
  }

  function track(promise: Promise<unknown>) {
    if (!pending) return;
    pending.add(promise);
    const release = () => pending.delete(promise);
    promise.then(release, release);
  }

  let callbackError: { outcome: "throw"; error: unknown } | undefined;
  function callback(action: () => unknown, onFailure?: () => void) {
    if (!pending) return action();
    track(invoke(action).then(result => {
      if (result.outcome === "throw") {
        callbackError ??= result;
        onFailure?.();
      }
    }));
  }

  function performEffect<R>(
    identify: () => Promise<string>, live: () => R | PromiseLike<R>, codec?: IOCodec<R>,
    replayTurn = deliveryTurn ?? (pending ? eventTurn : undefined),
  ): Promise<R> {
    const effect = executeEffect(identify, live, codec, replayTurn);
    track(effect);
    return effect;
  }

  async function run<R>(driver: () => R | PromiseLike<R>, onCallbackFailure?: CallbackFailureMapper<R>): Promise<Result<R>> {
    if (!pending) return { outcome: "return", value: await driver() };
    const result = await invoke(driver);
    let timer: ReturnType<typeof setTimeout> | undefined;
    const timeout = new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(fail(new IOReplayError("pending", "Timed out waiting for outstanding I/O"))), settleTimeoutMs);
    });
    try {
      do {
        if (!failure && pending.size) await Promise.race([Promise.allSettled(pending), timeout]);
        await Promise.race([(deliveryTurn ?? eventTurn)(), timeout]);
        if (failure) throw failure;
      } while (pending.size);
      if (result.outcome === "throw" || !callbackError) return result;
      if (!onCallbackFailure || callbackError.error instanceof IOReplayError) return callbackError;
      return { outcome: "return", value: onCallbackFailure(result.value, callbackError.error) };
    } finally {
      clearTimeout(timer);
    }
  }

  async function executeEffect<R>(
    identify: () => Promise<string>, live: () => R | PromiseLike<R>, codec?: IOCodec<R>,
    replayTurn?: () => Promise<void>,
  ): Promise<R> {
    const index = start();
    let result: Result<R>;
    try {
      if ("record" in mode) {
        const [key, observed] = await Promise.all([identify(), invoke(live)]);
        if (deliveryTurn) await deliveryTurn();
        if (pending && failure) throw failure;
        result = observed;
        save(mode.record, index, key, result, codec);
      } else {
        const entry = lookup(mode.replay, index, await identify());
        if (finished < entry.finish) dispatch();
        if (finished !== entry.finish) {
          await new Promise<void>((resolve, reject) => {
            const timer = setTimeout(() => reject(new IOReplayError("pending", `Missing I/O completion ${finished}`)), 5000);
            waiting.set(entry.finish, {
              release() { clearTimeout(timer); resolve(); },
              reject(error) { clearTimeout(timer); reject(error); },
            });
          });
          waiting.delete(entry.finish);
        }
        if (replayTurn) await replayTurn();
        if (pending && failure) throw failure;
        result = consume(entry, codec);
      }
    } catch (error) {
      throw fail(error instanceof IOReplayError ? error : new IOReplayError("invalid", `Invalid I/O call at index ${index}`));
    }
    if (result.outcome === "throw") throw result.error;
    return result.value;
  }

  const responses = new WeakSet<Response>();
  const streams = new Set<() => void>();
  const aborts = new Set<Promise<void>>();
  function responseBody(id: number, signal: AbortSignal, live?: ReadableStream<Uint8Array> | null) {
    const reader = live?.getReader();
    const abort = () => {
      const result = performEffect(() => fingerprint(["fetch.abort", id, signal.reason]), () => {});
      aborts.add(result);
      result.then(() => aborts.delete(result), () => aborts.delete(result));
    };
    const finish = () => {
      signal.removeEventListener("abort", abort);
      streams.delete(stop);
    };
    const stop = () => {
      finish();
      void reader?.cancel().catch(() => {});
    };
    signal.addEventListener("abort", abort, { once: true });
    streams.add(stop);
    let cancelled = false;
    let pending: Promise<Uint8Array<ArrayBuffer> | null> | undefined;
    return new ReadableStream({
      type: "bytes",
      async pull(controller) {
        pending = performEffect(() => fingerprint(["fetch.read", id, signal.aborted]), async () => {
          const chunk = await reader!.read();
          return chunk.done ? null : new Uint8Array(chunk.value);
        }, {
          encode: bytes => bytes,
          decode(data) {
            if (data === null) return null;
            if (!(data instanceof Uint8Array) || !data.length) invalid();
            return new Uint8Array(data);
          },
        }, deliveryTurn ?? eventTurn);
        try {
          const bytes = await pending;
          if (cancelled) return;
          if (bytes) controller.enqueue(bytes);
          else {
            finish();
            controller.close();
            controller.byobRequest?.respond(0);
          }
        } catch (error) {
          stop();
          throw error;
        } finally {
          pending = undefined;
        }
      },
      async cancel(reason) {
        cancelled = true;
        try {
          await performEffect(() => fingerprint(["fetch.cancel", id, reason]), () => reader!.cancel(reason));
          await pending;
          finish();
        } catch (error) {
          stop();
          throw error;
        }
      },
    });
  }

  const uploads = new Map<number, Promise<string | IOReplayError>>();
  async function uploadDigest(body: ReadableStream<Uint8Array>, signal: AbortSignal) {
    const reader = body.getReader();
    const stop = () => { void reader.cancel().catch(() => {}); };
    streams.add(stop);
    signal.addEventListener("abort", stop, { once: true });
    if (signal.aborted) stop();
    try {
      let digest = "";
      while (true) {
        const chunk = await reader.read();
        if (chunk.done) return fingerprint([digest, signal.aborted]);
        if (!(chunk.value instanceof Uint8Array)) invalid();
        digest = await fingerprint([digest, new Uint8Array(chunk.value)]);
      }
    } finally {
      streams.delete(stop);
      signal.removeEventListener("abort", stop);
      reader.releaseLock();
    }
  }

  async function checkUploads() {
    const checks = Array.from(uploads, async ([id, hash]) => {
      const digest = await hash;
      if (digest instanceof IOReplayError) throw digest;
      if ("record" in mode) mode.record[id].upload = digest;
      else if (mode.replay[id].upload !== digest) {
        throw new IOReplayError("drift", `Upload changed at index ${id}`);
      }
    });
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      await Promise.race([Promise.all(checks), new Promise<never>((_, reject) => {
        timer = setTimeout(() => reject(new IOReplayError("pending", "The driver left an upload open")), 5000);
      })]);
    } finally {
      clearTimeout(timer);
    }
  }

  const intercept: typeof fetch = (input, init) => {
    let request: Request;
    let url: string;
    const id = started;
    let recorded: ReturnType<typeof snapshot>;
    return performEffect(() => {
      request = new Request(input, init);
      url = request.url.split("#")[0];
      const fields = ["fetch", request.method, url, headersOf(request.headers), request.credentials,
        request.mode, request.cache, request.redirect, request.integrity, request.referrer,
        request.referrerPolicy, request.keepalive, request.signal.aborted];
      if (!request.body) return fingerprint([...fields, null]);
      const upload = "record" in mode ? request.clone() : request;
      const streaming = "record" in mode
        ? init?.body instanceof ReadableStream || (input instanceof Request && init?.body == null)
        : mode.replay[id]?.upload !== undefined;
      if (streaming) {
        const hash = uploadDigest(upload.body!, request.signal)
          .catch(() => fail(new IOReplayError("invalid", `Cannot read upload at index ${id}`)));
        uploads.set(id, hash);
        return fingerprint([...fields, "stream"]);
      }
      return upload.arrayBuffer().then(body => fingerprint([...fields, body]));
    }, async () => {
      const response = await liveFetch.call(globalThis, request);
      if (closed) {
        void response.body?.cancel().catch(() => {});
        throw new IOReplayError("closed", "The I/O scope ended");
      }
      if (!response.status) throw fail(new IOReplayError("invalid", "Cannot record opaque responses"));
      recorded = snapshot(response, request.method);
      return restore(recorded, url, responses, () => responseBody(id, request.signal, response.body));
    }, {
      encode: () => recorded,
      decode: data => restore(data, url, responses, () => responseBody(id, request.signal)),
    }, deliveryTurn ?? eventTurn);
  };

  active = true;
  try {
    Object.defineProperty(globalThis, "fetch", { configurable: true, writable: true, value: intercept });
    const session: Session = {
      tracksCallbacks: pending !== undefined,
      get failed() { return !closed && failure !== undefined; },
      sync,
      run,
      track,
      callback,
      dispatchFirst: () => resume(true),
      onSync(name, input, hash, receive, codec) {
        const key = hash(encode(["sync", name, input]));
        if ("replay" in mode) listeners.set(key, () => {
          const result = receive(sync(name, input, invalid, hash, codec));
          if (result instanceof Promise) void result.catch(callbackFailed);
        });
        return () => listeners.delete(key);
      },
      unsupported(name) {
        throw fail(new IOReplayError("invalid", `Unsupported I/O operation: ${name}`));
      },
      call: (name, input, live, codec) => performEffect(() => fingerprint(["call", name, input]), live, codec),
    };
    const result = await withWebSockets(() => driver(session), (name, input, live) =>
      performEffect(() => input instanceof Blob
        ? input.arrayBuffer().then(bytes => fingerprint(["websocket", name, bytes]))
        : fingerprint(["websocket", name, input]), live, undefined, deliveryTurn ?? eventTurn), outside);
    const value = result.outcome === "return" ? result.value : undefined;
    if (value instanceof Response && responses.has(value) && !value.bodyUsed && !value.body?.locked) {
      await value.clone().arrayBuffer();
    }
    if (aborts.size) await Promise.allSettled(aborts);
    if (uploads.size && !failure && started === finished) await checkUploads();
    if (failure) throw failure;
    if (started !== finished) throw new IOReplayError("pending", "The driver left I/O pending");
    if ("replay" in mode && started !== mode.replay.length) {
      throw new IOReplayError("unused", `${mode.replay.length - started} unused I/O calls`);
    }
    if (result.outcome === "throw") throw result.error;
    return result.value;
  } finally {
    closed = true;
    for (const stop of streams) stop();
    fail(new IOReplayError("closed", "The I/O scope ended"));
    active = false;
    if (original) Object.defineProperty(globalThis, "fetch", original);
    else Reflect.deleteProperty(globalThis, "fetch");
  }
}

export async function recordSession<T>(
  driver: (io: Session) => Promise<Result<T>>,
  options: IOOptions,
  deliveryTurn?: () => Promise<void>,
  outside?: <R>(action: () => R) => R,
): Promise<{ value: T; tape: IOTape }> {
  const tape: IOTape = { version: 1, calls: [] };
  const value = await scope({ record: tape.calls }, driver, options, deliveryTurn, outside);
  return { value, tape };
}

export async function replaySession<T>(
  tape: unknown,
  driver: (io: Session) => Promise<Result<T>>,
  options: IOOptions,
  deliveryTurn?: () => Promise<void>,
): Promise<T> {
  return scope({ replay: parse(tape) }, driver, options, deliveryTurn);
}
