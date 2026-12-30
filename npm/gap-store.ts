import { createHash, randomUUID } from "node:crypto";
import { mkdirSync, readFileSync, readdirSync, realpathSync, renameSync, writeFileSync } from "node:fs";
import { join, resolve, sep } from "node:path";
import { isDeepStrictEqual } from "node:util";

type Options = {
  pkg: string;
  out: string;
  settings: unknown;
  noStore?: boolean;
  auditReuse?: string;
  inputs?: string[];
};

type Judgment = { outcome: string; laws: string[]; evidence?: unknown; ordinary_evidence?: unknown; executed?: false };
type Entry = { key: string; result: Judgment };

function stable(result: Judgment) {
  return result.outcome === "killed" || result.outcome === "survived";
}

function digest(value: unknown) {
  return createHash("sha256").update(JSON.stringify(value)).digest("hex");
}

function fingerprint({ pkg, out, settings, inputs }: Options) {
  const hash = createHash("sha256");
  const env = Object.keys(process.env).sort().map(name => [name, process.env[name]]);
  hash.update(JSON.stringify([pkg, settings, process.versions, process.platform, process.arch, process.execArgv, env]));
  for (const file of inputs ?? []) {
    const path = realpathSync(resolve(pkg, file));
    hash.update(JSON.stringify([file, path, createHash("sha256").update(readFileSync(path)).digest("hex")]));
  }
  const excluded = new Set([join(pkg, ".tenkei", "gaps"), join(out, "results.json"), join(out, "summary.md")]);
  function walk(root: string, dir: string) {
    for (const file of readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
      const path = join(dir, file.name);
      if (excluded.has(path) || file.name === ".git" || file.name === "target") continue;
      if (file.isDirectory()) {
        walk(root, path);
      } else if (file.isSymbolicLink()) {
        const target = realpathSync(path);
        if (!target.startsWith(root + sep) || target.slice(root.length).split(sep).some(name => name === "target" || name === ".git")
            || excluded.has(target)) throw new Error("Untracked link");
        hash.update(JSON.stringify([path, target]));
      } else if (file.isFile()) {
        const content = createHash("sha256").update(readFileSync(path)).digest("hex");
        hash.update(JSON.stringify([path, content]));
      } else throw new Error("Non-file input");
    }
  }
  walk(pkg, pkg);
  const runner = resolve(import.meta.dirname, "..");
  for (const name of ["npm", "ts", "target/tenkei-wasm"]) walk(runner, join(runner, name));
  return hash.digest("hex");
}

function previous(file: string, key: string): Judgment | undefined {
  try {
    const { entry, checksum } = JSON.parse(readFileSync(file, "utf8"));
    if (entry.key === key && digest(entry) === checksum && stable(entry.result)) return entry.result;
  } catch {
    return undefined;
  }
}

export function createGapStore(options: Options) {
  const { auditReuse, pkg } = options;
  const rate = Number(auditReuse ?? 0);
  if (!Number.isFinite(rate) || rate < 0 || rate > 1 || auditReuse?.trim() === "") {
    throw new RangeError("--audit-reuse must be a fraction from 0 to 1");
  }
  if (options.noStore && auditReuse !== undefined) throw new Error("--audit-reuse conflicts with --no-store");
  const directory = join(pkg, ".tenkei", "gaps");
  const stats = { enabled: !options.noStore, reused: 0, audited: 0, ran: 0, mismatches: [] as string[] };
  let snapshot: string | undefined;
  if (stats.enabled) {
    for (const input of options.inputs ?? []) realpathSync(resolve(options.pkg, input));
    try {
      snapshot = fingerprint(options);
    } catch {
      stats.enabled = false;
    }
  }
  const pending = new Map<string, Entry>();
  async function check<C extends { id: string; key: string }, R extends C & Judgment>(
    candidate: C, run: (candidate: C) => Promise<R>,
  ): Promise<R> {
    const key = digest([snapshot, candidate]);
    const file = join(directory, digest(candidate.key) + ".json");
    const cached = snapshot && previous(file, key);
    if (cached && parseInt(key.slice(0, 8), 16) / 2 ** 32 >= rate) {
      stats.reused++;
      return { ...candidate, ...cached } as R;
    }
    stats.ran++;
    const fresh = await run(candidate);
    const result: Judgment = { outcome: fresh.outcome, laws: fresh.laws };
    if (fresh.evidence !== undefined) result.evidence = fresh.evidence;
    if (fresh.ordinary_evidence !== undefined) result.ordinary_evidence = fresh.ordinary_evidence;
    if (fresh.executed !== undefined) result.executed = fresh.executed;
    if (cached) {
      stats.audited++;
      if (!isDeepStrictEqual(result, cached)) stats.mismatches.push(candidate.id);
    }
    if (snapshot && (cached || stable(result))) {
      pending.set(file, { key, result });
    }
    return fresh;
  }
  function finish() {
    stats.mismatches.sort();
    if (!snapshot) return;
    if (fingerprint(options) !== snapshot) throw new Error("Gap inputs changed during verification. Run again.");
    if (!pending.size) return;
    try {
      mkdirSync(directory, { recursive: true, mode: 0o700 });
      if (realpathSync(directory) !== directory) throw new Error("Redirected evidence directory");
      for (const [file, entry] of pending) {
        const temp = file + "." + randomUUID();
        writeFileSync(temp, JSON.stringify({ entry, checksum: digest(entry) }), { mode: 0o600, flag: "wx" });
        renameSync(temp, file);
      }
    } catch {
      stats.enabled = false;
    }
  }
  return { check, finish, stats };
}
