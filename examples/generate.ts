import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { generateQuintTraces } from "../ts/quint.ts";

try {
  const [output, seed = "1", ...extra] = process.argv.slice(2);
  if (!output || extra.length > 0) {
    throw new Error("Usage: node examples/generate.ts <output-dir> [seed]");
  }
  const traces = await generateQuintTraces({
    spec: "specs/todo.qnt",
    invariant: "uniqueIds",
    seed,
    samples: 24,
    maxSteps: 12,
    count: 4,
  });
  await mkdir(output, { recursive: true });
  await Promise.all(traces.map((trace, index) => writeFile(join(output, `run${index}.itf.json`), trace)));
  console.log(`generated ${traces.length} ITF traces`);
} catch (error) {
  console.error(error instanceof Error ? error.message : error);
  process.exitCode = 2;
}
