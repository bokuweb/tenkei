---
name: tenkei-setup
description: Adopt or upgrade Tenkei in a Rust, Node.js or browser project. Use for runtime selection, starter generation, local agent discovery, Vitest integration and initial CI checks.
---

# Set up a working check

Inspect the consuming package, lockfiles, test runner and existing agent instructions. Identify which executable the project uses. The npm and Cargo binaries share the name `tenkei` and accept different commands. Use explicit paths when both are present. Keep the project's package manager and any existing fixtures.

## Start in the consuming project

Use the project's existing Tenkei installation and focused test first. If they already work, skip scaffolding. In a mixed repository choose the package that owns the behavior. A Rust test can run entirely with Cargo. Add Node, Quint, Java or proof tooling only for a check that needs it.

For project-local skill discovery, choose the active agent's directory. Run one command from the consuming project root, replacing `.agents` with `.claude` for Claude Code.

```sh
# Rust or a source checkout, using a stable path to the matching source
sh /absolute/path/to/tenkei/skills/tenkei-setup/scripts/link.sh .agents

# npm installation
node node_modules/tenkei/skills/tenkei-setup/scripts/link.mjs .agents
```

The shell installer links to the local checkout or unpacked crate by absolute path. Keep those links local. The npm installer uses relative links. Both preserve existing entries and refuse conflicts. Verify that `.agents/skills/tenkei/SKILL.md` and its siblings resolve in the selected directory. If links are unavailable, open the package's [Tenkei entry point](../tenkei/SKILL.md) directly.

## Connect an existing application

For Rust, first inspect the target crate's dev dependencies. If needed run `cargo add --dev --path /absolute/path/to/tenkei` in that crate using the matching checkout. Follow the [Cargo integration example](../../README.md#use-tenkei-in-an-existing-crate) and [design instructions](../tenkei-design/SKILL.md) to exercise one real public operation. Use the project's existing test runner and a reviewed expectation. Verify a passing history and a failing control on a disposable copy. Check that the test actually ran. Reuse that command in CI when requested.

For an existing Node application, use the local package, test runner and a checked-in fixture. See [Node integrations](references/node.md) for Vitest, mutation checks and optional tools. Keep the reviewed manifest intact during upgrades. Generate missing history IDs from reviewed traces before changing them.

## Make full verification the default

Add this rule to the consuming project's `AGENTS.md` or `CLAUDE.md` when the user wants later work verified with Tenkei. Adjust the path to where the skills are linked.

```md
When asked to develop or verify with Tenkei, read .agents/skills/tenkei-mode/SKILL.md first and account for every layer it lists.
```

Below the rule, map each layer to the project's command, such as its E2E script. Without local links, point the rule at the skill in the pinned Tenkei checkout or package.

`verify-laws --gaps` and `tenkei gap` only judge code that a law owns. For the rest, add [cargo-mutants](https://mutants.rs/) or [StrykerJS](https://stryker-mutator.io/) to CI when the user asks for CI changes. On a pull request test the changed lines only, and print the survivors in the job summary. Some mutants do not change behavior, so report survivors without failing the job and have the author read them. Fail the job when the tool itself fails or the tests fail without a mutant.

## Bootstrap a first check when needed

- **Rust**. In the Tenkei checkout, use `cargo run --locked --bin tenkei -- init target/stock --path .` and `cargo run --manifest-path target/stock/Cargo.toml`. Choose an unused destination. The native starter counts all three observations, including reset. Point a consuming application at the tested crate version or source checkout.
- **Node.js 24+**. Use a local installation of the Tenkei package. From a Tenkei source checkout with the build prerequisites installed, `npm pack` builds the archive including Wasm. Install the resulting archive in the consuming package as a development dependency. Run `./node_modules/.bin/tenkei init stock` in the consumer with a new destination. From that same parent directory run `./node_modules/.bin/tenkei replay stock.no_oversell stock/stock.itf.json stock/driver.js`. Expect two commands after initialization. The parent CLI already has the required dependencies. Installing inside the generated folder is only necessary if you run its own npm scripts without a parent installation. Replaying an existing trace needs no Quint installation.
- **Browser**. Import `loadTenkei` and `replay` from `tenkei/browser`. Serve the matching `tenkei/tenkei_bg.wasm` asset and pass its URL to the loader. Verify with a real browser. In the Tenkei checkout use `npm run oracle:browser:test`.

For the stock example, exercise a failing control on a disposable copy. In the stock driver allow `remaining >= 0`. Expect the second reservation to fail comparison at `/accepted`. Re-run the correct driver on the same ITF.

## Verify the handoff

For a Rust project, keep the ITF fixture under version control. In the generated crate run `cargo test --locked saved_history` after the first build. Confirm that the test actually ran. Use `cargo test --locked` with Quint on PATH for the live scenario. Keep the model verdict separate from application replay.

For the generated Node project, follow [the starter checks](references/node.md). Report the runtime, passing command, failing control and any missing prerequisites. Separate a starter smoke test from application evidence. If setup was part of a larger task, return to that task. For subsequent work the user can invoke `$tenkei-mode` for full verification or `$tenkei` for one check.
