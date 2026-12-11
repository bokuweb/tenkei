# Tenkei

Tenkei replays one Quint trace against two in-memory Playbook implementations, one in Rust and one in TypeScript. It checks that an actor who loses write access cannot replay a previously accepted save.

After the initial state, [the fixture](fixtures/playbook-revoked-replay.itf.json) contains three steps.

| Step | Command | Expected status | Receipt revision | Saved revision and version | Audit events |
| --- | --- | --- | --- | --- | --- |
| 1 | Save an edit | `200` | `2` | `2`, `2` | `1` |
| 2 | Revoke write access through the test driver | `204` | None | `2`, `2` | `1` |
| 3 | Resend the same save | `403 FORBIDDEN` | None | `2`, `2` | `1` |

## Run the check

Use Quint 0.33.1, Node.js 24 or newer, and Cargo. Run the check from the repository root.

```sh
./scripts/check.sh
```

The script regenerates the ITF and compares it with the checked-in fixture. Both drivers also replay a trace that verifies the original receipt is returned after a later save when access is granted. The script then enables a deliberate fault in each implementation. Both must report the same mismatch on step 3 with expected `403` and actual `200`.

After editing [the Quint spec](specs/playbook.qnt), regenerate the shared fixture with `./scripts/generate-fixture.sh`. The script removes Quint's timestamp and generated description so repeated generation produces the same bytes.

## Reuse the comparator

Each driver reads the commands and expected observations from the ITF. It sends the commands to its own Playbook implementation and measures the response, saved head, and audit count after each step. The comparison includes the initial state as step 0.

Rust calls the pure comparison function in-process. TypeScript sends the expected and actual observation arrays as JSON to the same Rust comparator over stdin. A later Wasm wrapper can expose that comparison function to TypeScript with the same input and mismatch fields. The current PoC uses local stand-ins for LAWGUE and runs the comparator as a native binary.
