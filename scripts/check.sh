#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

export PATH="$PWD/node_modules/.bin:$PATH"
fixture=fixtures/todo-lifecycle.itf.json
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"

./scripts/generate-fixture.sh "$scratch/regenerated.itf.json"
cmp "$fixture" "$scratch/regenerated.itf.json"
TMPDIR="$scratch" node examples/generate.ts "$scratch" 1

cargo test --locked
cargo run --locked --example queue_exploration
TMPDIR="$scratch" cargo test --locked --test quint_replay -- --ignored
cargo build --locked --bin tenkei --example todo --example campaign
sh ./scripts/check-instrument.sh
./scripts/build-wasm.sh
binary="$CARGO_TARGET_DIR/debug/examples/todo"
wasm_dir="$CARGO_TARGET_DIR/tenkei-wasm"
node --test ts/io.test.ts ts/io-websocket.test.ts ts/node-io.test.ts ts/node-channel.test.ts ts/replay.test.ts ts/campaign.test.ts ts/quint.test.ts ts/queue.test.ts ts/clock.test.ts ts/data.test.ts ts/fetch.test.ts ts/mutation.test.ts ts/node-progress.test.ts ts/node-clock.test.ts ts/observation.test.ts ts/probe.test.ts ts/config.test.ts ts/esm-comparison-transform.test.ts ts/esm-instrumentation.test.ts ts/esm-descendant-plan.test.ts ts/node-input-preload.test.ts ts/node-runtime-cache.test.ts

replay_both() {
  "$binary" "$1"
  node examples/replay.ts "$1" "$wasm_dir"
}

replay_both "$fixture"
node examples/todo-call-budget.ts "$wasm_dir" > "$scratch/runtime-call-wasm-pure.json"
node examples/todo-call-budget.ts "$wasm_dir" --test-scope > "$scratch/runtime-call-shared-wasm.json"
node --input-type=module - "$scratch/runtime-call-shared-wasm.json" "$fixture" <<'JS'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const { completed, cut } = JSON.parse(readFileSync(process.argv[2], "utf8"));
const trace = JSON.parse(readFileSync(process.argv[3], "utf8"));
const steps = trace.states.length;
assert.equal(completed.sites["todo.replay.dispatch"].evaluations, steps);
assert.equal(completed.sites["todo.replay.advance"].infections, 1);
assert.equal(cut.key.route.id, "todo-lifecycle-retry");
assert.equal(cut.limit, steps * 2);
assert.equal(cut.evaluations, cut.limit + 1);
assert.equal(cut.selected_infections, 1);
JS
node examples/todo-aggregate-work.ts "$wasm_dir"
(
  unset TENKEI_TODO_PATH TENKEI_TODO_PROPERTY TENKEI_TODO_UNIT
  TENKEI_TODO_SEED=7 TENKEI_TODO_RUNS_MULTIPLIER=2 "$binary" --sample
) > "$scratch/todo-sample.txt"
grep -Fx 'Compared 8 Todo histories at Quint seed 7.' "$scratch/todo-sample.txt"
node examples/campaign.ts "$fixture" "$wasm_dir"
"$CARGO_TARGET_DIR/debug/examples/campaign" "$fixture" "$scratch/replay.json"
"$CARGO_TARGET_DIR/debug/examples/campaign" --replay "$scratch/replay.json" > "$scratch/replayed.json"
node examples/quint-campaign.ts "$wasm_dir" "$fixture" "$scratch/wasm-replay.json"
node examples/quint-campaign.ts "$wasm_dir" --replay "$scratch/replay.json" > "$scratch/wasm-replayed.json"
"$CARGO_TARGET_DIR/debug/examples/campaign" --replay "$scratch/wasm-replay.json" > "$scratch/native-replayed-wasm.json"
replay_cli="$CARGO_TARGET_DIR/debug/tenkei"
campaign_driver="$CARGO_TARGET_DIR/debug/examples/campaign"
"$replay_cli" runtime-gap --site todo.duplicate.skip --output "$scratch/runtime-rust" -- \
  "$binary" --runtime > "$scratch/runtime-rust.json"
"$replay_cli" runtime-gap --site todo.duplicate.skip --output "$scratch/runtime-wasm" -- \
  node examples/todo-runtime.ts "$wasm_dir" > "$scratch/runtime-wasm.json"
for descendant in child-process worker worker-stream esm-child esm-worker preload-child preload-worker; do
  "$replay_cli" runtime-gap --site todo.duplicate.skip --output "$scratch/runtime-$descendant" -- \
    node examples/todo-runtime.ts "$wasm_dir" "--$descendant" > "$scratch/runtime-$descendant.json"
done
node --input-type=module - "$scratch" <<'JS'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const scratch = process.argv[2];
const read = (directory, file) => JSON.parse(readFileSync(`${scratch}/runtime-${directory}/${file}`, "utf8"));
for (const mode of ["child-process", "worker", "worker-stream"]) {
  for (const run of ["clean", "clean-repeat", "mutant-1"]) {
    const local = read("wasm", `${run}/runtime.ndjson`);
    const { clocked, ...merged } = read(mode, `${run}/runtime.ndjson`);
    assert.equal(clocked, true);
    assert.deepEqual(merged, local);
  }
  const remote = read(mode, "report.json");
  assert.equal(remote.verdict, "passed");
  assert.deepEqual(remote.mutants, read("wasm", "report.json").mutants);
}
for (const mode of ["esm-child", "esm-worker", "preload-child", "preload-worker"]) {
  for (const run of ["clean", "clean-repeat", "mutant-1"]) {
    const local = read("wasm", `${run}/runtime.ndjson`);
    const remote = read(mode, `${run}/runtime.ndjson`);
    assert.equal(remote.clocked, true);
    assert.deepEqual(remote.observation, local.observation);
    assert.equal(remote.active, run === "mutant-1" ? "todo.duplicate.skip" : null);
    assert.deepEqual(remote.sites, {
      "todo.duplicate.skip": {
        evaluations: 1,
        infections: 1,
        original_true: 1,
      },
    });
  }
  const report = read(mode, "report.json");
  assert.equal(report.verdict, "passed");
  assert.equal(report.mutants[0].verdict, "caught");
  assert.deepEqual(report.mutants[0].evidence[0].witness, read("wasm", "report.json").mutants[0].evidence[0].witness);
}
console.log("Todo child processes and Workers agree on the observations and report comparison counts.");
JS
for mode in preload-child preload-worker; do
  "$replay_cli" runtime-gap --site todo.add.done --site todo.toggle.done --output "$scratch/completion-$mode" -- \
    node examples/todo-runtime.ts "$wasm_dir" "--$mode" --completion-sites > "$scratch/completion-$mode.json"
  "$replay_cli" runtime-gap --site todo.duplicate.fallback --output "$scratch/logical-$mode" -- \
    node examples/todo-runtime.ts "$wasm_dir" "--$mode" --logical-site > "$scratch/logical-$mode.json"
done
node --input-type=module - "$scratch" <<'JS'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

for (const mode of ["preload-child", "preload-worker"]) {
  const report = JSON.parse(readFileSync(`${process.argv[2]}/completion-${mode}/report.json`, "utf8"));
  assert.equal(report.verdict, "passed");
  assert.deepEqual(report.mutants.map(({ verdict, evidence }) => ({ verdict, witness: evidence[0].witness })), [
    { verdict: "caught", witness: { law: "todo.completion", checkpoint: "1", path: "/todos/0/done" } },
    { verdict: "caught", witness: { law: "todo.completion", checkpoint: "2", path: "/todos/0/done" } },
  ]);
  const logical = JSON.parse(readFileSync(`${process.argv[2]}/logical-${mode}/report.json`, "utf8"));
  assert.equal(logical.verdict, "passed");
  assert.equal(logical.mutants[0].verdict, "caught");
  assert.deepEqual(logical.mutants[0].evidence[0].witness, {
    law: "todo.unique_ids", checkpoint: "3", path: "/status",
  });
  const counts = JSON.parse(readFileSync(`${process.argv[2]}/logical-${mode}/mutant-1/runtime.ndjson`, "utf8"));
  assert.deepEqual(counts.sites["todo.duplicate.fallback"], { evaluations: 2, infections: 2, original_true: 0 });
}
console.log("Todo catches Boolean, negation, and logical mutations in the child and Worker.");
JS
input_directory="$scratch/todo-inputs"
node_executable=$(node -p 'process.execPath')
mkdir "$input_directory"
input_trace="$input_directory/todo-input.itf.json"
cp "$fixture" "$input_trace"
for mode in preload-child preload-worker; do
  TENKEI_TODO_RUNTIME_TRACE="$input_directory" \
    "$replay_cli" runtime-gap --node-inputs ts/node-input-preload.ts --node-cache "$scratch/todo-node-cache" \
    --site todo.duplicate.skip --output "$scratch/inputs-$mode" -- \
    "$node_executable" examples/todo-runtime.ts "$wasm_dir" "--$mode" \
    > "$scratch/inputs-$mode.json"
  TENKEI_TODO_RUNTIME_TRACE="$input_directory" \
    "$replay_cli" node-inputs "$scratch/inputs-$mode/clean/node-inputs.ndjson" > "$scratch/inputs-$mode-stable.json"
  input_status=0
  TENKEI_TODO_RUNTIME_TRACE="$input_trace" \
    "$replay_cli" node-inputs "$scratch/inputs-$mode/clean/node-inputs.ndjson" \
    > "$scratch/inputs-$mode-env.json" || input_status=$?
  test "$input_status" -eq 1
done
TENKEI_TODO_RUNTIME_TRACE="$input_directory" \
  "$replay_cli" runtime-gap --node-inputs ts/node-input-preload.ts --node-cache "$scratch/todo-node-cache" \
  --site todo.duplicate.skip --output "$scratch/inputs-reused" -- \
  "$node_executable" examples/todo-runtime.ts "$wasm_dir" --preload-worker > "$scratch/inputs-reused.json"
TENKEI_TODO_RUNTIME_TRACE="$input_directory" \
  "$replay_cli" runtime-gap --node-inputs ts/node-input-preload.ts --node-cache "$scratch/todo-node-cache" \
  --audit-reuse --site todo.duplicate.skip --output "$scratch/inputs-audited" -- \
  "$node_executable" examples/todo-runtime.ts "$wasm_dir" --preload-worker > "$scratch/inputs-audited.json"
printf '\n' >> "$input_trace"
for mode in preload-child preload-worker; do
  input_status=0
  TENKEI_TODO_RUNTIME_TRACE="$input_directory" \
    "$replay_cli" node-inputs "$scratch/inputs-$mode/clean/node-inputs.ndjson" \
    > "$scratch/inputs-$mode-changed.json" || input_status=$?
  test "$input_status" -eq 1
done
TENKEI_TODO_RUNTIME_TRACE="$input_directory" \
  "$replay_cli" runtime-gap --node-inputs ts/node-input-preload.ts --node-cache "$scratch/todo-node-cache" \
  --site todo.duplicate.skip --output "$scratch/inputs-stream-updated" -- \
  "$node_executable" examples/todo-runtime.ts "$wasm_dir" --preload-worker > "$scratch/inputs-stream-updated.json"
cp "$fixture" "$input_trace"
cp "$fixture" "$input_directory/another.itf.json"
for mode in preload-child preload-worker; do
  input_status=0
  TENKEI_TODO_RUNTIME_TRACE="$input_directory" \
    "$replay_cli" node-inputs "$scratch/inputs-$mode/clean/node-inputs.ndjson" \
    > "$scratch/inputs-$mode-added.json" || input_status=$?
  test "$input_status" -eq 1
done
node --input-type=module - "$scratch" "$input_trace" "$input_directory" <<'JS'
import assert from "node:assert/strict";
import { readFileSync, realpathSync } from "node:fs";

const [scratch, trace, directory] = process.argv.slice(2);
const read = (path) => JSON.parse(readFileSync(`${scratch}/${path}`, "utf8"));
const reused = read("inputs-reused/report.json");
assert.deepEqual(reused.baseline.map(({ cache }) => cache), ["hit", "hit"]);
assert.equal(reused.mutants[0].run.cache, "hit");
assert.equal(reused.mutants[0].verdict, "caught");
assert.deepEqual(reused.mutants[0].evidence, read("inputs-preload-worker/report.json").mutants[0].evidence);
const updated = read("inputs-stream-updated/report.json");
assert.deepEqual(updated.baseline.map(({ cache }) => cache), ["miss", "miss"]);
assert.equal(updated.mutants[0].run.cache, "miss");
assert.deepEqual(updated.mutants[0].evidence, reused.mutants[0].evidence);
const audited = read("inputs-audited/report.json");
assert.equal(audited.verdict, reused.verdict);
assert.deepEqual(audited.mutants[0].evidence, reused.mutants[0].evidence);
for (const run of [...audited.baseline, audited.mutants[0].run]) {
  assert.equal(run.cache, "audited");
  assert.equal(run.cache_audit.outcome, "matched");
  const previous = readFileSync(`${scratch}/inputs-audited/${run.cache_audit.cached_directory}/runtime.ndjson`, "utf8");
  const fresh = readFileSync(`${scratch}/inputs-audited/${run.directory}/runtime.ndjson`, "utf8");
  assert.equal(previous, fresh);
}
for (const mode of ["preload-child", "preload-worker"]) {
  const report = read(`inputs-${mode}/report.json`);
  assert.equal(report.verdict, "passed");
  assert.equal(report.mutants[0].verdict, "caught");
  const stable = read(`inputs-${mode}-stable.json`);
  assert.equal(stable.status, "stable");
  assert.ok(stable.tracked >= 2);
  assert.deepEqual(report.baseline[0].node_inputs, stable);
  assert.equal(report.baseline[1].node_inputs.status, "stable");
  assert.equal(report.mutants[0].run.node_inputs.status, "stable");
  assert.deepEqual(read(`inputs-${mode}-env.json`).changes, ["env:TENKEI_TODO_RUNTIME_TRACE"]);
  assert.deepEqual(read(`inputs-${mode}-changed.json`).changes.map((path) => realpathSync(path)), [realpathSync(trace)]);
  assert.deepEqual(read(`inputs-${mode}-added.json`).changes.map((path) => realpathSync(path)), [realpathSync(directory)]);
  const journal = readFileSync(`${scratch}/inputs-${mode}/clean/node-inputs.ndjson`, "utf8")
    .trimEnd().split("\n").map((line) => JSON.parse(line));
  assert.ok(journal.some(({ kind, source, path }) => kind === "read" && source === undefined && path === trace));
  const root = journal.find(({ kind }) => kind === "begin");
  assert.ok(journal.some(({ kind, path, pid, thread }) => kind === "read" &&
    path.endsWith("todo-replay-child.ts") && (pid !== root.pid || thread !== root.thread)));
}
console.log("Node input evidence follows the Todo child and Worker and expires after environment, Quint ITF or directory changes.");
JS
for mode in child-loop child-chain; do
  child_status=0
  "$replay_cli" runtime-gap --site todo.replay.advance --timeout-ms 5000 --output "$scratch/runtime-$mode" -- \
    node examples/todo-runtime.ts "$wasm_dir" "--$mode" > "$scratch/runtime-$mode.json" || child_status=$?
  test "$child_status" -eq 1
done
node --input-type=module - "$scratch/runtime-child-loop/report.json" "$scratch/runtime-child-chain/report.json" <<'JS'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

for (const [path, infections] of [[process.argv[2], 100_000], [process.argv[3], 99_998]]) {
  const report = JSON.parse(readFileSync(path, "utf8"));
  const mutant = report.mutants[0];
  assert.equal(mutant.verdict, "survived");
  assert.equal(mutant.run.exit_code, 87);
  assert.equal(mutant.unjudged_call_cut.reason, "clocked_baseline");
  assert.equal(mutant.unjudged_call_cut.cut.limit, 100_000);
  assert.equal(mutant.unjudged_call_cut.cut.evaluations, 100_001);
  assert.equal(mutant.unjudged_call_cut.cut.selected_infections, infections);
}
console.log("Todo child and grandchild cutoffs reached the root with their clock metadata.");
JS
"$replay_cli" runtime-gap --site todo.replay.advance --timeout-ms 5000 --output "$scratch/runtime-call-wasm" -- \
  node examples/todo-call-budget.ts "$wasm_dir" --runtime-gap > "$scratch/runtime-call-wasm.json"
"$replay_cli" runtime-gap --site todo.replay.advance --timeout-ms 5000 --output "$scratch/runtime-clock-after" -- \
  node examples/todo-call-budget.ts "$wasm_dir" --runtime-gap after-cut > "$scratch/runtime-clock-after.json"
clock_status=0
"$replay_cli" runtime-gap --site todo.replay.advance --timeout-ms 5000 --output "$scratch/runtime-clock-before" -- \
  node examples/todo-call-budget.ts "$wasm_dir" --runtime-gap before-cut > "$scratch/runtime-clock-before.json" || clock_status=$?
test "$clock_status" -eq 1
clock_status=0
"$replay_cli" runtime-gap --site todo.replay.advance --timeout-ms 5000 --output "$scratch/runtime-clock-clean" -- \
  node examples/todo-call-budget.ts "$wasm_dir" --runtime-gap clean-clock > "$scratch/runtime-clock-clean.json" || clock_status=$?
test "$clock_status" -eq 1
native_status=0
"$replay_cli" runtime-gap --site todo.replay.advance --timeout-ms 5000 --output "$scratch/runtime-native-setup" -- \
  node examples/todo-call-budget.ts "$wasm_dir" --runtime-gap native-setup > "$scratch/runtime-native-setup.json" || native_status=$?
test "$native_status" -eq 1
"$replay_cli" runtime-gap --site todo.toggle.deliver --timeout-ms 5000 --output "$scratch/runtime-progress" -- \
  node examples/todo-progress.ts "$wasm_dir" > "$scratch/runtime-progress.json"
cmp "$scratch/runtime-rust/report.json" "$scratch/runtime-wasm/report.json"
for run in clean clean-repeat mutant-1; do
  cmp "$scratch/runtime-rust/$run/runtime.ndjson" "$scratch/runtime-wasm/$run/runtime.ndjson"
done
node --input-type=module - "$scratch/runtime-rust/report.json" \
  "$scratch/runtime-call-wasm/report.json" "$scratch/runtime-call-wasm-pure.json" \
  "$scratch/runtime-progress/report.json" "$scratch/runtime-clock-before/report.json" \
  "$scratch/runtime-clock-after/report.json" "$scratch/runtime-clock-clean" \
  "$scratch/runtime-native-setup" <<'JS'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const report = JSON.parse(readFileSync(process.argv[2], "utf8"));
assert.equal(report.verdict, "passed");
assert.deepEqual(report.baseline.map(({ status }) => status), ["passed", "passed"]);
const [mutant] = report.mutants;
assert.equal(mutant.site, "todo.duplicate.skip");
assert.equal(mutant.verdict, "caught");
assert.deepEqual(mutant.evidence[0].witness, {
  law: "todo.unique_ids",
  checkpoint: "3",
  path: "/status",
});
console.log("Rust and TypeScript + Wasm agree on the Todo runtime mutation and its evidence.");
const cutoffReport = JSON.parse(readFileSync(process.argv[3], "utf8"));
const cutoff = JSON.parse(readFileSync(process.argv[4], "utf8"));
assert.equal(cutoffReport.verdict, "passed");
assert.equal(cutoffReport.mutants[0].verdict, "caught");
assert.equal(cutoffReport.mutants[0].run.exit_code, 87);
assert.deepEqual(cutoffReport.mutants[0].call_cut, cutoff);
const clockBefore = JSON.parse(readFileSync(process.argv[6], "utf8")).mutants[0];
assert.equal(clockBefore.verdict, "survived");
assert.equal(clockBefore.run.exit_code, 87);
assert.equal(clockBefore.clocked_call_cut, true);
assert.equal(clockBefore.call_cut, undefined);
assert.deepEqual(clockBefore.unjudged_call_cut, { reason: "clocked_execution", cut: cutoff });
const clockAfter = JSON.parse(readFileSync(process.argv[7], "utf8")).mutants[0];
assert.equal(clockAfter.verdict, "caught");
assert.deepEqual(clockAfter.call_cut, cutoff);
const clockCleanDir = process.argv[8];
const clockClean = JSON.parse(readFileSync(`${clockCleanDir}/report.json`, "utf8")).mutants[0];
for (const run of ["clean", "clean-repeat"]) {
  const evidence = JSON.parse(readFileSync(`${clockCleanDir}/${run}/runtime.ndjson`, "utf8"));
  assert.equal(evidence.clocked, true);
}
const clockCleanReceipt = JSON.parse(readFileSync(`${clockCleanDir}/mutant-1/runtime-call-cut.ndjson`, "utf8"));
assert.equal(clockCleanReceipt.clocked, undefined);
assert.equal(clockClean.run.exit_code, 87);
assert.equal(clockClean.verdict, "survived");
assert.equal(clockClean.call_cut, undefined);
assert.deepEqual(clockClean.unjudged_call_cut, { reason: "clocked_baseline", cut: cutoff });
const nativeSetupDir = process.argv[9];
const nativeSetup = JSON.parse(readFileSync(`${nativeSetupDir}/report.json`, "utf8")).mutants[0];
assert.equal(nativeSetup.run.exit_code, 87);
assert.equal(nativeSetup.verdict, "survived");
assert.deepEqual(nativeSetup.unjudged_call_cut, { reason: "clocked_baseline", cut: cutoff });
const nativeSetupReceipt = JSON.parse(readFileSync(`${nativeSetupDir}/mutant-1/runtime-call-cut.ndjson`, "utf8"));
assert.equal(nativeSetupReceipt.clocked, true);
console.log("The native runner and Wasm agree on the Todo replay cutoff and its clock snapshot.");
const progressReport = JSON.parse(readFileSync(process.argv[5], "utf8"));
const progress = progressReport.mutants[0];
assert.equal(progressReport.verdict, "passed");
assert.equal(progress.verdict, "caught");
assert.equal(progress.run.exit_code, 88);
assert.equal(progress.progress_cut.key.law, "todo.async_delivery");
assert.equal(progress.progress_cut.active_site, "todo.toggle.deliver");
assert.ok(progress.progress_cut.idle_ms >= 500);
assert.equal(progress.progress_cut.selected_infections, 1);
console.log("The native runner caught the missing Todo delivery using the Node progress receipt.");
JS
"$replay_cli" replay --artifact "$scratch/wasm-replay.json" --test todo.lifecycle -- \
  "$campaign_driver" --guarded > "$scratch/guarded-pass.json"
guard_status=0
"$replay_cli" replay --artifact "$scratch/replay.json" --test todo.lifecycle --history original -- \
  "$campaign_driver" --guarded --allow-duplicate > "$scratch/guarded-failure.json" || guard_status=$?
test "$guard_status" -eq 1
guard_status=0
"$replay_cli" replay --artifact "$scratch/replay.json" --test todo.lifecycle -- \
  sh -c 'exit 0' 2> "$scratch/guarded-unused.log" || guard_status=$?
test "$guard_status" -eq 2
guard_status=0
"$replay_cli" replay --artifact "$scratch/replay.json" --test todo.lifecycle --timeout-ms 80 -- \
  sh -c 'sleep 10' 2> "$scratch/guarded-timeout.log" || guard_status=$?
test "$guard_status" -eq 2
grep -q 'exceeded its 80ms deadline' "$scratch/guarded-timeout.log"
node --input-type=module - "$scratch/replay.json" "$scratch/unplanned.json" <<'JS'
import { readFileSync, writeFileSync } from "node:fs";
const [source, output] = process.argv.slice(2);
const artifact = JSON.parse(readFileSync(source, "utf8"));
artifact.witness.checkpoint = "unplanned";
writeFileSync(output, JSON.stringify(artifact));
JS
guard_status=0
"$replay_cli" replay --artifact "$scratch/unplanned.json" --test todo.lifecycle -- \
  "$campaign_driver" --guarded > "$scratch/guarded-unplanned.json" || guard_status=$?
test "$guard_status" -eq 2
for trace in "$scratch"/run*.itf.json; do
  replay_both "$trace"
done

check_fault() {
  label=$1
  shift
  status=0
  "$@" >"$scratch/$label.stdout" 2>"$scratch/$label.json" || status=$?
  if [ "$status" -ne 1 ]; then
    cat "$scratch/$label.json" >&2
    printf '%s\n' "Expected a comparison failure from $label, got exit $status." >&2
    exit 1
  fi
}

check_fault rust "$binary" "$fixture" --allow-duplicate
check_fault typescript node examples/replay.ts "$fixture" "$wasm_dir" --allow-duplicate
node --input-type=module - "$scratch/rust.json" "$scratch/typescript.json" "$scratch/replay.json" "$scratch/replayed.json" \
  "$scratch/wasm-replay.json" "$scratch/wasm-replayed.json" "$scratch/native-replayed-wasm.json" \
  "$scratch/guarded-pass.json" "$scratch/guarded-failure.json" "$scratch/guarded-unplanned.json" <<'JS'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const [rust, typescript, artifact, replayed, wasmArtifact, wasmReplayed, nativeReplayedWasm, guardPass, guardFailure, guardUnplanned] = process.argv.slice(2).map((file) =>
  JSON.parse(readFileSync(file, "utf8")),
);
assert.deepEqual(rust, {
  law: "todo.unique_ids",
  step: 3,
  path: "/status",
  expected: "duplicate",
  actual: "added",
});
assert.deepEqual(typescript, rust);
assert.equal(artifact.witness.checkpoint, "duplicate.add");
assert.ok(artifact.reduced.commands.length < artifact.original.commands.length);
assert.deepEqual(replayed, { ...rust, step: 2 });
assert.deepEqual(wasmArtifact, artifact);
assert.deepEqual(wasmReplayed, replayed);
assert.deepEqual(nativeReplayedWasm, replayed);
assert.equal(guardPass.selection, "reduced");
assert.equal(guardPass.commands, artifact.reduced.commands.length);
assert.equal(guardPass.requested_path, artifact.witness.path);
assert.deepEqual(guardPass.verdict, { kind: "passed" });
assert.equal(guardFailure.selection, "original");
assert.equal(guardFailure.commands, artifact.original.commands.length);
assert.deepEqual(guardFailure.verdict, {
  kind: "violation", detail: { checkpoint: artifact.witness.checkpoint, mismatch: rust },
});
assert.equal(guardUnplanned.verdict.kind, "execution_error");
assert.match(guardUnplanned.verdict.detail.detail.message, /did not plan checkpoint "unplanned"/);
console.log("Rust and TypeScript + Wasm reject the duplicate Todo at step 3.");
JS

./scripts/check-playbook.sh "$@"
node examples/apps/check.ts
