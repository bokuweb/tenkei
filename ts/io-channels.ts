import { IOReplayError } from "./io-error.ts";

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
          new IOReplayError("pending", "The driver left a child process, worker, socket or watcher open")), 5000);
        while (this.pending.size) await Promise.race([...this.pending.keys(), this.failure]);
      }
      return value;
    } finally {
      clearTimeout(timer);
      for (const stop of this.pending.values()) stop();
    }
  }
}
