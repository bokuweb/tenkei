import { lstatSync, mkdirSync, readlinkSync, readdirSync, symlinkSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";

const destination = process.argv[2];
if (![".agents", ".claude"].includes(destination) || process.argv.length !== 3) {
  throw new Error("Choose .agents or .claude from the project root");
}
const source = resolve(dirname(process.argv[1]), "../..");
const folder = resolve(destination, "skills");
const stat = file => lstatSync(file, { throwIfNoEntry: false });
for (const parent of [destination, folder]) {
  if (stat(parent)?.isSymbolicLink()) throw new Error(`Refusing to write through ${parent}`);
}
const pending = [];
for (const entry of readdirSync(source, { withFileTypes: true })) {
  if (!entry.isDirectory() || (entry.name !== "tenkei" && !entry.name.startsWith("tenkei-"))) continue;
  const skill = join(source, entry.name);
  if (!stat(join(skill, "SKILL.md"))?.isFile()) throw new Error(`Missing SKILL.md in ${skill}`);
  const link = join(folder, entry.name);
  const target = relative(folder, skill);
  const existing = stat(link);
  if (existing?.isSymbolicLink() && readlinkSync(link) === target) continue;
  if (existing) throw new Error(`Preserving existing skill at ${link}`);
  pending.push({ link, target });
}
mkdirSync(folder, { recursive: true });
for (const { link, target } of pending) {
  symlinkSync(target, link, "dir");
  console.log(`${link} -> ${target}`);
}
