import { recordIO, replayIO } from "/ts/io.ts";

const options = { timers: "realm", settleTimeoutMs: 1500 };
const events = [];
function driver() {
  setTimeout(async () => {
    const response = await fetch("/timer-audit", { method: "POST", body: "worker" });
    events.push(response.status);
  }, 25);
}

try {
  const { tape } = await recordIO(driver, options);
  await replayIO(tape, driver, options);
  postMessage(events);
} catch (error) {
  postMessage(String(error));
}
