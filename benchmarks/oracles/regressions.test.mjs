import { test } from "vitest";
import { cases, generated, observe, subjects } from "./subjects.mjs";

const api = process.env.ENGINE === "tenkei"
  ? await import("../../npm/dist/npm/oracles.js")
  : await import("@tanstack/oracles");
const register = (name, body, timeout) => test(name, body, timeout);
for (const [version, subject] of Object.entries(subjects)) {
  for (const [name, example] of Object.entries({ ...cases, ...generated })) {
    const id = version + "." + name;
    let observation;
    api.oracleProperty({
      id, timeout: 5_000, histories: [name],
      law: { statement: name, authority: "subjects.mjs", limits: "One UTC regression input" },
      model: () => example.expected,
      driver: (_, publish) => { publish("value", observation ??= observe(example, subject)); },
      check: (_, trace, expected) =>
        api.differs("value", id, trace[0].value, expected, "REGRESSION_" + id) ?? api.pass,
    }, register);
  }
}
