import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, readdirSync, realpathSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const installed = resolve("node_modules/tenkei/skills");
const link = join(installed, "tenkei-setup/scripts/link.mjs");
const run = (...args) => execFileSync(process.execPath, args, { encoding: "utf8" });
const skills = readdirSync(join(root, "skills")).filter(name => name === "tenkei" || name.startsWith("tenkei-"));
assert.ok(skills.includes("tenkei"));
for (const folder of [".agents", ".claude"]) {
  run(link, folder);
  assert.equal(run(link, folder), "");
  const entry = join(folder, "skills/tenkei");
  const routes = readFileSync(join(entry, "SKILL.md"), "utf8").matchAll(/\]\(\.\.\/(tenkei-[a-z-]+)\/SKILL\.md\)/g);
  assert.deepEqual(new Set(Array.from(routes, match => match[1])), new Set(skills.filter(name => name !== "tenkei")));
  for (const name of skills) {
    const dir = join(folder, "skills", name);
    assert.equal(realpathSync(dir), realpathSync(join(installed, name)));
    assert.equal(realpathSync(join(root, dir)), realpathSync(join(root, "skills", name)));
    for (const file of ["SKILL.md", "agents/openai.yaml"]) {
      assert.deepEqual(readFileSync(join(dir, file)), readFileSync(join(root, "skills", name, file)));
    }
  }
}
const conflict = "existing/.agents/skills/tenkei-setup";
mkdirSync(conflict, { recursive: true });
writeFileSync(join(conflict, "SKILL.md"), "local");
const refusal = spawnSync(process.execPath, [link, ".agents"], { cwd: "existing", encoding: "utf8" });
assert.equal(refusal.status, 1);
assert.match(refusal.stderr, /Preserving existing skill/);
assert.deepEqual(readdirSync("existing/.agents/skills"), ["tenkei-setup"]);
assert.equal(readFileSync(join(conflict, "SKILL.md"), "utf8"), "local");

console.log(run(".agents/skills/tenkei-explore/scripts/stock.mjs").trim());
const model = readFileSync(".agents/skills/tenkei-quint/SKILL.md", "utf8").split("```quint\n")[1].split("```")[0];
writeFileSync("stock.qnt", model, { flag: "wx" });
execFileSync("quint", ["test", "stock.qnt", "--match=^reserveTest$", "--seed=1", "--out-itf=stock.itf.json"]);
const law = readFileSync(".agents/skills/tenkei-design/references/properties.md", "utf8").split("```js\n")[1].split("```")[0];
const inventory = `export class Inventory {
  #remaining;
  #orders = new Set();
  constructor(capacity) { this.#remaining = capacity; }
  apply({ op, id }) {
    const reply = status => ({ status, remaining: this.#remaining });
    if (op === "release") {
      if (!this.#orders.delete(id)) return reply("missing");
      this.#remaining++;
      return reply("released");
    }
    if (this.#orders.has(id)) return reply("replayed");
    if (this.#remaining === 0) return reply("sold-out");
    this.#orders.add(id);
    this.#remaining--;
    return reply("accepted");
  }
}
`;
function property(source, test = law) {
  mkdirSync("property", { recursive: true });
  writeFileSync("property/package.json", '{"type":"module"}');
  writeFileSync("property/inventory.js", source);
  writeFileSync("property/inventory.oracle.test.js", test);
  return spawnSync(process.execPath, ["--test", "property/inventory.oracle.test.js"], { encoding: "utf8" });
}
function broken(text, from, to) {
  assert.equal(text.split(from).length, 2, from);
  return text.replace(from, () => to);
}
const passing = property(inventory);
assert.equal(passing.status, 0, passing.stdout + passing.stderr);
for (const [from, to] of [
  ['return reply("replayed")', '{ this.#remaining--; return reply("replayed"); }'],
  ["this.#remaining === 0", "this.#remaining < 0"],
  ["this.#remaining++;", ""],
  ['return reply("sold-out")', '{ this.#orders.add(id); return reply("sold-out"); }'],
]) {
  const result = property(broken(inventory, from, to));
  assert.equal(result.status, 1);
  assert.match(result.stdout, /OracleViolation: inventory\.commands/);
}
const apart = property(inventory, broken(law, "shared ? near : wide, id", "wide, id"));
assert.equal(apart.status, 1);
assert.match(apart.stdout, /inventory\.commands never entered/);
console.log("The property example passed, caught four broken rules and rejected a generator that never retries.");
const cli = "node_modules/tenkei/npm/cli.js";
run(cli, "init", "shop");
run(cli, "capture-node", "stock.no_oversell", "stock.itf.json", "shop/driver.js", "recording.json");
console.log(run(cli, "offline", "recording.json", "shop/driver.js").trim());
console.log(`Verified ${skills.length} installed Tenkei skills and replayed the Quint example offline.`);
