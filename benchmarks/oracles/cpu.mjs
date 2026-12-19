import { Session } from "node:inspector/promises";
import { writeFileSync } from "node:fs";

export async function profile(file, size, record) {
  const session = new Session();
  session.connect();
  await session.post("Profiler.enable");
  await session.post("Profiler.setSamplingInterval", { interval: process.env.REQUEST_RUNS === "1" ? 50 : 250 });
  await session.post("Profiler.start");
  const clone = globalThis.structuredClone;
  record.historyClones = 0;
  globalThis.structuredClone = function countedClone(value, options) {
    if (Array.isArray(value) && value.length === size) record.historyClones++;
    return clone(value, options);
  };
  return async () => {
    globalThis.structuredClone = clone;
    const { profile } = await session.post("Profiler.stop");
    session.disconnect();
    writeFileSync(file, JSON.stringify(profile));
  };
}
