---
name: tenkei-setup
description: Adopt or upgrade Tenkei in a Rust, Node.js or browser project. Use for runtime selection, starter generation, local agent discovery, Vitest integration and initial CI checks.
---

# Set up a working check

Inspect the consuming package, lockfiles, test runner and existing agent instructions. Identify which executable the project uses. The npm and Cargo binaries share the name `tenkei` and accept different commands. Use explicit paths when both are present. Keep the project's package manager and any existing fixtures.

## Choose a runtime

- **Rust**. In the Tenkei checkout, use `cargo run --locked --bin tenkei -- init target/stock --path .` and `cargo run --manifest-path target/stock/Cargo.toml`. Choose an unused destination. The native starter counts all three observations, including reset. Point a consuming application at the tested crate version or source checkout.
- **Node.js 24+**. Use a local installation of the Tenkei package. From a Tenkei source checkout with the build prerequisites installed, `npm pack` builds the archive including Wasm. Install the resulting archive in the consuming package as a development dependency. Run `./node_modules/.bin/tenkei init stock` in the consumer with a new destination. From that same parent directory run `./node_modules/.bin/tenkei replay stock.no_oversell stock/stock.itf.json stock/driver.js`. Expect two commands after initialization. The parent CLI already has the required dependencies. Installing inside the generated folder is only necessary if you run its own npm scripts without a parent installation. Replaying an existing trace needs no Quint installation.
- **Browser**. Import `loadTenkei` and `replay` from `tenkei/browser`. Serve the matching `tenkei/tenkei_bg.wasm` asset and pass its URL to the loader. Verify with a real browser. In the Tenkei checkout use `npm run oracle:browser:test`.

Exercise a failing control on a disposable copy. In the stock driver allow `remaining >= 0`. Expect the second reservation to fail comparison at `/accepted`. Re-run the correct driver on the same ITF.

## Set up Tenkei laws with Quint

For a Rust project, keep the ITF fixture under version control. In the generated crate run `cargo test --locked saved_history` after the first build. Confirm that the test actually ran. Use `cargo test --locked` with Quint on PATH for the live scenario. In an existing crate add Tenkei as a dev dependency, pass decoded histories and a fresh driver factory to `tenkei::conformance::replay`, and assert `report.passed()`. Keep the model verdict separate from application replay.

For a new Node project, run `./node_modules/.bin/tenkei init orders` from a directory with the local installation and archive. Inside `orders`, install the same archive with `npm install --save-dev ../tenkei-0.1.0.tgz`. Run `npm run verify:oracles` to lint, test and check mutations with seed 42. Commit `laws.json` alongside the test. Compare its IDs, test paths, authorities and history counts with the intended design before updating it. Use `npm test` for fresh inputs. Check `gaps/results.json` for provisional status, excluded files, nondeterminism and survivors. Keep the literal `owns` paths when adapting the laws to the application.

Run `ORACLE_SEED=42 ORACLE_PATH=0 ORACLE_PROPERTY=stock.unknown ORACLE_UNIT='random seed: generated' npm run oracle:replay` and check that the named property ran. For an actual failure use the values printed by that run. Keep `npm run replay` for the recorded ITF.

For model checking, set `TENKEI_NATIVE` to the absolute native Tenkei path and use Java 21. Run `npm run --silent verify:model >model.json`. Check `noOversell` at the three-step bound independently of the driver. Use the tenkei-quint skill to replay violations. With the Anneal prerequisites below, `npm run verify` checks the model, seeded laws, mutations and Rust proof in order.

For the Node starter's optional Rust driver, run `npm run test:rust` on macOS or Linux. On x86-64 Linux with Anneal, set `TENKEI_NATIVE` to the absolute native CLI path and run `npm run prove`. Require the direct crate receipt for `proof/lib.rs`. In a scratch copy, remove the duplicate guard. The two attempts in the Quint history should still pass, but the Lean proof should fail when stock is available and the order is already reserved.

## Add only the requested integrations

The generated project needs only Tenkei for seeded tests, lint, mutation checks and replay. It uses Node’s built-in test runner and a saved ITF. Use `npm run test:quint` with Quint 0.33.1 on PATH to check the current specification. Use `arbitrary` from `tenkei/oracles` to generate histories. For existing Vitest suites register `setOracleTest((name, body, timeout) => test(name, body, timeout))` before declaring properties. Keep tests for CLI mutation and replay compatible with the Node runner.

For project-local skill discovery, run [link.mjs](scripts/link.mjs) from the consuming project root with `.agents` for Codex or `.claude` for Claude Code. For example, `node node_modules/tenkei/skills/tenkei-setup/scripts/link.mjs .agents`. It creates relative links to this package's skills. Existing unrelated entries are preserved. If symlinks are unavailable, reference the installed SKILL.md paths directly in the project's agent instructions.

Report the installed versions, commands, first passing trace, failing control and remaining platform prerequisites. Keep the smoke test separate from the application's own law.
