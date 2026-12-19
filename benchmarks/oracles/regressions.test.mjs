import { writeFileSync } from "node:fs";
import { test, beforeAll, afterAll } from "vitest";

const importing = performance.now();
const entries = {
  tanstack: () => import("@tanstack/oracles"),
  tenkei: () => import("../../npm/dist/npm/oracles.js"),
  core: () => import("../../npm/dist/npm/oracle-core.js"),
};
const api = await entries[process.env.ENGINE]();
const importMs = performance.now() - importing;
const { cases, generated, observe, subjects } = await import("./subjects.mjs");
const observations = {};
let drivers = 0;
const checks = {};
let start;
beforeAll(() => { start = performance.now(); });
afterAll(() => {
  const suiteMs = performance.now() - start;
  writeFileSync(".generated/work.json", JSON.stringify({ importMs, suiteMs, drivers, checks, observations }, (_, v) => Number.isNaN(v) ? "NaN" : v));
});
const register = (name, body, timeout) => test(name, body, timeout);
for (const [version, original] of Object.entries(subjects)) {
  const subject = process.env.FIXED_ONLY === "1" ? subjects.fixed : original;
  for (const [name, example] of Object.entries({ ...cases, ...generated })) {
    const id = version + "." + name;

    api.oracleProperty({
      id, timeout: 5_000, histories: [name],
      law: { statement: name, authority: "subjects.mjs", limits: "One UTC regression input" },
      model: () => example.expected,
      driver: async (_, publish) => {
        drivers++;
        if (!Object.hasOwn(observations, id)) observations[id] = await observe(example, subject);
        publish("value", observations[id]);
      },
      check: (_, trace, expected) => {
        checks[id] = (checks[id] ?? 0) + 1;
        return api.differs("value", id, trace[0].value, expected, "REGRESSION_" + id) ?? api.pass;
      },
    }, register);
  }
}
