import { spawn, type ChildProcess } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

/** Variables that differ between the runs of one host. Null removes one. */
export type RunEnvironment = Record<string, string | null>;
export type HostRequest = { id: number; env: RunEnvironment; file?: string; project?: string };
/** `started` comes before the code under test can run. `done` says whether the host can take another run. */
export type HostReply = { started: number } | { done: number; passed: boolean; reusable: boolean; stale: boolean; temporary?: string };
export const marker = (id: number) => `\0tenkei ${id}\0`;

/** The result of a `stale` run does not count. */
type Outcome = { passed: boolean; stale: boolean; stopped: boolean; ms: number; output: string };
type Spawn = { args: string[]; cwd: string; env: NodeJS.ProcessEnv; timeout: number; kill: (pid: number) => void };

/** One Vitest process. Each run gets new workers, and the modules that did not change stay transformed. */
class Host {
  /** What this host has served. Undefined fits any run. */
  key: string | undefined;
  reusable = true;
  readonly dir = mkdtempSync(join(tmpdir(), "tenkei-gap-"));
  /** Directories that go away with the host. */
  readonly temporary = [this.dir];
  /** What the host itself read since it started. */
  readonly reads = join(this.dir, "host.reads");
  #child: ChildProcess;
  #exited: Promise<number | null>;
  #output = { stdout: "", stderr: "" };
  #spawn: Spawn;
  #runs = 0;
  #reply: (reply: HostReply) => void = () => {};
  #written = () => {};

  constructor(options: Spawn) {
    this.#spawn = options;
    const env = { ...options.env, TENKEI_READS: this.reads };
    this.#child = spawn(process.execPath, options.args, { cwd: options.cwd, env, stdio: ["ignore", "pipe", "pipe", "ipc"] });
    this.#exited = new Promise((done, reject) => {
      this.#child.once("error", reject);
      this.#child.once("exit", done);
    });
    // Each run awaits this. A failure between runs reaches the next one.
    this.#exited.catch(() => {});
    this.#child.on("message", reply => this.#reply(reply as HostReply));
    for (const name of ["stdout", "stderr"] as const) {
      this.#child[name]!.setEncoding("utf8").on("data", text => {
        this.#output[name] = (this.#output[name] + text).slice(-(8 << 20));
        this.#written();
      });
    }
  }

  async run(env: RunEnvironment, { file, project, limit = Infinity }: { file?: string; project?: string; limit?: number } = {}): Promise<Outcome> {
    const id = ++this.#runs;
    this.#output = { stdout: "", stderr: "" };
    let start = performance.now();
    let stopped = false;
    let stale = false;
    let timer: NodeJS.Timeout;
    const arm = (ms: number) => {
      clearTimeout(timer);
      timer = setTimeout(() => {
        stopped = true;
        this.#spawn.kill(this.#child.pid!);
      }, Math.min(ms, this.#spawn.timeout));
    };
    arm(Infinity);
    try {
      const replied = new Promise<boolean>(done => {
        this.#reply = reply => {
          if ("started" in reply) {
            // Starting Vitest is not the mutant's time.
            start = performance.now();
            arm(limit);
          } else {
            this.reusable = reply.reusable;
            stale = reply.stale;
            if (reply.temporary && !this.temporary.includes(reply.temporary)) this.temporary.push(reply.temporary);
            done(reply.passed);
          }
        };
      });
      // A host that has ended cannot take the request, and its exit answers instead.
      this.#child.send({ id, env, file, project } satisfies HostRequest, () => {});
      const passed = await Promise.race([replied, this.#exited.then(() => {
        this.reusable = false;
        return false;
      })]);
      const ms = Math.ceil(performance.now() - start);
      clearTimeout(timer!);
      if (stopped) this.reusable = false;
      // The reply can overtake the output. A killed host never writes its marker.
      if (!passed && !stopped) await this.#flushed(marker(id));
      return { passed: passed && !stopped, stale, stopped, ms, output: (this.#output.stdout + this.#output.stderr).replaceAll(marker(id), "") };
    } finally {
      clearTimeout(timer!);
    }
  }

  async #flushed(text: string) {
    let timer: NodeJS.Timeout;
    await new Promise<void>(done => {
      timer = setTimeout(done, 1000);
      this.#written = () => {
        if (this.#output.stdout.includes(text) && this.#output.stderr.includes(text)) done();
      };
      this.#written();
    });
    this.#written = () => {};
    clearTimeout(timer!);
  }

  async close() {
    const { pid } = this.#child;
    if (this.#child.connected) this.#child.disconnect();
    const timer = setTimeout(() => pid && this.#spawn.kill(pid), 5000);
    await this.#exited.catch(() => {});
    clearTimeout(timer);
    // A process that a test left behind can hold these open.
    this.#child.stdout?.destroy();
    this.#child.stderr?.destroy();
    rmSync(this.dir, { recursive: true, force: true });
  }
}

export type { Host };

/** Vitest processes that wait for the next run. */
export class Hosts implements AsyncDisposable {
  #idle: Host[] = [];
  #live = new Map<Host, Promise<void> | undefined>();
  #ended = false;
  #spawn: Spawn;
  #limit: number;

  constructor(spawn: Spawn, contexts: number) {
    this.#spawn = spawn;
    this.#limit = Math.max(4, contexts);
  }

  /** Run with a host that has served only `key`, so that what it read belongs to that key. */
  async use<T>(key: string | undefined, run: (host: Host) => Promise<T>, fresh = false): Promise<T> {
    const fits = fresh ? -1 : this.#idle.findIndex(host => host.key === undefined || key === undefined || host.key === key);
    // Other mutants can still be running after the check failed.
    if (this.#ended) throw new Error("The check has ended");
    const host = fits < 0 ? new Host(this.#spawn) : this.#idle.splice(fits, 1)[0];
    if (fits < 0) this.#live.set(host, undefined);
    host.key = key;
    let kept = false;
    try {
      const result = await run(host);
      kept = host.reusable && !this.#ended;
      return result;
    } finally {
      if (kept) this.#idle.push(host);
      if (!kept) this.#close(host);
      else if (this.#idle.length > this.#limit) this.#close(this.#idle.shift()!);
    }
  }

  #close(host: Host) {
    if (this.#live.has(host)) this.#live.set(host, this.#live.get(host) ?? host.close().finally(() => this.#live.delete(host)));
  }

  async [Symbol.asyncDispose]() {
    this.#ended = true;
    for (const host of this.#live.keys()) this.#close(host);
    await Promise.all(this.#live.values());
  }
}
