import { createQueueSchedule } from "./queue.ts";

type Bindings = Parameters<typeof createQueueSchedule>[0];
type Schedule = ReturnType<typeof createQueueSchedule>;

export type FetchFixture = {
  request: {
    url: string | URL;
    method?: string;
    /** UTF-8 request bytes. Omit when the request must have no body. */
    body?: string;
    /** All visible Request headers, if supplied. */
    headers?: HeadersInit;
  };
  response: ({ body?: string } & ResponseInit) | { error: unknown };
  /** Requests for the same method and URL share a queue. Defaults to the URL origin. */
  queue?: string;
};

export type OracleFetchReplay = Pick<Schedule, "waitOne" | "waitIdle" | "released"> & {
  /** Fail if an expected request has not matched a fixture. */
  assertConsumed(): void;
};

export class FetchFixtureError extends Error {
  override name = "FetchFixtureError";

  readonly kind: "unmatched" | "exhausted" | "unused" | "closed";

  constructor(kind: FetchFixtureError["kind"], message: string) {
    super(message);
    this.kind = kind;
  }
}

type Outcome = { response: Response } | { error: unknown };
type Signature = { key: string; label: string; origin: string };
type Fixture = { body: Uint8Array | null; headers?: string; outcome: Outcome };
type Route = { label: string; queue: string; remaining: Fixture[]; ready: Promise<void> };

let inUse = false;

function signature(request: Request): Signature {
  const url = new URL(request.url);
  // A URL fragment is not part of the request sent by fetch.
  url.hash = "";
  return {
    key: JSON.stringify([request.method, url.href]),
    label: `${request.method} ${url.href}`,
    origin: url.origin,
  };
}

function headerSignature(headers: Headers): string {
  const entries: [string, string][] = [];
  headers.forEach((value, name) => { entries.push([name, value]); });
  return JSON.stringify(entries);
}

function prepare(fixtures: readonly FetchFixture[]): Map<string, Route> {
  const routes = new Map<string, Route>();
  const encoder = new TextEncoder();
  for (const fixture of fixtures) {
    const options = fixture.request;
    const request = new Request(options.url, options);
    const { key, label, origin } = signature(request);
    const queue = fixture.queue ?? origin;
    let route = routes.get(key);
    if (!route) {
      route = { label, queue, remaining: [], ready: Promise.resolve() };
      routes.set(key, route);
    } else if (route.queue !== queue) {
      throw new Error(`Fetch fixtures for ${label} must use the same queue`);
    }
    const response = fixture.response;
    route.remaining.push({
      body: options.body === undefined ? null : encoder.encode(options.body),
      headers: options.headers === undefined ? undefined : headerSignature(request.headers),
      outcome: "error" in response ? { error: response.error } : { response: new Response(response.body, response) },
    });
  }
  return routes;
}

async function bodyMatch(
  candidates: Fixture[],
  body: ReadableStream<Uint8Array> | null,
  signal: AbortSignal,
): Promise<Fixture | undefined> {
  if (!body) return candidates.find((candidate) => candidate.body === null);
  let possible = candidates.flatMap((candidate) => candidate.body ? [{ candidate, bytes: candidate.body }] : []);
  if (possible.length === 0) {
    void body.cancel().catch(() => {});
    return undefined;
  }

  const reader = body.getReader();
  const cancel = () => { void reader.cancel().catch(() => {}); };
  signal.addEventListener("abort", cancel, { once: true });
  let offset = 0;
  try {
    while (possible.length > 0) {
      signal.throwIfAborted();
      const chunk = await reader.read();
      signal.throwIfAborted();
      if (chunk.done) return possible.find(({ bytes }) => bytes.length === offset)?.candidate;
      const value = chunk.value;
      possible = possible.filter(({ bytes }) =>
        offset + value.length <= bytes.length && value.every((byte, index) => bytes[offset + index] === byte),
      );
      offset += value.length;
    }
    cancel();
    return undefined;
  } finally {
    signal.removeEventListener("abort", cancel);
    reader.releaseLock();
  }
}

async function match(
  route: Route,
  request: Request,
  label: string,
  signal: AbortSignal,
): Promise<Outcome> {
  signal.throwIfAborted();
  if (route.remaining.length === 0) {
    void request.body?.cancel().catch(() => {});
    throw new FetchFixtureError("exhausted", `Fetch fixtures exhausted for ${label}`);
  }
  const headers = headerSignature(request.headers);
  const matching = route.remaining.filter((candidate) => candidate.headers === undefined || candidate.headers === headers);
  const fixture = await bodyMatch(matching, request.body, signal);
  signal.throwIfAborted();
  if (!fixture) throw new FetchFixtureError("unmatched", `No fetch fixture matches the body and headers for ${label}`);
  route.remaining.splice(route.remaining.indexOf(fixture), 1);
  return fixture.outcome;
}

/** Replay explicitly supplied fetch fixtures inside one exclusive host scope. */
export async function withOracleFetch<T>(
  bindings: Bindings,
  { choices = [], fixtures }: { choices?: readonly number[]; fixtures: readonly FetchFixture[] },
  body: (replay: OracleFetchReplay) => T | PromiseLike<T>,
): Promise<T> {
  if (inUse) throw new Error("An ambient oracle fetch scope is already active");
  inUse = true;
  try {
    const routes = prepare(fixtures);
    const schedule = createQueueSchedule(bindings, choices);
    const stop = new AbortController();
    const intercept: typeof globalThis.fetch = async (input, init) => {
      stop.signal.throwIfAborted();
      const request = new Request(input, init);
      const signal = AbortSignal.any([request.signal, stop.signal]);
      if (signal.aborted) {
        void request.body?.cancel(signal.reason).catch(() => {});
        signal.throwIfAborted();
      }
      const { key, label } = signature(request);
      const route = routes.get(key);
      if (!route) {
        void request.body?.cancel().catch(() => {});
        throw new FetchFixtureError("unmatched", `No fetch fixture for ${label}`);
      }

      let rejectAbort!: (reason: unknown) => void;
      const aborted = new Promise<never>((_resolve, reject) => { rejectAbort = reject; });
      const prepared = Promise.race([route.ready.then(() => match(route, request, label, signal)), aborted]);
      // Serialize matching within each route so streaming uploads cannot reorder fixture consumption.
      route.ready = prepared.then(() => {}, () => {});
      const held = schedule.schedule(prepared, label, route.queue);
      const abort = () => {
        // If the matcher hasn't opened the stream yet, cancel the producer here.
        // An active match owns the reader and listens for the same signal.
        void request.body?.cancel(signal.reason).catch(() => {});
        rejectAbort(signal.reason);
        held.cancel();
      };
      signal.addEventListener("abort", abort, { once: true });
      try {
        const outcome = await Promise.race([prepared.then(() => held.promise), aborted]);
        signal.throwIfAborted();
        if ("error" in outcome) throw outcome.error;
        return outcome.response;
      } catch (error) {
        held.cancel();
        throw error;
      } finally {
        signal.removeEventListener("abort", abort);
      }
    };

    const original = Object.getOwnPropertyDescriptor(globalThis, "fetch");
    Object.defineProperty(globalThis, "fetch", original && "value" in original
      ? { ...original, value: intercept }
      : { configurable: original?.configurable ?? true, enumerable: original?.enumerable ?? true, writable: true, value: intercept });
    try {
      return await body({
        waitOne: schedule.waitOne,
        waitIdle: schedule.waitIdle,
        released: schedule.released,
        assertConsumed() {
          const unused = [...routes.values()].flatMap(({ label, remaining }) =>
            remaining.length === 0 ? [] : [`${label} (${remaining.length})`],
          );
          if (unused.length > 0) {
            throw new FetchFixtureError("unused", `Unused fetch fixtures: ${unused.join(", ")}`);
          }
        },
      });
    } finally {
      stop.abort(new FetchFixtureError("closed", "The ambient oracle fetch scope has ended"));
      if (original) Object.defineProperty(globalThis, "fetch", original);
      else Reflect.deleteProperty(globalThis, "fetch");
    }
  } finally {
    inUse = false;
  }
}
