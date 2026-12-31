import { createHash, randomUUID } from "node:crypto";
import { existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, realpathSync, renameSync, rmSync, statSync, utimesSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { isDeepStrictEqual } from "node:util";

type Options = {
  pkg: string;
  out: string;
  settings: unknown;
  noStore?: boolean;
  auditReuse?: string;
  inputs?: string[];
};

/** Variables that differ between shells of one user. A run that shares results never sees them. */
const sessionVariables = ["OLDPWD", "SHLVL", "_", "WINDOWID", "TERM_SESSION_ID", "ITERM_SESSION_ID", "TMUX", "TMUX_PANE", "STY",
  "SSH_CLIENT", "SSH_CONNECTION", "SSH_TTY", "TRACEPARENT"];
// Tools write these in node_modules on every run or install: Vitest's timings, which order files, Vite's
// temporary configs and pnpm's install records.
const toolState = /(?:^|[/\\])node_modules[/\\](?:\.vite[/\\]vitest|\.vite-temp|\.modules\.yaml|\.pnpm-workspace-state[^/\\]*\.json)$/;
const keepDays = 14;
const keepSnapshots = 64;

/** Remove variables before any oracle starts. A trailing * matches a prefix. A variable that no run can read needs no place in the key. */
export function isolateEnvironment(pkg: string, names: string[] = []) {
  for (const name of [...sessionVariables, ...names]) {
    const matches = name.endsWith("*") ? Object.keys(process.env).filter(key => key.startsWith(name.slice(0, -1))) : [name];
    for (const key of matches) delete process.env[key];
  }
  process.env.PWD = pkg;
}

function storeDirectory() {
  const { XDG_CACHE_HOME: xdg, LOCALAPPDATA: local } = process.env;
  const cache = xdg && isAbsolute(xdg) ? xdg : process.platform === "win32" && local ? local : join(homedir(), ".cache");
  return join(cache, "tenkei", "gaps");
}

function ancestors(path: string) {
  const found: string[] = [];
  for (let dir = dirname(path); dir !== found.at(-1); dir = dirname(dir)) found.push(dir);
  return found;
}

type Judgment = { outcome: string; laws: string[]; evidence?: unknown; ordinary_evidence?: unknown; executed?: false };
type Entry = { key: string; result: Judgment };

function stable(result: Judgment) {
  return result.outcome === "killed" || result.outcome === "survived";
}

function digest(value: unknown) {
  return createHash("sha256").update(JSON.stringify(value)).digest("hex");
}

/** Name a checkout's own paths by placeholders, so that another checkout can read what this one stored. */
function pathCodec(roots: Record<string, string>) {
  const known = Object.entries(roots).sort((a, b) => b[1].length - a[1].length).map(([name, path]) => ({
    path, mark: `\0${name}\0`,
    // "/work/app" must not match in "/work/app-2" or "/other/work/app".
    pattern: new RegExp("(?<![\\p{L}\\p{N}_.~-])" + path.replace(/[\\^$.*+?()[\]{}|/]/g, "\\$&") + "(?=$|[/\\\\:;,\"'`)\\]\\n])", "gu"),
  }));
  const strings = (map: (text: string) => string) => (_: string, value: unknown) => typeof value === "string" ? map(value) : value;
  return {
    encode: (value: unknown) => JSON.stringify(value, strings(text => known.reduce((s, { pattern, mark }) => s.replace(pattern, () => mark), text))),
    decode: (text: string) => JSON.parse(text, strings(text => known.reduce((s, { mark, path }) => s.replaceAll(mark, path), text))),
  };
}

function locate(pkg: string) {
  const runner = resolve(import.meta.dirname, "..");
  const found = [pkg, ...ancestors(pkg)].find(dir => existsSync(join(dir, ".git")));
  // The walk skips target, so a package below it is keyed by itself.
  const repository = found && relative(found, pkg).split(sep).includes("target") ? undefined : found;
  const root = repository ?? pkg;
  // Without a repository nothing marks where the project ends, so its location stays in the key.
  // A node_modules above the repository can supply packages too.
  const place = repository ? ancestors(root).filter(dir => existsSync(join(dir, "node_modules"))) : [pkg];
  return { runner, root, place, codec: pathCodec(repository ? { root, runner } : { runner }) };
}

type Place = ReturnType<typeof locate>;

/** `own` covers the package and declared inputs. `all` adds the rest of the repository. */
function fingerprint({ pkg, out, settings, inputs }: Options, { runner, root, place, codec }: Place) {
  const own = createHash("sha256");
  const rest = createHash("sha256");
  const env = Object.keys(process.env).sort().map(name => [name, process.env[name]]);
  own.update(codec.encode([place.map(dir => "at " + dir), relative(root, pkg), settings, process.versions, process.platform, process.arch, process.execArgv, env]));
  for (const file of inputs ?? []) {
    const path = realpathSync(resolve(pkg, file));
    own.update(codec.encode([file, path, createHash("sha256").update(readFileSync(path)).digest("hex")]));
  }
  const excluded = new Set([storeDirectory(), join(pkg, ".tenkei", "gaps"), join(out, "results.json"), join(out, "summary.md")]);
  function walk(base: string, dir: string, into = own) {
    for (const file of readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name < b.name ? -1 : 1)) {
      const path = join(dir, file.name);
      if (excluded.has(path) || file.name === ".git" || file.name === "target") continue;
      const name = relative(base, path);
      if (toolState.test(name)) continue;
      if (file.isDirectory()) {
        walk(base, path, path === pkg ? own : into);
      } else if (file.isSymbolicLink()) {
        const target = realpathSync(path);
        if (!target.startsWith(base + sep) || target.slice(base.length).split(sep).some(name => name === "target" || name === ".git")
            || excluded.has(target)) throw new Error("Untracked link");
        into.update(JSON.stringify([name, "link", relative(base, target)]));
      } else if (file.isFile()) {
        const content = createHash("sha256").update(readFileSync(path)).digest("hex");
        into.update(JSON.stringify([name, content]));
      } else throw new Error("Non-file input");
    }
  }
  walk(root, root, root === pkg ? own : rest);
  for (const name of ["npm", "ts", "target/tenkei-wasm"]) walk(runner, join(runner, name));
  const digests = { own: own.digest("hex"), rest: rest.digest("hex") };
  return { own: digests.own, all: digest(digests) };
}

function previous(file: string, key: string, { decode }: Place["codec"]): Judgment | undefined {
  try {
    const { entry, checksum } = JSON.parse(readFileSync(file, "utf8"));
    if (digest(entry) !== checksum) return undefined;
    const { key: saved, result }: Entry = decode(entry);
    if (saved === key && stable(result)) return result;
  } catch {
    return undefined;
  }
}

/** Create the store, and refuse one that another user could have written. */
function openStore(directory: string) {
  mkdirSync(directory, { recursive: true, mode: 0o700 });
  const info = lstatSync(directory);
  if (!info.isDirectory() || (process.getuid && (info.uid !== process.getuid() || info.mode & 0o022))) {
    throw new Error("Expected a private store at " + directory);
  }
}

/** Remove snapshots that no check used recently. */
function prune(directory: string, current: string) {
  const saved = readdirSync(directory).filter(name => /^[0-9a-f]{64}$/.test(name) && name !== current)
    .map(name => ({ path: join(directory, name), used: statSync(join(directory, name), { throwIfNoEntry: false })?.mtimeMs ?? 0 }))
    .sort((a, b) => b.used - a.used);
  const oldest = Date.now() - keepDays * 86_400_000;
  for (const [index, { path, used }] of saved.entries()) {
    if (index >= keepSnapshots - 1 || used < oldest) rmSync(path, { recursive: true, force: true });
  }
}

export function createGapStore(options: Options) {
  const { auditReuse, pkg } = options;
  const rate = Number(auditReuse ?? 0);
  if (!Number.isFinite(rate) || rate < 0 || rate > 1 || auditReuse?.trim() === "") {
    throw new RangeError("--audit-reuse must be a fraction from 0 to 1");
  }
  if (options.noStore && auditReuse !== undefined) throw new Error("--audit-reuse conflicts with --no-store");
  const directory = storeDirectory();
  const stats = { enabled: !options.noStore, reused: 0, audited: 0, ran: 0, mismatches: [] as string[] };
  let snapshot: ReturnType<typeof fingerprint> | undefined;
  let place!: Place;
  if (stats.enabled) {
    for (const input of options.inputs ?? []) realpathSync(resolve(options.pkg, input));
    try {
      place = locate(pkg);
      snapshot = fingerprint(options, place);
      openStore(directory);
    } catch {
      snapshot = undefined;
      stats.enabled = false;
    }
  }
  const pending = new Map<string, Entry>();
  async function check<C extends { id: string; key: string }, R extends C & Judgment>(
    candidate: C, run: (candidate: C) => Promise<R>,
  ): Promise<R> {
    const key = digest([snapshot?.all, candidate]);
    const file = digest([candidate.key, candidate.id]) + ".json";
    const cached = snapshot && previous(join(directory, snapshot.all, file), key, place.codec);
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
    const now = fingerprint(options, place);
    if (now.own !== snapshot.own) throw new Error("Gap inputs changed during verification. Run again.");
    // Someone edited another part of the repository. Nothing shows which version the runs read.
    if (now.all !== snapshot.all) {
      stats.enabled = false;
      return;
    }
    try {
      const current = join(directory, snapshot.all);
      if (pending.size) mkdirSync(current, { recursive: true, mode: 0o700 });
      for (const [name, value] of pending) {
        const entry = place.codec.encode(value);
        const temp = join(current, name + "." + randomUUID());
        writeFileSync(temp, JSON.stringify({ entry, checksum: digest(entry) }), { mode: 0o600, flag: "wx" });
        renameSync(temp, join(current, name));
      }
      if (existsSync(current)) utimesSync(current, new Date(), new Date());
      prune(directory, snapshot.all);
    } catch {
      stats.enabled = false;
    }
  }
  return { check, finish, stats };
}
