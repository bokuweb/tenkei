import fs from "node:fs";

// Loads before the code under test. A test can mock fs later, so keep the
// original function and a file it needs no other fs function to reach.
const { writeSync } = fs;
const log = fs.openSync(process.env.TENKEI_REACH!, "a");
const seen = new Set<number>();

Object.defineProperty(globalThis, "__tenkeiReach", {
  value(...call: [index: number, condition?: unknown]) {
    const [first, condition] = call;
    const index = call.length > 1 && condition ? first + 1 : first;
    if (!seen.has(index)) {
      writeSync(log, index + "\n");
      seen.add(index);
    }
    return condition;
  },
});
