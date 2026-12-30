---
name: tenkei-explore
description: Find useful Tenkei laws in an unfamiliar API or try Tenkei on a small example. Use for discovery, boundary probes and first demonstrations before choosing a model.
---

# Find a falsifiable rule

Start with one public operation whose result depends on earlier calls. Trace its contract to a requirement, example or regression. Flag any behavior you infer solely from the implementation as a hypothesis.

For Rust ordering bugs, run `cargo run --locked --example queue_exploration` in the Tenkei checkout. Use `tenkei::runtime::explore_queues` with a fresh application and runtime per run. Gate each response with a stable queue name and label. Preserve FIFO within each queue. Return the bounded `run_queued` report or an observed violation. Replay a violation with `QueueSchedule::new(failure.choices)` and compare the public result and release labels. Report the run and turn limits. Treat a limit, stall or diverging prefix as incomplete evidence. At the run limit, the choices identify the next untested prefix.

For a Node demonstration, run [the stock probe](scripts/stock.mjs) with Node 24 or later. Pass the path to Tenkei's Node CLI, for example `node node_modules/tenkei/skills/tenkei-explore/scripts/stock.mjs node_modules/tenkei/npm/cli.js`. In the Tenkei checkout, run `npm run prepack` first and use `node skills/tenkei-explore/scripts/stock.mjs npm/cli.js`. The probe generates an isolated driver, replays a saved trace, then makes the last item available twice. It needs neither Quint nor a registry install.

For the user's API, choose two short histories that differ in one meaningful fact. Reset before each. For example, reserve the last unit twice with distinct IDs, then repeat with the same ID. A refusal and an idempotent replay may have the same final quantity. Observe both the response and the quantity. Use a disposable store or an existing test fixture for writes.

Report the smallest history, the actual response at each step, the expected distinction and its source. If the contract is ambiguous, [explain](../tenkei-explain/SKILL.md) the competing expectations on that history and keep the probe separate from permanent assertions. If implementation is in scope, carry a confirmed rule into a regression test using a fresh driver and an independent expectation.
