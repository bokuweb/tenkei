import { AsyncLocalStorage } from "node:async_hooks";
import { createHash, randomUUID, type Hash } from "node:crypto";
import { existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, realpathSync, renameSync, rmSync, statSync, utimesSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { basename, dirname, isAbsolute, join, posix, relative, resolve, sep } from "node:path";
import { isDeepStrictEqual } from "node:util";
import type { Diagnosis } from "./gap-diagnosis.ts";
import type { ReadEvent } from "./gap-reads.ts";

type Options = {
  pkg: string;
  out: string;
  settings: unknown;
  noStore?: boolean;
  auditReuse?: string;
  inputs?: string[];
  vitest?: boolean;
};

/** Variables that differ between shells or agent sessions of one user. A run that shares results never sees them. */
const sessionVariables = ["CLAUDECODE", "CLAUDE_CODE_*", "CLAUDE_PID", "CLAUDE_AFTER_LAST_COMPACT", "CODEX_THREAD_ID", "OLDPWD", "SHLVL", "_", "WINDOWID", "TERM_SESSION_ID", "ITERM_SESSION_ID", "TMUX", "TMUX_PANE", "STY",
  "SSH_CLIENT", "SSH_CONNECTION", "SSH_TTY", "TRACEPARENT",
  // GitHub Actions names new files in each step, and Vitest writes to the summary.
  "GITHUB_STEP_SUMMARY", "GITHUB_ENV", "GITHUB_OUTPUT", "GITHUB_PATH", "GITHUB_STATE"];
// Tools write these in node_modules on every run or install: Vitest's timings, which order files, Vite's
// temporary configs and pnpm's install records.
const toolState = /(?:^|[/\\])node_modules[/\\](?:\.vite[/\\]vitest|\.vite-temp|\.vitest-cache|\.experimental-vitest-cache|\.modules\.yaml|\.pnpm-workspace-state[^/\\]*\.json)$/;
const keepDays = 14;
const keepSnapshots = 64;
/** Versions of one result, such as those of several branches. */
const keepVersions = 8;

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
const digestDirectory = () => join(dirname(storeDirectory()), "digests");

function ancestors(path: string) {
  const found: string[] = [];
  for (let dir = dirname(path); dir !== found.at(-1); dir = dirname(dir)) found.push(dir);
  return found;
}

type Judgment = { outcome: string; laws: string[]; evidence?: unknown; ordinary_evidence?: unknown } & Diagnosis;
type Entry = { key: string; reads: Reads; state: string; result: unknown };

function stable(result: Judgment) {
  return ["killed", "survived", "agreement-only-kill", "random-only-kill"].includes(result.outcome);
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

/** What a run can read by name. A package is every copy in any node_modules, and a variable can end in `*`. */
const kinds = ["paths", "lists", "trees", "stems", "packages", "variables"] as const;
/** What one unit of work read. `whole` means that some of it could not be observed, and `endless` that nothing can compare it. */
type Reads = { whole: boolean; endless?: boolean } & Record<typeof kinds[number], string[]>;
type ReadSets = Record<typeof kinds[number], Set<string>>;
const readSets = () => Object.fromEntries(kinds.map(kind => [kind, new Set<string>()])) as ReadSets;
const sortedReads = (sets: ReadSets) => Object.fromEntries(kinds.map(kind => [kind, [...sets[kind]].sort()])) as unknown as Omit<Reads, "whole">;
type Scan = {
  base: string;
  /** Every file of the repository by its path, which starts with "./" and uses "/". */
  files: Map<string, string>;
  /** Digests that no observation can rule out, such as those of package.json files. */
  fixed: string;
  packages: Map<string, string>;
  all: string;
  children: Map<string, Set<string>>;
  stems: Map<string, string[]>;
  known: Map<string, string>;
};

const inModules = (name: string) => name.split("/").includes("node_modules");
const stem = (name: string) => basename(name).split(".")[0];

/** The package that owns the last part of a path in node_modules. */
function packageOf(name: string) {
  const parts = name.split("/");
  const [first, second] = parts.slice(parts.lastIndexOf("node_modules") + 1);
  return first?.startsWith("@") && second ? first + "/" + second : first;
}

/**
 * Files outside node_modules that count for every result. Node and the native resolvers read package.json
 * and the files that tsconfig extends without a call that a hook can see.
 */
function unobservable(name: string, entry: string, vitest?: boolean) {
  return entry.startsWith("link ") || basename(name) === "package.json" || (!!vitest && /\.jsonc?$/.test(name));
}

/** Packages that a tsconfig file of the repository extends. */
function extended(root: string, name: string) {
  const list = readFileSync(join(root, name), "utf8").match(/"extends"\s*:\s*(\[[^\]]*\]|"[^"]*")/)?.[1] ?? "";
  return Array.from(list.matchAll(/"([^"./][^"]*)"/g), match => packageOf(match[1]));
}

/** Variables that Node and its libraries read in native code, before or without `process.env`. */
const nativeVariable = /^(NODE_.*|TZ|TZDIR|LANG|LANGUAGE|LC_.*|LD_.*|DYLD_.*|MALLOC_.*|UV_.*|OPENSSL_.*|SSL_.*|ICU_.*)$/;

/** Digests of files by their state on disk, so that a check hashes only what changed since the last one. */
class Digests {
  #file: string;
  #known: Record<string, [state: string, digest: string]> = Object.create(null);
  #used: Record<string, [state: string, digest: string]> = Object.create(null);

  constructor(root: string) {
    this.#file = join(digestDirectory(), createHash("sha256").update(root).digest("hex") + ".json");
    try {
      if (trusted(digestDirectory())) Object.assign(this.#known, JSON.parse(readFileSync(this.#file, "utf8")));
    } catch {}
  }

  of(path: string) {
    const { size, ino, dev, mtimeNs, ctimeNs } = statSync(path, { bigint: true });
    // Nothing sets the change time back, unlike the modification time.
    const state = [size, ino, dev, mtimeNs, ctimeNs].join();
    const known = this.#used[path] ?? this.#known[path];
    if (known?.[0] === state) {
      this.#used[path] = known;
      return known[1];
    }
    const digest = contentOf(path);
    // Another write in the same tick of the clock would leave the same time.
    if (Date.now() - Number(ctimeNs / 1_000_000n) > 2000) this.#used[path] = [state, digest];
    return digest;
  }

  save() {
    const directory = digestDirectory();
    mkdirSync(directory, { recursive: true, mode: 0o700 });
    if (!trusted(directory)) return;
    const temp = this.#file + "." + randomUUID();
    writeFileSync(temp, JSON.stringify(this.#used), { mode: 0o600, flag: "wx" });
    renameSync(temp, this.#file);
    for (const name of readdirSync(directory)) {
      const path = join(directory, name);
      if (Date.now() - (statSync(path, { throwIfNoEntry: false })?.mtimeMs ?? Infinity) > keepDays * 86_400_000) rmSync(path, { force: true });
    }
  }
}

/** Whether only this user could have written a directory. */
function trusted(directory: string) {
  const info = lstatSync(directory);
  return info.isDirectory() && (!process.getuid || (info.uid === process.getuid() && !(info.mode & 0o022)));
}

function contentOf(path: string) {
  return createHash("sha256").update(readFileSync(path)).digest("hex");
}

function scan({ pkg, out, settings, inputs, vitest }: Options, { runner, root, place, codec }: Place, digests: Digests): Scan {
  const base = createHash("sha256");
  const env = Object.keys(process.env).filter(name => nativeVariable.test(name)).sort().map(name => [name, process.env[name]]);
  base.update(codec.encode([place.map(dir => "at " + dir), relative(root, pkg), settings, process.versions, process.platform, process.arch, process.execArgv, env]));
  for (const file of inputs ?? []) {
    const path = realpathSync(resolve(pkg, file));
    base.update(codec.encode([file, path, contentOf(path)]));
  }
  const excluded = new Set([storeDirectory(), digestDirectory(), join(pkg, ".tenkei", "gaps"), join(out, "results.json"), join(out, "summary.md")]);
  function walk(from: string, dir: string, add: (name: string, entry: string) => void) {
    for (const file of readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name < b.name ? -1 : 1)) {
      const path = join(dir, file.name);
      if (excluded.has(path) || file.name === ".git" || file.name === "target") continue;
      const name = relative(from, path);
      if (toolState.test(name)) continue;
      const key = "./" + name.split(sep).join("/");
      if (file.isDirectory()) {
        walk(from, path, add);
      } else if (file.isSymbolicLink()) {
        const target = realpathSync(path);
        if (!target.startsWith(from + sep) || target.slice(from.length).split(sep).some(name => name === "target" || name === ".git")
            || excluded.has(target)) throw new Error("Untracked link");
        add(key, "link " + relative(from, target));
      } else if (file.isFile()) {
        add(key, digests.of(path));
      } else throw new Error("Non-file input");
    }
  }
  for (const name of ["npm", "ts", "target/tenkei-wasm"]) walk(runner, join(runner, name), (name, entry) => base.update(JSON.stringify([name, entry])));
  const files = new Map<string, string>();
  walk(root, root, (name, entry) => files.set(name, entry));
  const fixed = createHash("sha256");
  const all = createHash("sha256");
  const owned = new Map<string, Hash>();
  const always = new Set<string>();
  const children = new Map<string, Set<string>>();
  const stems = new Map<string, string[]>();
  const named = (key: string, name: string) => stems.get(key)?.push(name) ?? stems.set(key, [name]);
  for (const [name, entry] of files) {
    const line = JSON.stringify([name, entry]);
    all.update(line);
    if (inModules(name)) {
      const owner = packageOf(name);
      owned.set(owner, (owned.get(owner) ?? createHash("sha256")).update(line));
      continue;
    }
    if (unobservable(name, entry, vitest)) fixed.update(line);
    if (vitest && /\.jsonc?$/.test(name) && !entry.startsWith("link ")) for (const owner of extended(root, name)) always.add(owner);
    named(stem(name), name);
    if (stem(name) === "index") named(stem(posix.dirname(name)), name);
    let kind = entry.startsWith("link ") ? "link" : "file";
    for (let child = name; child !== "."; child = posix.dirname(child)) {
      const parent = posix.dirname(child);
      const listed = children.get(parent) ?? new Set();
      children.set(parent, listed.add(kind + " " + posix.basename(child)));
      kind = "directory";
    }
  }
  const packages = new Map(Array.from(owned, ([name, hash]) => [name, hash.digest("hex")]));
  for (const name of [...always].sort()) fixed.update(JSON.stringify([name, packages.get(name) ?? "absent"]));
  return { base: base.digest("hex"), files, packages, fixed: fixed.digest("hex"), all: all.digest("hex"), children, stems, known: new Map() };
}

/** Turn the log of one process tree into names that mean the same in every checkout. */
function parseReads(events: ReadEvent[], scratch: string[], vitest: boolean, { root, runner }: Place): Reads {
  const sets = readSets();
  const { paths, lists, trees, stems, packages, variables } = sets;
  const has = (kind: string, value: string) => events.some(event => event[0] === kind && event[1] === value);
  const named = (kind: string) => new Set(events.flatMap(event => event[0] === kind ? [event[1]] : []));
  // A child that never loaded the preload, or that outlived the run, can have read anything.
  const unknown = [...named("child")].some(child => !named("follows").has(child) || !named("ended").has(child));
  let whole = !has("start", "test") || (vitest && !(has("start", "main") && has("end", ""))) || unknown;
  const own = scratch.flatMap(dir => [dir, realpathSync(tmpdir()) + sep + basename(dir)]);
  const within = (dir: string, path: string) => path === dir || path.startsWith(dir.endsWith(sep) ? dir : dir + sep);
  function add(into: Set<string>, path: string) {
    if (own.some(dir => within(dir, path)) || /^\/(proc|sys|dev)(\/|$)/.test(path)) return;
    for (const spelling of new Set([path, realOf(path)])) {
      const local = relative(root, spelling).split(sep).join("/");
      // A file beside a directory above the repository moves with the checkout.
      if (within(root, spelling)) {
        const name = local ? "./" + local : ".";
        const owner = inModules(name) ? packageOf(name) : undefined;
        // The entries of node_modules or of a scope are the packages themselves.
        if (owner === undefined || /^@[^/]*$/.test(owner)) {
          if (inModules(name) && into !== paths) packages.add("*");
          else into.add(name);
        } else packages.add(owner);
      }
      else if (within(dirname(spelling), root) || within(spelling, root)) into.add(local);
      else if (["npm", "ts", "target/tenkei-wasm"].some(name => within(join(runner, name), spelling))) continue;
      else if (within(runner, spelling)) into.add("runner:" + relative(runner, spelling).split(sep).join("/"));
      else into.add("at:" + spelling);
    }
  }
  for (const [kind, value] of events) {
    if (kind === "opaque") whole = true;
    else if (kind === "path") add(paths, value);
    else if (kind === "list") add(lists, value);
    else if (kind === "tree") add(trees, value);
    else if (kind === "env") variables.add(value);
    else if (kind === "want") {
      // A package can appear in a nearer node_modules than before.
      if (!/^([./#]|[a-z]+:)/i.test(value)) packages.add(packageOf(value.replace(/[?#].*$/, "")));
      const last = value.replace(/[?#].*$/, "").split("/").filter(Boolean).at(-1) ?? "";
      stems.add(/^\.*$/.test(last) ? "index" : stem(last));
    } else if (kind === "module") {
      add(paths, value);
      if (value.split(sep).includes("node_modules")) continue;
      // Node's test runner reads snapshots, and stack traces read source maps, through functions it captured.
      add(paths, value + ".snapshot");
      add(paths, value + ".map");
      stems.add(stem(value) === "index" ? stem(dirname(value)) : stem(value));
    }
  }
  // Nothing bounds a walk of a directory outside the repository.
  const endless = [...trees].some(name => name !== "." && !name.startsWith("./"));
  return { whole, endless, ...sortedReads(sets) };
}

/** Resolve the links in the part of a path that exists. */
function realOf(path: string): string {
  try {
    return realpathSync(path);
  } catch {
    const parent = dirname(path);
    return parent === path ? path : join(realOf(parent), basename(path));
  }
}

const everything: Reads = { whole: true, ...sortedReads(readSets()) };

/** A digest of the current state of everything in `reads`. */
function stateOf(reads: Reads, now: Scan, { root, runner, codec }: Place) {
  const values = (names: string[]) => digest(codec.encode(Object.keys(process.env).sort()
    .filter(name => names.some(wanted => wanted.endsWith("*") ? name.startsWith(wanted.slice(0, -1)) : name === wanted))
    .map(name => [name, process.env[name]])));
  if (reads.whole) return digest([now.all, values(["*"])]);
  const recall = (key: string, compute: () => string) => {
    let value = now.known.get(key);
    if (value === undefined) now.known.set(key, value = compute());
    return value;
  };
  const locate = (name: string) => name.startsWith("at:") ? name.slice(3) : name.startsWith("runner:") ? join(runner, name.slice(7)) : join(root, name);
  const path = (name: string) => recall("path " + name, () => {
    const saved = now.files.get(name);
    if (saved !== undefined) return saved;
    if (now.children.has(name)) return "directory";
    // Every commit and fetch changes what this holds. A clone has a directory and a worktree a file.
    if (name === "./.git") return existsSync(locate(name)) ? "present" : "absent";
    const info = statSync(locate(name), { throwIfNoEntry: false });
    return !info ? "absent" : info.isDirectory() ? "directory" : info.isFile() ? contentOf(locate(name)) : "other";
  });
  const list = (name: string) => recall("list " + name, () => {
    const saved = now.children.get(name);
    if (saved) return digest([...saved].sort());
    try {
      return digest(readdirSync(locate(name), { withFileTypes: true }).map(file => [file.name, file.isDirectory(), file.isSymbolicLink()]).sort());
    } catch {
      return path(name);
    }
  });
  const tree = (name: string) => recall("tree " + name, () => digest([...now.files.keys()].filter(file => name === "." || file.startsWith(name + "/"))));
  return digest([reads.paths.map(path), reads.lists.map(list), reads.trees.map(tree), reads.stems.map(name => now.stems.get(name) ?? []),
    reads.packages.map(name => name === "*" ? [...now.packages] : now.packages.get(name) ?? "absent"), values(reads.variables)]);
}

type Collector = { observed: boolean; whole: boolean; endless: boolean; reads: ReadSets };
const collectors = new AsyncLocalStorage<Collector>();

/** Create the store, and refuse one that another user could have written. */
function openStore(directory: string) {
  mkdirSync(directory, { recursive: true, mode: 0o700 });
  if (!trusted(directory)) throw new Error("Expected a private store at " + directory);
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
  function disable(error: unknown) {
    stats.enabled = false;
    stats.problem = error instanceof Error ? error.message : String(error);
  }
  const stats = { enabled: !options.noStore, reused: 0, audited: 0, ran: 0, mismatches: [] as string[], problem: undefined as string | undefined };
  let snapshot: Scan | undefined;
  let digests!: Digests;
  let place!: Place;
  let home = "";
  const saved = new Map<string, string[]>();
  if (stats.enabled) {
    for (const input of options.inputs ?? []) realpathSync(resolve(options.pkg, input));
    try {
      place = locate(pkg);
      digests = new Digests(place.root);
      snapshot = scan(options, place, digests);
      openStore(directory);
      home = join(directory, digest([snapshot.base, snapshot.fixed]));
      for (const name of existsSync(home) ? readdirSync(home) : []) {
        const [unit, , type] = name.split(".");
        if (type !== "json") continue;
        const versions = saved.get(unit) ?? [];
        saved.set(unit, versions);
        versions.push(name);
      }
    } catch (error) {
      snapshot = undefined;
      disable(error);
    }
  }
  const pending = new Map<string, Entry>();
  const touched = new Set<string>();
  /** What the report depends on, with the state that its runs saw. */
  const used = new Map<string, { reads: Reads; state: string }>();
  function use(reads: Reads, state: string) {
    used.set(digest([reads, state]), { reads, state });
  }

  function previous(key: string): Entry | undefined {
    for (const name of saved.get(key) ?? []) {
      try {
        const { entry, checksum } = JSON.parse(readFileSync(join(home, name), "utf8"));
        if (digest(entry) !== checksum) continue;
        const found: Entry = place.codec.decode(entry);
        if (found.key !== key || stateOf(found.reads, snapshot!, place) !== found.state) continue;
        touched.add(name);
        return found;
      } catch {}
    }
  }

  async function compute<T>(key: string, run: () => Promise<T>, keep: (result: T) => unknown) {
    const collector: Collector = { observed: false, whole: false, endless: false, reads: readSets() };
    const fresh = await collectors.run(collector, run);
    if (!snapshot) return fresh;
    const { observed, whole } = collector;
    const reads: Reads = observed && !whole ? { whole, ...sortedReads(collector.reads) } : everything;
    const state = stateOf(reads, snapshot, place);
    use(reads, state);
    const result = keep(fresh);
    if (result !== undefined && !collector.endless) pending.set(`${key}.${digest([reads, state]).slice(0, 32)}.json`, { key, reads, state, result });
    return fresh;
  }

  /** Reuse work that several mutants share, such as the baseline of a test file. An audit computes it again. */
  async function unit<T, S>(name: unknown, run: () => Promise<T>, keep: (result: T) => S | undefined, restore: (saved: S) => T): Promise<T> {
    if (!snapshot || rate) return run();
    const key = digest(place.codec.encode(name));
    const cached = previous(key);
    if (!cached) return compute(key, run, keep);
    use(cached.reads, cached.state);
    return restore(cached.result as S);
  }

  const executed = new Set<string>();
  const recalled = new Set<string>();
  /** Judge a mutant. `plan` holds everything but the files that decides the result. */
  async function check<C extends { id: string; key: string }, R extends object>(
    candidate: C, run: (candidate: C) => Promise<R & Judgment>, plan?: unknown,
  ): Promise<R & Judgment> {
    const { id } = candidate;
    const key = digest(snapshot ? place.codec.encode([candidate, plan ?? null]) : id);
    const cached = snapshot && previous(key);
    const count = () => {
      stats.ran = executed.size;
      stats.reused = [...recalled].filter(id => !executed.has(id)).length;
    };
    if (cached && parseInt(digest([candidate.key, id]).slice(0, 8), 16) / 2 ** 32 >= rate) {
      recalled.add(id);
      count();
      use(cached.reads, cached.state);
      return { ...candidate, ...cached.result as Judgment } as unknown as R & Judgment;
    }
    executed.add(id);
    count();
    const kept = (fresh: Judgment) => {
      const result: Judgment = { outcome: fresh.outcome, laws: fresh.laws };
      if (fresh.evidence !== undefined) result.evidence = fresh.evidence;
      if (fresh.ordinary_evidence !== undefined) result.ordinary_evidence = fresh.ordinary_evidence;
      const { changed, unstable, work, detail, by } = fresh;
      for (const [name, value] of Object.entries({ changed, unstable, work, detail, by })) if (value !== undefined) Object.assign(result, { [name]: value });
      return result;
    };
    const fresh = await compute(key, () => run(candidate), result => stable(result) ? kept(result) : undefined);
    if (cached) {
      stats.audited++;
      if (!isDeepStrictEqual(kept(fresh), cached.result) && !stats.mismatches.includes(id)) stats.mismatches.push(id);
      // The store missed an input of every version that it holds.
      for (const name of saved.get(key) ?? []) rmSync(join(home, name), { force: true });
    }
    return fresh;
  }

  function finish() {
    stats.mismatches.sort();
    if (!snapshot) return;
    const before = snapshot;
    const now = scan(options, place, digests);
    if (now.base !== before.base || now.fixed !== before.fixed ||
        [...used.values()].some(({ reads, state }) => stateOf(reads, now, place) !== state)) {
      const inside = "./" + relative(place.root, pkg).split(sep).join("/");
      const own = [...new Set([...before.files.keys(), ...now.files.keys()])].some(name => before.files.get(name) !== now.files.get(name) &&
        (place.root === pkg || name.startsWith(inside + "/")));
      if (own || now.base !== before.base) throw new Error("Gap inputs changed during verification. Run again.");
      // Someone edited another part of the repository. Nothing shows which version the runs read.
      disable("another part of the repository changed during the check");
      return;
    }
    try {
      if (pending.size) mkdirSync(home, { recursive: true, mode: 0o700 });
      for (const [name, value] of pending) {
        const entry = place.codec.encode(value);
        const temp = join(home, name + "." + randomUUID());
        writeFileSync(temp, JSON.stringify({ entry, checksum: digest(entry) }), { mode: 0o600, flag: "wx" });
        renameSync(temp, join(home, name));
        const old = (saved.get(value.key) ?? []).filter(other => other !== name)
          .map(other => ({ other, used: statSync(join(home, other), { throwIfNoEntry: false })?.mtimeMs ?? 0 })).sort((a, b) => b.used - a.used);
        for (const { other } of old.slice(keepVersions - 1)) rmSync(join(home, other), { force: true });
      }
      const time = new Date();
      for (const name of touched) if (existsSync(join(home, name))) utimesSync(join(home, name), time, time);
      if (existsSync(home)) utimesSync(home, time, time);
      prune(directory, basename(home));
      digests.save();
    } catch (error) {
      disable(error);
    }
  }

  /** Add what one run read to the unit that started it. Without a log the unit depends on every file. */
  function observe(log: ReadEvent[] | undefined, scratch: string[]) {
    const collector = collectors.getStore();
    if (!collector || !snapshot) return;
    const reads = log ? parseReads(log, scratch, !!options.vitest, place) : everything;
    collector.observed = true;
    collector.whole ||= reads.whole;
    collector.endless ||= !!reads.endless;
    for (const kind of kinds) for (const name of reads[kind]) collector.reads[kind].add(name);
  }
  return { check, unit, observe, finish, stats };
}

export type GapStore = ReturnType<typeof createGapStore>;
