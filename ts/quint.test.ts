import assert from "node:assert/strict";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";
import { pathToFileURL } from "node:url";
import { createCampaign } from "./campaign.ts";
import { createQuintModel } from "./quint.ts";

const directory = resolve(process.env.CARGO_TARGET_DIR ?? "target", "tenkei-wasm");
const wasm = await import(pathToFileURL(resolve(directory, "tenkei.js")).href);
await wasm.default({ module_or_path: await readFile(resolve(directory, "tenkei_bg.wasm")) });

test("replays a Quint file with a sibling import and uses the candidate's answer", async () => {
  const fixture = await mkdtemp(join(tmpdir(), "tenkei-spec-"));
  try {
    await writeFile(join(fixture, "arithmetic.qnt"), `
module arithmetic {
  pure val initial = 10
  pure def increment(value: int): int = value + 1
}
`);
    const spec = join(fixture, "count.qnt");
    await writeFile(spec, `
module counter {
  import arithmetic.* from "./arithmetic"
  var command: str
  var observation: int
  action init = all { command' = "init", observation' = initial }
  action add = all { command' = "add", observation' = increment(observation) }
}
`);
    const model = createQuintModel(wasm, {
      spec, module: "counter",
      actions: (commands) => commands.length === 2 ? ["init", "add"] : null,
    });
    assert.deepEqual(await model(["init", "add"]), [
      { step: 0, name: "step.0", expected: 10 },
      { step: 1, name: "step.1", expected: 11 },
    ]);
    assert.equal(await model(["init"]), null);
    let driverStarted = false;
    const campaign = createCampaign(wasm, model, () => {
      driverStarted = true;
      throw new Error("Unexpected setup");
    });
    assert.deepEqual(await campaign.evaluate("counter.add", { id: "command mismatch", commands: ["init", "remove"] }), {
      ok: false, error: { kind: "model", detail: { message: "Quint replay returned different commands" } },
    });
    const failingModel = createQuintModel(wasm, {
      spec, module: "counter", actions: () => ["init.expect(false)"],
    });
    const failure = await createCampaign(wasm, failingModel, () => {
      driverStarted = true;
      throw new Error("Unexpected setup");
    }).evaluate("counter.add", { id: "Quint failure", commands: ["init"] });
    assert.ok(!failure.ok && failure.error.kind === "model");
    assert.match(failure.error.detail.message, /QNT508/);
    assert.equal(driverStarted, false);
  } finally {
    await rm(fixture, { recursive: true, force: true });
  }
});
