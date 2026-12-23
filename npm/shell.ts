import { existsSync } from "node:fs";
import { dirname, join, relative } from "node:path";

const windows = process.platform === "win32";

/** One literal argument for a POSIX shell, or for PowerShell on Windows. */
export function quote(text: string) {
  return windows ? "'" + text.replaceAll("'", "''") + "'" : "'" + text.replaceAll("'", "'\\''") + "'";
}

/** Variables set for the command that follows them. */
export function assignments(variables: Record<string, string>) {
  return Object.entries(variables).map(([key, value]) =>
    windows ? "$env:" + key + "=" + quote(value) + "; " : key + "=" + (/^-?\d+$/.test(value) ? value : quote(value)) + " ").join("");
}

/** The package manager that started this process, as a prefix for a package's own command. */
export function launcher() {
  const agent = process.env.npm_config_user_agent ?? "";
  return agent.startsWith("pnpm/") ? "pnpm exec" : agent.startsWith("yarn/") ? "yarn run" : windows ? "npx --no '--'" : "npx --no --";
}

export function escapePattern(text: string) {
  return text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/** The path from the repository's root, or from `base` outside a repository. */
export function repositoryPath(file: string, base: string) {
  let root = dirname(file);
  while (!existsSync(join(root, ".git")) && dirname(root) !== root) root = dirname(root);
  return relative(dirname(root) === root ? base : root, file);
}
