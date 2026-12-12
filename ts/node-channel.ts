import { hash } from "node:crypto";
import { Writable } from "node:stream";
import { IOReplayError, type Session } from "./io-session.ts";

function digest(text: string) {
  return hash("sha256", text, "base64");
}

export class Channels {
  next = 0;
  readonly pending = new Map<Promise<void>, () => void>();
  reject!: (error: unknown) => void;
  readonly failure = new Promise<never>((_, reject) => { this.reject = reject; });

  async run<T>(driver: () => T | PromiseLike<T>): Promise<T> {
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      const value = await Promise.race([Promise.resolve().then(driver), this.failure]);
      if (this.pending.size) {
        timer = setTimeout(() => this.reject(
          new IOReplayError("pending", "The driver left a child process, worker or socket open")), 5000);
        while (this.pending.size) await Promise.race([...this.pending.keys(), this.failure]);
      }
      return value;
    } finally {
      clearTimeout(timer);
      for (const stop of this.pending.values()) stop();
    }
  }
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
