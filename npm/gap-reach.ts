import { AsyncLocalStorage } from "node:async_hooks";
import fs from "node:fs";
import { inspect } from "node:util";

/** One line of the log: the law that was running, or "" outside every law, and what it reached. */
export type ReachedBy = [law: string, reached: Reached];
/** A number is a region of `instrumentOracleReach`, or -1 at the end of the module. */
export type Reached = number | ["condition", index: number, value: boolean] |
  /** Another operator gives a different result for operands that the run saw. */
  ["differs", index: number, operator: string] | ["operands", index: number, text: string];

// Loads before the code under test. A test can mock fs later, so keep the
// original function and a file it needs no other fs function to reach.
const { writeSync } = fs;
const log = fs.openSync(process.env.TENKEI_REACH!, "a");
const values: Record<string, (a: any, b: any) => boolean> = {
  "===": (a, b) => a === b, "!==": (a, b) => a !== b,
  "<": (a, b) => a < b, "<=": (a, b) => a <= b, ">": (a, b) => a > b, ">=": (a, b) => a >= b,
};
/** Comparing an object again could run its code a second time. */
const primitive = (value: unknown) => value === null || !["object", "function"].includes(typeof value);
const text = (value: unknown) => primitive(value) ? inspect(value, { maxStringLength: 40 }) : Array.isArray(value) ? "an array" : "a" + (typeof value === "object" ? "n object" : " function");

type Comparison = { same: string[]; calls: number };
class Law {
  id: string;
  seen = new Set<string>();
  regions = new Set<number>();
  comparisons = new Map<number, Comparison>();
  conditions = [new Set<number>(), new Set<number>()];
  constructor(id: string) {
    this.id = id;
  }
  write(entry: Reached) {
    const line = JSON.stringify([this.id, entry] satisfies ReachedBy) + "\n";
    if (this.seen.has(line)) return;
    this.seen.add(line);
    writeSync(log, line);
  }
}
const laws = new Map<string, Law>();
const lawOf = (id: string) => laws.get(id) ?? laws.set(id, new Law(id)).get(id)!;
const outside = lawOf("");
const running = new AsyncLocalStorage<Law>();
/** Every law shares what the module computes while it loads, even if one of them imports it. */
let loaded = false;
const current = () => loaded ? running.getStore() ?? outside : outside;

const define = (name: string, value: unknown) => Object.defineProperty(globalThis, name, { value });
/** `campaign` in laws.ts runs here. */
define("__tenkeiLaw", <T>(id: string, run: () => T) => running.run(lawOf(id), run));
define("__tenkeiReach", (index: number) => {
  const law = current();
  if (index === -1) loaded = true;
  if (law.regions.has(index)) return;
  law.regions.add(index);
  law.write(index);
});
define("__tenkeiCondition", (index: number, value: unknown) => {
  const law = current();
  const seen = law.conditions[value ? 1 : 0];
  if (!seen.has(index)) law.write(["condition", index, !!value]);
  seen.add(index);
  return value;
});
define("__tenkeiCompare", (index: number, operator: string, a: unknown, b: unknown) => {
  const result = values[operator](a, b);
  const law = current();
  let state = law.comparisons.get(index);
  if (!state) law.comparisons.set(index, state = { same: Object.keys(values).filter(other => other !== operator), calls: 0 });
  if (state.same.length) {
    const known = primitive(a) && primitive(b);
    state.same = state.same.filter(other => {
      if (known && values[other](a, b) === result) return true;
      law.write(["differs", index, other]);
      return false;
    });
  }
  if (state.calls++ < 20) law.write(["operands", index, text(a) + " and " + text(b)]);
  return result;
});
