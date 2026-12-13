import { readFile } from "node:fs/promises";
import { parseArgs } from "node:util";
import { pathToFileURL } from "node:url";
import { checkConformance, loadTenkei, type Driver, type Step } from "./node.ts";
import { generateQuintActionTraces, type QuintActionSource, generateQuintTraces, verifyQuint, type QuintHistorySource, type QuintVerification } from "../ts/quint.ts";

type Source = { traces: string[] } | { violation: QuintVerification } | QuintHistorySource | QuintActionSource;

export async function quintConformance(options: {
  law: string;
  source: Source;
  reference?: string[];
  unitPaths?: string[];
  createDriver: () => Driver | Promise<Driver>;
}) {
  const wasm = await loadTenkei();
  const parse = (text: string): Step[] => JSON.parse(wasm.parseTrace(text));
  const reference = options.reference?.map(parse);
  const { source, law, createDriver } = options;
  let histories: Step[][];
  if ("violation" in source) {
    const report = source.violation;
    if (report.status !== "violated" || !report.counterexample) throw Error("Missing Quint counterexample");
    histories = [JSON.parse(wasm.parseCounterexampleTrace(JSON.stringify(report.counterexample), JSON.stringify(options.unitPaths ?? [])))];
  } else {
    const traces = "traces" in source ? source.traces
      : "actions" in source ? await generateQuintActionTraces(wasm, source)
      : await generateQuintTraces(source);
    if ("count" in source && traces.length !== source.count) throw Error("Incomplete Quint simulation");
    histories = traces.map(parse);
  }
  return checkConformance(wasm, { law, histories, reference, createDriver });
}

export async function conform(args: string[]) {
  const { values, positionals } = parseArgs({ args, allowPositionals: true, options: {
    trace: { type: "string", multiple: true }, reference: { type: "string", multiple: true },
    counterexample: { type: "string" }, "unit-path": { type: "string", multiple: true },
    action: { type: "string", multiple: true }, limit: { type: "string" },
    spec: { type: "string" }, test: { type: "string" }, invariant: { type: "string" },
    step: { type: "string" }, init: { type: "string" }, main: { type: "string" },
    seed: { type: "string" }, samples: { type: "string" }, "max-steps": { type: "string" },
  } });
  const [law, driver] = positionals;
  if (positionals.length !== 2 || !law.trim() || !driver ||
      [values.trace, values.counterexample, values.spec].filter(Boolean).length !== 1) {
    throw Error("Expected conform <law> <driver> with --trace, --counterexample or --spec");
  }
  if (values.limit && !values.action) throw Error("--limit requires --action");
  if (values.action && (!values.main || !values["max-steps"] || values.test || values.step || values.samples || values.invariant)) {
    throw Error("Use --action with --spec, --main and --max-steps, without simulation options");
  }
  if (!values.spec && (values.test || values.invariant || values.init || values.main || values.step ||
      values.seed || values.samples || values["max-steps"])) throw Error("Quint options require --spec");
  if (values.test && (values.step || values.init || values["max-steps"] || values.invariant || values.samples)) {
    throw Error("Use --test for a named scenario or simulation options for generated histories");
  }
  if (values["unit-path"] && (!(values.counterexample || values.invariant) || values["unit-path"].some(p => !p.startsWith("/")))) {
    throw Error("Unit paths require a counterexample or invariant and JSON Pointers");
  }

  const read = (path: string) => readFile(path, "utf8");
  const reference = await Promise.all((values.reference ?? []).map(read));
  let source: Source;
  let model: QuintVerification | undefined;
  let scope: object;
  if (values.trace) {
    source = { traces: await Promise.all(values.trace.map(read)) };
    scope = { traces: values.trace };
  } else if (values.counterexample) {
    model = JSON.parse(await read(values.counterexample)) as QuintVerification;
    source = { violation: model };
    scope = { counterexample: values.counterexample };
  } else {
    const spec = values.spec!;
    const main = values.main;
    const seed = values.seed ?? "42";
    const timeoutMs = 120000;
    if (values.action) {
      source = { spec, main: values.main!, actions: values.action, init: values.init, seed, timeoutMs,
        maxSteps: Number(values["max-steps"]), limit: Number(values.limit ?? 256) };
      scope = source;
    } else if (values.test) {
      source = { spec, main, seed, timeoutMs, test: values.test };
      scope = source;
    } else {
      const maxSteps = Number(values["max-steps"] ?? 10);
      const samples = Number(values.samples ?? 10);
      const step = values.step ?? "step";
      const init = values.init ?? "init";
      if (![samples, maxSteps].every(n => Number.isSafeInteger(n) && n > 0)) throw Error("Expected positive simulation bounds");
      const bounds = { spec, main, init, step, maxSteps, timeoutMs };
      if (values.invariant) {
        const tenkei = process.env.TENKEI_NATIVE;
        if (!tenkei) throw Error("Set TENKEI_NATIVE to the native Tenkei CLI");
        model = await verifyQuint({ ...bounds, invariant: values.invariant, tenkei });
      }
      const simulation = { ...bounds, seed, samples, count: samples };
      source = model?.status === "violated" ? { violation: model } : simulation;
      scope = { ...(model?.status === "violated" ? bounds : simulation), invariant: values.invariant };
    }
  }

  const report = await quintConformance({
    law, source, reference, unitPaths: values["unit-path"],
    async createDriver() {
      const module = await import(pathToFileURL(driver).href);
      const drive = module.createDriver ? await module.createDriver() : module.default;
      if (typeof drive !== "function") throw Error("Expected a default driver or createDriver()");
      return drive;
    },
  });
  const failed = model?.status === "violated" || report.divergences.length || report.states.missing.length || report.transitions.missing.length;
  if (failed) process.exitCode = 1;
  console.log(JSON.stringify({ status: failed ? "failed" : "passed", model: model?.status ?? "not_run",
    scope, reference: values.reference ?? [], ...report }, null, 2));
}
