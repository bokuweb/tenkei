import { recordIO, replayIO } from "/ts/io.ts";

const options = { timers: "realm", settleTimeoutMs: 3000 };

export async function scheduledAudits(realm, phase) {
  const originals = [AbortController, AbortSignal.timeout, AbortSignal.any, globalThis.requestAnimationFrame,
    globalThis.cancelAnimationFrame, globalThis.requestIdleCallback, globalThis.cancelIdleCallback];
  const events = [];
  const post = async body => {
    const response = await fetch("/timer-audit", { method: "POST", body });
    events.push(response.status);
  };
  const signal = callback => {
    const controller = new AbortController();
    const timeout = AbortSignal.timeout(30);
    const combined = AbortSignal.any([controller.signal, timeout]);
    const listener = {
      async handleEvent(event) {
        if (this !== listener || event.target !== combined || combined.reason.name !== "TimeoutError") {
          throw Error("Lost abort context");
        }
        await Promise.resolve();
        return callback();
      },
    };
    combined.addEventListener("abort", listener, { once: true });
    combined.addEventListener("abort", listener);
  };
  const handler = callback => {
    const timeout = AbortSignal.timeout(20);
    timeout.onabort = function (event) {
      if (this !== timeout || event.target !== timeout) throw Error("Lost handler context");
      return callback();
    };
  };
  const hostTimer = globalThis.setTimeout.bind(globalThis);
  const manual = callback => {
    const controller = new AbortController();
    const combined = AbortSignal.any([controller.signal]);
    combined.onabort = async function () {
      if (this !== combined || this.reason !== "rollback") throw Error("Lost manual abort");
      await new Promise(resolve => hostTimer(resolve, 30));
      return callback();
    };
    controller.abort("rollback");
  };
  const frame = callback => {
    const skip = requestAnimationFrame(() => events.push("cancelled frame"));
    cancelAnimationFrame(skip);
    requestAnimationFrame(timestamp => {
      if (!Number.isFinite(timestamp)) throw Error("Missing frame timestamp");
      requestAnimationFrame(callback);
    });
  };
  const idle = callback => {
    const skip = requestIdleCallback(() => events.push("cancelled idle"));
    cancelIdleCallback(skip);
    requestIdleCallback(deadline => {
      if (typeof deadline.timeRemaining() !== "number") throw Error("Missing idle deadline");
      return callback();
    }, { timeout: 100 });
  };
  const schedules = { signal, handler, manual, frame };
  if (realm === "page") schedules.idle = idle;
  for (const [name, schedule] of Object.entries(schedules)) {
    const driver = (suffix = "") => () => schedule(() => post(realm + "-" + name + suffix));
    phase("record " + name);
    const { tape } = await recordIO(driver(), options);
    if (tape.calls.length !== 1) throw Error(realm + " " + name + " captured " + tape.calls.length + " calls");
    phase("replay " + name);
    await replayIO(tape, driver(), options);
    phase("drift " + name);
    try {
      await replayIO(tape, driver("-changed"), options);
      throw Error("Missed " + name + " drift");
    } catch (error) {
      if (error.kind !== "drift") throw error;
      events.push(error.kind);
    }
  }
  try {
    await recordIO(() => handler(async () => {
      await Promise.resolve();
      throw Error("abort failed");
    }), options);
    throw Error("Missed handler failure");
  } catch (error) {
    if (error.message !== "abort failed") throw error;
  }
  const guard = () => {
    const long = AbortSignal.timeout(30000);
    const dropped = () => events.push("removed");
    new AbortController().signal.onabort = dropped;
    long.onabort = dropped;
    long.onabort = null;
    long.addEventListener("abort", dropped, true);
    long.removeEventListener("abort", dropped, { capture: true });
    const removal = new AbortController();
    removal.signal.addEventListener("abort", event => event.stopImmediatePropagation());
    long.addEventListener("abort", dropped, { signal: removal.signal });
    removal.abort();
    return fetch("data:text/plain,ready", { signal: long }).then(response => response.text());
  };
  phase("record removed abort listener");
  const guarded = await recordIO(guard, options);
  phase("replay removed abort listener");
  if (await replayIO(guarded.tape, guard, options) !== "ready") throw Error("Guard changed");
  try {
    await recordIO(() => {
      AbortSignal.timeout(120).onabort = () => post("late");
    }, { ...options, settleTimeoutMs: 20 });
    throw Error("Missed deadline");
  } catch (error) {
    if (error.kind !== "pending") throw error;
    events.push(error.kind);
  }
  await new Promise(resolve => setTimeout(resolve, 170));
  const restored = [AbortController, AbortSignal.timeout, AbortSignal.any, globalThis.requestAnimationFrame,
    globalThis.cancelAnimationFrame, globalThis.requestIdleCallback, globalThis.cancelIdleCallback];
  if (originals.some((fn, index) => fn !== restored[index])) throw Error("Globals changed");
  return events;
}
