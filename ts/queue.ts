type QueueBindings = {
  QueueSchedule: new (choices: number[]) => {
    schedule(queue: string, label: string, value: unknown): {
      readonly promise: Promise<unknown>;
      cancel(): boolean;
    };
    pendingCount(): number;
    releaseOne(): boolean;
    released(): string[];
  };
};

export type Scheduled<T> = {
  readonly promise: Promise<T>;
  cancel(): boolean;
};
export type QueueReport = {
  released: number;
  stop: "idle" | "turn_limit";
};

function hostTurn(): Promise<void> {
  return new Promise((resolve, reject) => {
    const { port1, port2 } = new MessageChannel();
    const close = () => {
      port1.close();
      port2.close();
    };
    try {
      port1.onmessage = () => {
        close();
        resolve();
      };
      port1.onmessageerror = () => {
        close();
        reject(new Error("The queue could not wait for a host turn"));
      };
      port2.postMessage(null);
    } catch (error) {
      close();
      reject(error);
    }
  });
}

/** Gate explicitly scheduled promises with the same queue choices as native Rust. */
export function createQueueSchedule(bindings: QueueBindings, choices: readonly number[]) {
  const core = new bindings.QueueSchedule([...choices]);
  let driving = false;

  async function drive(mode: "one" | "idle", turnLimit: number): Promise<QueueReport> {
    if (!Number.isSafeInteger(turnLimit) || turnLimit < 0) {
      throw new Error("Queue turn limit must be a nonnegative safe integer");
    }
    if (driving) throw new Error("A queue wait is already in progress");
    driving = true;
    try {
      if (mode === "idle") await hostTurn();
      let released = 0;
      while (released < turnLimit && core.releaseOne()) {
        released += 1;
        await hostTurn();
      }
      return { released, stop: core.pendingCount() === 0 ? "idle" : "turn_limit" };
    } finally {
      driving = false;
    }
  }

  return {
    schedule<T>(
      value: T | PromiseLike<T>,
      label = `task ${core.pendingCount()}`,
      queue = label.split(" ", 1)[0],
    ): Scheduled<Awaited<T>> {
      const scheduled = core.schedule(queue, label, value);
      const promise = scheduled.promise as Promise<Awaited<T>>;
      // Callers may drain the gates before awaiting the released responses.
      void promise.catch(() => {});
      return { promise, cancel: () => scheduled.cancel() };
    },
    async waitOne(): Promise<boolean> {
      return (await drive("one", 1)).released !== 0;
    },
    waitIdle(turnLimit = 1000): Promise<QueueReport> {
      return drive("idle", turnLimit);
    },
    released(): string[] {
      return core.released();
    },
  };
}
