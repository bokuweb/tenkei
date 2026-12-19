import { appendFileSync } from "node:fs";
import fc from "fast-check";
import { cases, observe, subjects } from "./subjects.mjs";

const { ENGINE, PROJECT_PREFIX, VERSION, DRIVER_LOG } = process.env;
const local = ENGINE === "tenkei";
const api = local ? await import("../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");
api.configureOracles({ envPrefix: PROJECT_PREFIX });
for (const [name, example] of Object.entries(cases)) {
  const history = fc.constant(name);
  api.oracleProperty({
    id: "regression." + name,
    law: { statement: name, authority: "subjects.mjs", limits: "One UTC regression input" },
    histories: {
      arbitrary: local ? api.fastCheckCampaign(params => fc.sample(history, params)) : history,
      runs: 1, fixedSeeds: [],
    },
    model: () => example.expected,
    driver: async (input, publish) => {
      const value = await observe(example, subjects[VERSION]);
      appendFileSync(DRIVER_LOG, JSON.stringify({ input, value }, (_, v) => Number.isNaN(v) ? "NaN" : v) + "\n");
      publish("value", value);
    },
    check: (_, trace, expected) => api.differs("value", name, trace[0].value, expected) ?? api.pass,
  });
}
