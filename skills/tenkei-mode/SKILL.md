---
name: tenkei-mode
description: Develop and verify a change with every Tenkei layer, covering a Quint specification, model checking, model-based replay, property-based tests, interleavings, lint, Rust proofs, E2E and mutation testing. Use when the user invokes $tenkei-mode, says to verify with Tenkei or bokuweb/tenkei, or asks for full verification while building a feature, fix or refactor.
---

# Tenkei mode

Read this file alone to start. It names every check Tenkei recommends and links the instructions for each one. "Verify with Tenkei" means all of these layers, not one of them.

## Rules

1. Copy the layers below into the task list before editing. Keep all nine until the final report.
2. Finish each layer as **ran**, **not applicable** or **blocked**. Give a reason from the change itself for the last two. "The other tests pass", "it takes time" and "the project has no such test yet" are not reasons to skip. Add the missing test.
3. If a tool is missing, [set it up](../tenkei-setup/SKILL.md) within the user's permissions. If that fails, mark the layer blocked, name the command that would run it and continue with the others.
4. Use the project's own commands and fixtures first. Project instructions may map a layer to a command. They narrow a layer only when they say so.
5. If the user limits the scope, such as "only replay this trace" or "review only", follow that limit and list the layers left out.

Resolve links relative to this file. If a sibling skill is missing, read it from the matching Tenkei checkout, crate or npm package under `skills/`.

## Before editing

Write down each user-visible rule the change adds or could break, with its authority. Include refusals, retries, ordering and permissions. If a rule is unclear, [explore](../tenkei-explore/SKILL.md) two contrasting histories. [Explain](../tenkei-explain/SKILL.md) a law the user must approve. For a bug or a saved failure, [replay](../tenkei-replay/SKILL.md) it on the unfixed code first.

### Find unspecified behavior

List the state transitions in the code you will touch, including those a refactor should preserve. Match each one to a Quint model and a named scenario. Mark it **unspecified** if either is missing.

- **Touched by the change**. For behavior that must stay the same, specify it in layer 1, then check and replay it in layers 2 and 3 before editing the code. For behavior the change alters, model the intended result. Existing behavior may be a bug, so label a rule without an authority as a hypothesis and ask the user to confirm it.
- **Outside the change**. Do not expand the work. In the final report, name the unspecified transitions you noticed, recommend which to specify and verify first, and ask whether to proceed.

## Layers

Work from top to bottom. Layers 1 to 3 usually come before the implementation, and layer 9 comes last because it tests the tests.

| # | Layer | What to do | Not applicable when |
| --- | --- | --- | --- |
| 1 | Specification | [Write or update the Quint model](../tenkei-quint/SKILL.md). Record a command and an observation in every state. Add a named scenario for each rule, including refused commands. | The change touches no state transition and changes no behavior, as in prose, styling or build settings. A refactor qualifies only if every transition it touches is already specified. Layers 2 and 3 still run on those models. |
| 2 | Model checking | State an invariant and run native `tenkei verify <spec> --invariant <name> --max-steps <n>`. Seeded simulation with an invariant is sampling, so it does not replace this layer. | No Quint model covers the touched code and layer 1 is not applicable. |
| 3 | Model-based testing | Replay the generated histories against the real implementation with `replay`, `conform` or `quintChecks`, as described in [Quint](../tenkei-quint/SKILL.md) and [design](../tenkei-design/SKILL.md). Compare every step. | No Quint model covers the touched code and layer 1 is not applicable. |
| 4 | Property-based testing | [Plan the properties](#property-based-testing) before the implementation. Generate inputs for a pure calculation and command sequences for stateful code. Use `oracleProperty`, [histories sampled from the model](../tenkei-quint/SKILL.md), or the project's proptest or fast-check. Fix a seed for CI, explore fresh seeds locally and save each failure as a regression case. | The changed code takes no input that can vary. |
| 5 | Interleavings and I/O | Force the orders that matter: a late response, a concurrent write, a retry after an unknown result. Use `explore_queues` for gated responses, two real connections for a database, and [recorded I/O](../tenkei-replay/SKILL.md) for external calls. | The change has no concurrency, retry or external effect. |
| 6 | Static checks | Run `tenkei lint`. In Rust pass `--production <source>` and `--oracle <test>` to the native CLI, and add `--domain`, `--domain-design` and `--domain-persistence` where they apply. In Node pass the files to the npm CLI. Read the warnings too. | The change has no supported source file. |
| 7 | Proof | [Choose a proof target](../tenkei-prove/SKILL.md) for a pure Rust decision, calculation or state transition. Run at least one of Kani and Anneal on the original function. The change itself makes this layer apply, even where the linked skill calls a proof optional. | No Rust decision changed, or the changed code only performs I/O. |
| 8 | End to end | List what layers 1 to 7 [could not check](#end-to-end) and cover that here. Drive the public entry point, using a browser for a UI, with the shortest history that crosses UI, API and storage. Check the state after a reload and count external effects. | No UI, API, CLI or other running program reaches the change. A library's public function belongs to layer 3. |
| 9 | Mutation testing | Test mutants of the changed production lines, as described below. | No production line changed. |

## Property-based testing

Plan this layer with the rules, before editing. For each rule write the property, the inputs or commands to generate and what judges the result, such as a model, an invariant or a round trip. The judge must not reuse the production logic.

- **Pure calculation**. Generate inputs, including boundaries and invalid values.
- **Stateful code**. Stateful PBT is required. Generate command sequences that include refused commands, repeated IDs and retries. Run them on a fresh instance and compare the implementation with the model after every command, not only at the end. Single generated inputs do not satisfy this layer.

Layer 3 replays histories that come from the Quint model. Use this layer for inputs, values and longer sequences that those histories leave out.

Start from the [Node and Rust examples](../tenkei-design/references/properties.md). A passing run counts as **ran** only when all of these hold.

1. **The test checks its own reach**. It fails if the generated cases never reach success, refusal, retry or a boundary that matters. Use `states` in `oracleProperty`, or assert the counts. Reading them once by hand does not protect later changes.
2. **The generator covers the code's own values**. Generate every constant and limit in the changed code and the values on both sides. Random values rarely hit them. Sequences can fill the largest limit, go past it and recover.
3. **The number of cases is not reduced to save time**. Run at least the framework's default, which is 100 in fast-check and 256 in proptest, with a fixed seed in CI and a fresh one locally.
4. **The test can fail**. Break each rule once in a scratch copy and confirm that the generated cases catch it. A case written by hand for that bug does not count.

If one of these fails, fix the generator or the test. Report the seed, number of cases, longest sequence, states reached and broken rules caught. Put the values and lengths you did not generate in the **Limits** column.

## End to end

Use E2E for what the other layers cannot reach. Before writing a test, list what they left unchecked, such as real wiring and configuration, serialization, authentication, persistence, rendering and dependencies replaced by a test double. Choose histories that cross those points.

Leave branches, input ranges and orderings to layers 2 to 5 instead of repeating them here. Passing lower layers does not make this layer optional. Put anything E2E still could not check in the **Limits** column.

## Mutation testing

Cover both kinds of code. The first command alone misses code that no law owns.

- **Code that a law owns**. In Node run `tenkei verify-laws --strict --gaps`. In a Rust package with `oracle_test!` laws run native `tenkei gap --discover-laws --output <new directory>`.
- **All other changed code**. In Rust run the commands below from the workspace root of the changed package. Run `git add -N` on new files first, or the diff omits them. In JavaScript and TypeScript run StrykerJS with `--mutate` on the changed files. StrykerJS does not support Vitest browser mode, so move calculations out of UI components to test them.

```sh
git diff --relative <base> > /tmp/change.diff
cargo mutants --in-diff /tmp/change.diff -- --locked
```

Read every survivor, including the ones that CI lists without failing. Add a test for each one that changes behavior, then run that mutant again and confirm it is caught. For the rest, write why the behavior stays the same. If no valid mutant was generated, report that number instead of a pass.

When only CI can run this layer, open the pull request if the user asked for one, then read the result and deal with the survivors before calling the work done.

## Close

[Review](../tenkei-review/SKILL.md) your own oracle for violations it could miss. When someone sends findings, [evaluate them](../tenkei-evaluate-review/SKILL.md) on the original code. Run the project's complete checks after the last edit, since an earlier pass does not cover later changes.

Report one row per layer, in the user's language. Put the same table in the pull request.

| Layer | Status | Command and evidence | Limits |
| --- | --- | --- | --- |
| Model checking | ran | `tenkei verify stock.qnt --invariant safe --max-steps 10`, no violation | Orders up to 10 steps |
| Property-based testing | ran | `inventory.commands`, 200 cases each with seed 17 and a fresh seed, up to 20 commands. Reached accepted, replayed, sold-out, released and missing. Caught 4 of 4 broken rules | Up to 3 units, one caller |
| Proof | not applicable | Only TypeScript changed | |
| Mutation testing | ran | 14 mutants, 13 caught, 1 equivalent with its reason | Changed lines only |

Below the table, list the transitions that remain unspecified, with the recommended next one to specify and verify. Write "none found" if the search found none.

Do not say "verified with Tenkei" while a row is missing. If a layer is blocked, say so in the first sentence. Keep samples, bounded checks and proofs apart, and never present a passing model as evidence about the implementation.
