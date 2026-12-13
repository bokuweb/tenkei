import { recordIO, replayIO } from "/ts/io.ts";

import { scheduledAudits } from "./scheduled.js";

const options = { timers: "realm", settleTimeoutMs: 1500 };
const events = [];
function driver() {
  setTimeout(async () => {
    const response = await fetch("/timer-audit", { method: "POST", body: "worker" });
    events.push(response.status);
  }, 25);
}

let phase = "record timeout";
try {
  const { tape } = await recordIO(driver, options);
  phase = "replay timeout";
  await replayIO(tape, driver, options);
  postMessage({ events, scheduled: await scheduledAudits("worker", step => { phase = step; }) });
} catch (error) {
  postMessage({ error: phase + " " + (error.stack ?? error) });
}
