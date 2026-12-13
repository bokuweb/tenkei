import { spawn } from "node:child_process";
import { once } from "node:events";

export const chrome = process.env.CHROME_BIN ??
  (process.platform === "darwin" ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" : "chromium");

export function chromeFlags(profile) {
  return ["--headless", "--disable-background-networking", "--disable-component-update",
    "--disable-sync", "--no-first-run", "--user-data-dir=" + profile];
}

export async function browserResult(server, profile, page) {
  const result = Promise.withResolvers();
  const report = request => {
    const url = new URL(request.url, page);
    if (url.pathname === "/tenkei-result") result.resolve(url.searchParams.get("value"));
  };
  server.prependListener("request", report);
  const browser = spawn(chrome, [
    ...chromeFlags(profile), "--disable-background-timer-throttling",
    "--disable-renderer-backgrounding", "--disable-backgrounding-occluded-windows", page,
  ], { stdio: "ignore", timeout: 30_000 });
  const exited = once(browser, "exit");
  try {
    return await Promise.race([result.promise, exited.then(([code, signal]) => {
      throw new Error(`Chrome exited before reporting the test result (${signal ?? code})`);
    })]);
  } finally {
    server.off("request", report);
    browser.kill();
    await exited;
  }
}
