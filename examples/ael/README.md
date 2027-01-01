# Bind a Tenkei law in Ael

[Ael](https://ael.sh/docs/) records what a repository promises and why, and pins those records to code and tests. It does not run tests. This example binds the Tenkei law `todo.unique_ids` to an Ael invariant and shows which tool rejects which change. Ael is optional and Tenkei does not depend on it.

[Install Ael 0.3.0](https://ael.sh/docs/quick-start) and the [build tools](../../README.md#build-and-test), then run these commands from the repository root. Set `AEL_BIN` if `ael` is not on PATH.

```sh
./scripts/build-npm.sh
node scripts/check-ael.mjs
```

The script builds a small project in a temporary directory, commits it and applies each change to its own copy. The numbers are exit codes.

| Change | `ael check` | Tenkei test | `verify-laws --base HEAD` |
| --- | --- | --- | --- |
| None | 0 | 0 | 0 |
| Accept a duplicate ID | 0 | **1** | **1** |
| Import the view from the rules | **1** | 0 | 0 |
| Make the law accept anything | **1** | 0 | **1** |
| Allow duplicates in the Quint spec | **1** | 0 | **1** |
| Weaken the law and repin it | **3** | 0 | **1** |
| Accept a duplicate of ID 9 only | 0 | 0 | 0 |

Run both tools in CI. Ael alone accepts an implementation that breaks the invariant. Tenkei alone accepts the forbidden import. Neither finds the last change, because no recorded history adds ID 9 twice. [The spec](system.k) states that limit under `unverified`.

## Write the binding

- Bind the law with `impl.file`. Ael 0.3.0 finds `test()` and `it()` by title but not `oracleProperty`, and it does not look for labels in `*.test.*` files. Any edit to the file then needs a new pin, so keep a bound law in its own file.
- Bind the saved history and the Quint spec with `impl.file` too. Ael has no language pack for Quint, so it compares the whole file.
- Copy the law's `limits` into `impl.Gap`. Nothing keeps the two in step.
- To have Ael stop edits to one guard in the implementation, put `// @ael-label <tag>` above it and bind the label under `code`.
- Ael ignores `examples/**` when it assigns owners, so the script copies the sources to `src/`. It copies [the law](todo.law.ts) to `test/todo.oracle.test.ts`.

Have a person review changes under `.ael/`. An agent can repin a weakened test, and `ael check` then exits with 3 only until someone accepts the new spec.
