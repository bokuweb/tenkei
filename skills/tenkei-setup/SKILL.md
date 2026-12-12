---
name: tenkei-setup
description: Adopt or upgrade Tenkei in a Rust, Node.js or browser project. Use for runtime selection, starter generation, local agent discovery, Vitest integration and initial CI checks.
---

# Set up a working check

Inspect the consuming package, lockfiles, test runner and existing agent instructions. Identify which executable the project uses. The npm and Cargo binaries share the name `tenkei` and accept different commands. Use explicit paths when both are present. Keep the project's package manager and any existing fixtures.

## Choose a runtime

- **Node.js 24+**. Use a local installation of the Tenkei package. From a Tenkei source checkout with the build prerequisites installed, `npm pack` builds the archive including Wasm. Install the resulting archive in the consuming package as a development dependency. Run `./node_modules/.bin/tenkei init stock` in the consumer with a new destination. From that same parent directory run `./node_modules/.bin/tenkei replay stock.no_oversell stock/stock.itf.json stock/driver.js`. Expect two commands after initialization. The parent CLI already has the required dependencies. Installing inside the generated folder is only necessary if you run its own npm scripts without a parent installation. Replaying an existing trace needs no Quint installation.
- **Rust**. In the Tenkei checkout, use `cargo run --locked --bin tenkei -- init target/stock --path .` and `cargo run --manifest-path target/stock/Cargo.toml`. Choose an unused destination. The native starter counts all three observations, including reset. Point a consuming application at the tested crate version or source checkout.
- **Browser**. Import `loadTenkei` and `replay` from `tenkei/browser`. Serve the matching `tenkei/tenkei_bg.wasm` asset and pass its URL to the loader. Verify with a real browser. In the Tenkei checkout use `npm run oracle:browser:test`.

Exercise a failing control on a disposable copy. In the stock driver allow `remaining >= 0`. Expect the second reservation to fail comparison at `/accepted`. Re-run the correct driver on the same ITF.

## Add only the requested integrations

For generated scenarios, put Quint 0.33.1 on PATH. For Vitest, the tested combination is `@tanstack/oracles@0.0.7`, Vitest 4 and fast-check 4. Register a test with `oracleProperty` and `quintChecks` from `tenkei/oracles`. Keep the owned source paths literal. Include the test in the project's Vitest config and verify discovery before using `oracle-gaps`. Preserve unrelated lint and test settings. Check the installed Oracles setup instructions when configuring its plugin.

For project-local skill discovery, run [link.mjs](scripts/link.mjs) from the consuming project root with `.agents` for Codex or `.claude` for Claude Code. For example, `node node_modules/tenkei/skills/tenkei-setup/scripts/link.mjs .agents`. It creates relative links to this package's skills. Existing unrelated entries are preserved. If symlinks are unavailable, reference the installed SKILL.md paths directly in the project's agent instructions.

Report the installed versions, commands, first passing trace, failing control and remaining platform prerequisites. Keep the smoke test separate from the application's own law.
