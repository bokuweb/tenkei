import { hash } from "node:crypto";
import { errorMonitor, EventEmitter } from "node:events";
import { Writable } from "node:stream";
import { IOReplayError, type Session } from "./io-session.ts";
import { Channels } from "./io-channels.ts";
export { Channels };

function digest(text: string) {
  return hash("sha256", text, "base64");
}

export class Channel<Event extends [string, ...unknown[]]> {
  private readonly id: number;
  private readonly queue: Event[] = [];
  private receive?: (event: Event) => void;
  private stopped = false;
  private readonly writes = new Set<Promise<unknown>>();

  private readonly io: Session;
  private readonly group: Channels;
  private readonly name: string;

  constructor(io: Session, group: Channels, name: string) {
    this.io = io;
    this.group = group;
    this.name = name;
    this.id = group.next++;
  }

  send = (event: Event) => {
    if (this.stopped) return;
    if (this.receive) {
      const resolve = this.receive;
      this.receive = undefined;
      resolve(event);
    } else {
      this.queue.push(event);
    }
  };

  emit(target: EventEmitter, name: string | symbol, ...args: unknown[]): boolean {
    if (!this.io.tracksCallbacks || target.emit !== EventEmitter.prototype.emit) {
      return target.emit(name, ...args);
    }
    if (name === "error") this.emit(target, errorMonitor, ...args);
    const listeners = target.rawListeners(name);
    if (name === "error" && !listeners.length) {
      // Preserve Node's unhandled error without notifying error monitors twice.
      return new EventEmitter().emit(name, ...args);
    }
    for (const listener of listeners) {
      const result = Reflect.apply(listener, target, args);
      if (result !== undefined) this.io.callback(() => result);
    }
    return listeners.length > 0;
  }

  sync<T>(op: string, input: unknown, live: () => T): T {
    return this.io.sync(this.name + "." + op, [this.id, input], live, digest);
  }

  call<T>(op: string, input: unknown, live: () => Promise<T>): Promise<T> {
    const result = this.io.call(this.name + "." + op, [this.id, input], live);
    this.writes.add(result);
    result.then(() => this.writes.delete(result), error => {
      this.writes.delete(result);
      if (error instanceof IOReplayError) this.group.reject(error);
    });
    return result;
  }

  listen(dispatch: (event: Event) => boolean | Promise<boolean>, cleanup: () => void) {
    const loop = async () => {
      while (!this.stopped) {
        const event = await this.io.call(this.name + ".next", this.id, () => new Promise<Event>(resolve => {
          if (this.queue.length) resolve(this.queue.shift()!);
          else this.receive = resolve;
        }));
        if (this.stopped) break;
        if (event[0] === "close" && this.writes.size) await Promise.allSettled(this.writes);
        const more = dispatch(event);
        if (!(typeof more === "boolean" ? more : await more)) break;
      }
    };
    const done = loop();
    const stop = () => {
      this.stopped = true;
      cleanup();
    };
    this.group.pending.set(done, stop);
    done.then(() => {
      this.stopped = true;
      this.group.pending.delete(done);
    }, error => {
      this.group.reject(error);
    });
  }
}

export function channelInput<E extends [string, ...unknown[]]>(events: Channel<E>, channels: Channels,
  stream: () => Writable) {
  const input = new Writable({
    write(bytes, _encoding, done) {
      events.call<void>("write", bytes, () => new Promise((resolve, reject) =>
        stream().write(bytes, error => error ? reject(error) : resolve()))).then(() => done(), done);
    },
    final(done) {
      events.call<void>("end", null, () => new Promise(resolve => stream().end(resolve))).then(() => done(), done);
    },
  });
  input.on("error", error => {
    if (error instanceof IOReplayError || input.listenerCount("error") === 1) channels.reject(error);
  });
  return input;
}
