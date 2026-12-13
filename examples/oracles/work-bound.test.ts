import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

test("a slow but equivalent mutation violates a work bound only for unclocked histories", () => {
  const dir = mkdtempSync(join(tmpdir(), "tenkei-work-"));
  const cli = fileURLToPath(new URL("../../npm/cli.js", import.meta.url));
  const oracles = new URL("../../npm/dist/npm/oracles.js", import.meta.url);
  try {
    writeFileSync(join(dir, "price.ts"), `
      export function price(items: number[]) {
        if (items.length === 0) return 0;
        let total = 0;
        for (let i = 0; i < 10; i++) total += items[i] ?? 0;
        return total;
      }
    `);
    writeFileSync(join(dir, "price.oracle.test.ts"), `
      import { price } from "./price.ts";
      import { oracleProperty, pass, differs } from ${JSON.stringify(oracles.href)};
      oracleProperty({
        id: "price.empty",
        law: { statement: "An empty order costs zero", authority: "price", limits: "ten items" },
        owns: ["price.ts"],
        histories: [[], []],
        work: { ratio: 1 },
        model: () => 0,
        driver: (items, observe) => {
          if (process.env.CLOCKED === "1") Date.now();
          observe("total", price(items));
        },
        check: (_, trace, expected) => differs("total", "price.empty", trace[0].value, expected) ?? pass,
      });
    `);
    for (const clocked of ["0", "1"]) {
      const env: NodeJS.ProcessEnv = { ...process.env, CLOCKED: clocked };
      delete env.NODE_TEST_CONTEXT;
      execFileSync(process.execPath, [cli, "oracle-gaps", "--source", "price.ts", "--seed", "42",
        "--only", "condition", "--no-store"], { cwd: dir, env });
      const report = JSON.parse(readFileSync(join(dir, "gaps/results.json"), "utf8"));
      const slow = report.results.find((entry: { replacement: string }) => entry.replacement === "false");
      assert.equal(slow.outcome, clocked === "0" ? "killed" : "survived");
      assert.deepEqual(slow.laws, clocked === "0" ? ["work bound"] : []);
      if (clocked === "0") {
        assert.deepEqual(slow.evidence.map((event: { path: string }) => event.path), ["0", "1"]);
      }
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
