import { EventEmitter } from "node:events";
import fs from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import type { IOCodec, Session } from "./io-session.ts";
import { digest } from "./node-descriptor.ts";
import { Channel, type Channels } from "./node-channel.ts";

type Outside = <T>(action: () => T) => T;
type Notification = ["change", string, string | Buffer | null] | ["error", Error] | ["close"];
type Listener = (...args: unknown[]) => void;
type Poll = ["change", unknown, unknown] | ["stop"];

function options(value: unknown) {
  if (!value || typeof value !== "object" || !("signal" in value)) return { input: value };
  const { signal, ...settings } = value as fs.WatchOptions;
  return { input: { ...settings, signal: signal && { aborted: signal.aborted, reason: signal.reason } }, signal };
}

function subscribe(signal: AbortSignal | undefined, channels: Channels, abort: () => void) {
  const listener = () => {
    try { abort(); } catch (error) { channels.reject(error); }
  };
  signal?.addEventListener("abort", listener, { once: true });
  return () => signal?.removeEventListener("abort", listener);
}

export class Watchers {
  private polls = new Map<string, { watcher: EventEmitter; stop(): void }>();
  private iterators = new Set<() => Promise<void>>();
  private io: Session;
  private channels: Channels;
  private outside: Outside;
  private stats: IOCodec<unknown>;

  constructor(io: Session, channels: Channels, outside: Outside, stats: IOCodec<unknown>) {
    this.io = io;
    this.channels = channels;
    this.outside = outside;
    this.stats = stats;
  }

  get size() { return this.iterators.size; }

  async dispose() {
    await Promise.allSettled([...this.iterators].map(close => close()));
  }

  watch(args: unknown[]) {
    const events = new Channel<Notification>(this.io, this.channels, "fs.watch");
    const listener = typeof args.at(-1) === "function" ? args.pop() as fs.WatchListener<string> : undefined;
    const { input, signal } = options(args[1]);
    let live: fs.FSWatcher | undefined;
    let closed = false;
    const watcher = Object.assign(new EventEmitter(), {
      close() {
        events.sync("close", null, () => live!.close());
        closed = true;
        unsubscribe();
      },
      ref() { events.sync("ref", null, () => { live!.ref(); }); return watcher; },
      unref() { events.sync("unref", null, () => { live!.unref(); }); return watcher; },
    });
    if (listener) watcher.on("change", listener);
    events.sync("open", [args[0], input], () => this.outside(() => {
      live = Reflect.apply(fs.watch, fs, args);
      live!.on("change", (kind, name) => events.send(["change", kind, name]));
      live!.on("error", error => events.send(["error", error]));
      live!.on("close", () => events.send(["close"]));
    }));
    const unsubscribe = subscribe(signal, this.channels, () => {
      events.sync("abort", signal?.reason, () => {});
      closed = true;
    });
    events.listen(event => {
      switch (event[0]) {
        case "change":
          if (!closed) events.emit(watcher, "change", event[1], event[2]);
          return true;
        case "error":
          unsubscribe();
          events.emit(watcher, "error", event[1]);
          return false;
        case "close":
          unsubscribe();
          events.emit(watcher, "close");
          return false;
        default: return this.io.unsupported("invalid filesystem notification");
      }
    }, () => { unsubscribe(); live?.close(); });
    return watcher;
  }

  async *changes(args: unknown[]) {
    const events = new Channel<Notification>(this.io, this.channels, "fs.promises.watch");
    const { input, signal } = options(args[1]);
    const controller = new AbortController();
    const raw = args[1];
    const settings = raw !== undefined && (!raw || typeof raw !== "object") ? raw as BufferEncoding : {
      ...raw as fs.WatchOptions,
      signal: signal ? AbortSignal.any([signal, controller.signal]) : controller.signal,
    };
    const unsubscribe = subscribe(signal, this.channels, () => events.sync("abort", signal?.reason, () => {}));
    let live: AsyncIterator<{ eventType: string; filename: string | Buffer | null }> | undefined;
    const close = async () => {
      unsubscribe();
      controller.abort();
      await live?.return?.();
    };
    this.iterators.add(close);
    let done = false;
    try {
      for (;;) {
        const item = await events.call("next", [args[0], input], () => this.outside(async () => {
          live ??= fs.promises.watch(args[0] as fs.PathLike, settings);
          const next = await live.next();
          return next.done ? null : { ...next.value };
        }));
        if (item === null) {
          done = true;
          return;
        }
        yield Object.setPrototypeOf(item, null);
      }
    } catch (error) {
      done = true;
      await close();
      throw error;
    } finally {
      unsubscribe();
      this.iterators.delete(close);
      if (!done) await events.call("return", null, () => this.outside(async () => { await live?.return?.(); }));
    }
  }

  poll(args: unknown[], remove: boolean) {
    const path = args[0] as fs.PathLike;
    const key = resolve(path instanceof URL ? fileURLToPath(path) : path.toString());
    const listener = typeof args.at(-1) === "function" ? args.pop() as Listener : undefined;
    const current = this.polls.get(key);
    if (remove) {
      const index = listener && current?.watcher.listeners("change").lastIndexOf(listener);
      this.io.sync("fs.unwatchFile", [args, index], () => {}, digest);
      if (!current) return;
      if (listener) current.watcher.removeListener("change", listener);
      else current.watcher.removeAllListeners("change");
      if (!current.watcher.listenerCount("change")) current.stop();
      return;
    }
    if (!listener) throw new TypeError("Expected watchFile listener");
    if (current) {
      this.io.sync("fs.watchFile.add", args, () => {}, digest);
      return current.watcher.on("change", listener);
    }
    const events = new Channel<Poll>(this.io, this.channels, "fs.watchFile");
    const { outside, stats } = this;
    const change = (now: fs.Stats, before: fs.Stats) => events.send(["change", stats.encode(now), stats.encode(before)]);
    let live: fs.StatWatcher | undefined;
    events.sync("open", args, () => outside(() => {
      live = Reflect.apply(fs.watchFile, fs, [...args, change]);
    }));
    const watcher = Object.assign(new EventEmitter(), {
      ref() { events.sync("ref", null, () => { live!.ref(); }); return watcher; },
      unref() { events.sync("unref", null, () => { live!.unref(); }); return watcher; },
    });
    watcher.on("change", listener);
    const cleanup = () => outside(() => fs.unwatchFile(path, change));
    this.polls.set(key, { watcher, stop: () => {
      this.polls.delete(key);
      events.sync("stop", null, () => {
        cleanup();
        events.send(["stop"]);
      });
    } });
    events.listen(event => {
      if (event[0] === "stop") {
        events.emit(watcher, "stop");
        return false;
      }
      if (event[0] !== "change") return this.io.unsupported("invalid file polling event");
      events.emit(watcher, "change", stats.decode(event[1]), stats.decode(event[2]));
      return true;
    }, () => { if (live) cleanup(); });
    return watcher;
  }
}
