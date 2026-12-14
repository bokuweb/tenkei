# Node starter and optional checks

For a new Node project, run `./node_modules/.bin/tenkei init orders` from a directory with the local installation and archive. Inside `orders`, install the same archive with `npm install --save-dev ../tenkei-0.1.0.tgz`. Run `npm run verify:oracles` to lint, test and check mutations with seed 42. Commit `laws.json` alongside the test. Compare its IDs, test paths, authorities and history counts with the intended design before updating it. Use `npm test` for fresh inputs. Check `gaps/results.json` for provisional status, excluded files, nondeterminism and survivors. Keep the literal `owns` paths when adapting the laws to the application.

Run `ORACLE_SEED=42 ORACLE_PATH=0 ORACLE_PROPERTY=stock.unknown ORACLE_UNIT='random seed: generated' npm run oracle:replay` and check that the named property ran. For an actual failure use the values printed by that run. Keep `npm run replay` for the recorded ITF.

For model checking, set `TENKEI_NATIVE` to the absolute native Tenkei path and use Java 21. Run `npm run --silent verify:model >model.json`. Check `noOversell` at the three-step bound independently of the driver. Use [tenkei-quint](../../tenkei-quint/SKILL.md) to replay violations. With the Anneal prerequisites, `npm run verify` checks the model, seeded laws, mutations and Rust proof in order.

For the Node starter's optional Rust driver, run `npm run test:rust` on macOS or Linux. On x86-64 Linux with Anneal, set `TENKEI_NATIVE` to the absolute native CLI path and run `npm run prove`. Require the direct crate receipt for `proof/lib.rs`. In a scratch copy, remove the duplicate guard. The two attempts in the Quint history should still pass, but the Lean proof should fail when stock is available and the order is already reserved.

## Add only the requested integrations

The generated project needs only Tenkei for seeded tests, lint, mutation checks and replay. It uses Node’s built-in test runner and a saved ITF. Use `npm run test:quint` with Quint 0.33.1 on PATH to check the current specification. Use `arbitrary` from `tenkei/oracles` to generate histories. For existing Vitest suites register `setOracleTest((name, body, timeout) => test(name, body, timeout))` before declaring properties. Keep tests for CLI mutation and replay compatible with the Node runner.
