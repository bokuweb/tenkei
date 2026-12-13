import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { isDeepStrictEqual } from "node:util";
import { join, resolve } from "node:path";
import { runRustChecks } from "../npm/rust-checks.ts";
import { proveExpanded } from "../npm/anneal.ts";

process.chdir(join(import.meta.dirname, ".."));
const run = (cmd, args) => execFileSync(cmd, args, { stdio: "inherit" });
run("cargo", ["build", "--locked", "--bin", "tenkei"]);
const dir = mkdtempSync(join(tmpdir(), "tenkei-expanded-"));
try {
  for (const name of ["adapter", "generated", "policy", "checkout"]) {
    const path = "examples/reservation/" + name;
    cpSync(path + "/src", join(dir, name, "src"), { recursive: true });
    cpSync(path + "/Cargo.toml", join(dir, name, "Cargo.toml"));
  }
  const request = {
    tenkei: resolve(process.env.CARGO_TARGET_DIR ?? "target", "debug/tenkei"),
    manifestPath: join(dir, "generated/Cargo.toml"),
    proofDir: resolve("examples/anneal"),
    function: "orders::can_reserve",
  };
  run("cargo", ["generate-lockfile", "--offline", "--manifest-path", request.manifestPath]);
  const lib = join(dir, "generated/src/lib.rs");
  const app = readFileSync(lib, "utf8");
  writeFileSync(lib, `
    macro_rules! guard {
      ($x:expr, $y:expr) => {{
        let in_stock = false;
        $x && !$y
      }}
    }
    pub fn can_reserve(in_stock: bool, already_reserved: bool) -> bool {
      guard!(in_stock, already_reserved)
    }
  `);
  await assert.rejects(proveExpanded({ ...request, function: "can_reserve" }),
    error => error.code === 2 && error.stderr.includes("differs from Cargo MIR") && !error.stdout);
  writeFileSync(lib, app + "\npub fn can_reserve(x: bool, y: bool) -> bool { x || y }\n");
  await assert.rejects(proveExpanded({ ...request, function: "reserve_online" }),
    error => error.code === 2 && error.stderr.includes("Rust compilation failed") && !error.stdout);
  console.log("Rejected macro hygiene drift and a function that needs external calls before proof.");
  const { expansion: report, rustChecks: isolated } = await runRustChecks({
    expandedProof: { ...request, noDefaultFeatures: true, features: ["prevent-duplicates"] },
  });
  assert.deepEqual(isolated.map(row => row.subject), ["isolated_function"]);
  assert.equal(report.receipt.status, "selected_unit_verified");
  const exported = await proveExpanded({ ...request, function: "confirm" });
  assert.equal(exported.definition, "orders::can_reserve");
  assert.deepEqual(exported.receipt.scope.roots, ["can_reserve"]);
  assert.equal(exported.source, report.source);
  assert.deepEqual(report.receipt.scope.roots, ["can_reserve"]);
  assert.match(report.source, /fn can_reserve/);
  assert.match(report.mir, /^fn orders::can_reserve\(/);
  await assert.rejects(proveExpanded({ ...request, noDefaultFeatures: true }),
    error => error.code === 1 && JSON.parse(error.stdout).receipt.status === "proof_failed");
  const checkout = {
    ...request,
    manifestPath: join(dir, "checkout/Cargo.toml"),
    function: "accept",
    inlineScalar: true,
  };
  run("cargo", ["generate-lockfile", "--offline", "--manifest-path", checkout.manifestPath]);
  const linked = await proveExpanded(checkout);
  assert.equal(linked.inline_scalar, true);
  assert.equal(linked.equivalence.status, "verified");
  assert.match(linked.equivalence.harness, /subject::accept/);
  const caller = join(dir, "checkout/src/lib.rs");
  const source = readFileSync(caller, "utf8");
  writeFileSync(caller, source.replace("generated::orders::can_reserve(in_stock, duplicate)",
    "#[cfg(kani)] { return false; } generated::orders::can_reserve(in_stock, duplicate)"));
  await assert.rejects(proveExpanded(checkout), error => {
    const result = JSON.parse(error.stdout);
    return error.code === 1 && result.equivalence.status === "failed"
      && result.equivalence.scope === "bounded_comparison" && !result.receipt;
  });
  writeFileSync(caller, source);
  assert.match(linked.expanded_source, /generated::orders::can_reserve/);
  assert.match(linked.mir, /inlined generated::can_reserve/);
  assert.deepEqual(linked.receipt.scope.roots, ["accept"]);
  assert.doesNotMatch(linked.source, /generated/);
  assert.match(linked.isolated_mir, /^fn accept/);
  const failed = error => error.code === 1 && JSON.parse(error.stdout).receipt.status === "proof_failed";
  await assert.rejects(proveExpanded({ ...checkout, noDefaultFeatures: true }), failed);
  const finalize = { ...checkout, function: "finalize", inlineScalar: false, synthesize: true };
  const changedStock = { ...finalize, changed: "0.ready" };
  await assert.rejects(proveExpanded({ ...checkout, function: "finalize" }),
    error => error.code === 2 && error.stderr.includes("unsupported scalar MIR") && !error.stdout);
  const { expansion: committed, rustChecks } = await runRustChecks({ expandedProof: changedStock });
  assert.deepEqual(rustChecks.map(row => [row.backend, row.subject]), [
    ["kani", "bounded_comparison"], ["anneal", "reconstructed_decision"],
  ]);
  assert.match(rustChecks[0].detail, /finalize change to 0.ready/);
  console.table(rustChecks);
  assert.deepEqual(committed.synthesis.inputs, ["arg0", "arg1"]);
  assert.deepEqual(committed.synthesis.outcomes, [false, false, true, false]);
  assert.deepEqual(committed.receipt.scope.roots, ["finalize"]);
  assert.match(committed.synthesis.harness, /kani::cover!/);
  assert.match(committed.equivalence.harness, /subject::finalize/);
  const dependency = readFileSync(lib, "utf8");
  writeFileSync(lib, dependency.replace("*self.0 = false;", "let _ = self.0;"));
  const unchangedReturn = await proveExpanded(finalize);
  assert.deepEqual(unchangedReturn.synthesis.outcomes, committed.synthesis.outcomes);
  await assert.rejects(proveExpanded(changedStock), error => {
    const result = JSON.parse(error.stdout);
    return failed(error) && result.equivalence.status === "verified"
      && isDeepStrictEqual(result.synthesis.outcomes, [false, false, false, false]);
  });
  writeFileSync(lib, dependency);
  await assert.rejects(proveExpanded({ ...finalize, function: "reserve_online", nonzero: true }),
    error => error.code === 2 && error.stderr.includes("both outcomes reachable") && !error.stdout);
  console.log("Kani compared the original call and Drop effect separately. The reconstructed return passed the Lean proof while the missing field update failed it. Ambiguous rows stopped synthesis.");
  const online = { ...finalize, function: "reserve_online", predicates: ["arg0 > arg1", "arg2"] };
  const projected = await proveExpanded(online);
  assert.deepEqual(projected.synthesis.inputs, online.predicates);
  assert.deepEqual(projected.synthesis.prefixes, ["00", "01", "10", "11"]);
  assert.deepEqual(projected.synthesis.outcomes, [false, false, true, false]);
  assert.match(projected.equivalence.harness, /subject::reserve_online\(arg0 > arg1, arg2\)/);
  assert.match(projected.equivalence.harness, /let arg1: u32 = kani::any/);
  await assert.rejects(proveExpanded({ ...online, predicates: ["arg0 > arg1"] }),
    error => error.code === 2 && error.stderr.includes("both outcomes reachable") && !error.stdout);
  await assert.rejects(proveExpanded({ ...online, noDefaultFeatures: true }), failed);
  console.log("Kani checked the stock comparison and refused an incomplete projection. Anneal verified the reconstructed decision and rejected a disabled duplicate guard.");
  const dispatch = { ...checkout, function: "dispatch" };
  const routed = await proveExpanded(dispatch);
  assert.match(routed.mir, /ReifyFnPointer/);
  assert.deepEqual(Object.keys(routed.callees), ["checkout::check_stock", "checkout::deny"]);
  assert.deepEqual(routed.receipt.scope.roots, ["dispatch"]);
  writeFileSync(caller, source.replace("if duplicate { deny } else { check_stock }",
    "if duplicate { check_stock } else { deny }"));
  await assert.rejects(proveExpanded(dispatch), failed);
  writeFileSync(caller, source);
  console.log("The reconstructed function choice passed its Lean proof. Swapping targets failed it.");
  const policyCheck = { ...checkout, function: "policy" };
  const selected = await proveExpanded(policyCheck);
  assert.match(selected.mir, /<dyn Policy as Policy>::accept/);
  assert.deepEqual(Object.keys(selected.callees), [
    "checkout::<Available as Policy>::accept", "checkout::<Reject as Policy>::accept",
  ]);
  assert.deepEqual(selected.receipt.scope.roots, ["policy"]);
  writeFileSync(caller, source.replace("if duplicate { &Reject } else { &Available }",
    "if duplicate { &Available } else { &Reject }"));
  await assert.rejects(proveExpanded(policyCheck), failed);
  writeFileSync(caller, source + "\nimpl Available { fn accept(&self, x: bool) -> bool { !x } }\n");
  await assert.rejects(proveExpanded(policyCheck),
    error => error.code === 2 && error.stderr.includes("unsupported scalar MIR") && !error.stdout);
  writeFileSync(caller, source);
  console.log("The reconstructed trait dispatch passed its Lean proof. Swapped implementations failed it. Tenkei refused an ambiguous method.");
  const order = { ...checkout, function: "order" };
  const saved = await proveExpanded(order);
  assert.deepEqual(saved.receipt.scope.roots, ["order"]);
  assert.match(saved.mir, /Order \{ duplicate: copy _2, in_stock: copy _1 \}/);
  assert.match(saved.callees["checkout::<Order as Decision>::allowed"], /\(\*_1\)\.1: bool/);
  const gate = await proveExpanded({ ...checkout, function: "gate" });
  assert.deepEqual(gate.receipt.scope.roots, ["gate"]);
  assert.deepEqual(Object.keys(gate.callees), ["checkout::<Gate as Policy>::accept"]);
  writeFileSync(caller, source.replace("self.in_stock && !self.duplicate", "self.duplicate && !self.in_stock"));
  await assert.rejects(proveExpanded(order), failed);
  writeFileSync(caller, source.replaceAll("allowed(&self)", "allowed(&mut self)")
    .replace("let pending =", "let mut pending =")
    .replace("&dyn Decision = &pending", "&mut dyn Decision = &mut pending"));
  assert.equal((await proveExpanded(order)).source, saved.source);
  writeFileSync(caller, source);
  console.log("Lean accepted the reconstructed order and gate rules and rejected reversed field reads.");
  for (const name of ["twice", "after", "observe"]) {
    const cart = await proveExpanded({ ...checkout, function: name });
    assert.deepEqual(cart.receipt.scope.roots, [name]);
    assert.match(cart.callees["checkout::<Cart as Book>::take"], /Stock\)\.0: bool\) = const false/);
    if (name === "after") assert.ok(cart.callees["checkout::<Cart as Book>::pending"]);
  }
  writeFileSync(caller, source.replace("self.stock.ready = false;", "self.stock.ready = true;"));
  await assert.rejects(proveExpanded({ ...checkout, function: "observe" }), failed);
  writeFileSync(caller, source);
  console.log("Lean accepted the reconstructed reservation rule and rejected the missing cart update.");
  for (const [name, prefix, before, fault] of [
    ["cart_owned", "", "cart.stock.ready && !cart.duplicate", "cart.stock.ready && cart.duplicate"],
    ["cart_shared", "&", "cart.pending()", "!cart.pending()"],
    ["cart_update", "&mut ", "cart.take()", "!cart.take()"],
  ]) {
    const request = { ...checkout, function: name };
    const result = await proveExpanded(request);
    assert.deepEqual(result.receipt.scope.roots, [name]);
    assert.ok(result.equivalence.harness.includes(
      `original::${name}(${prefix}original::Cart { stock: original::Stock { ready: arg0 }, duplicate: arg1 })`));
    writeFileSync(caller, source.replace(before, fault));
    await assert.rejects(proveExpanded(request), failed);
    writeFileSync(caller, source);
  }
  const route = { ...checkout, function: "cart_route" };
  const method = await proveExpanded(route);
  assert.deepEqual(method.receipt.scope.roots, ["cart_route"]);
  assert.deepEqual(Object.keys(method.callees), [
    "checkout::<Cart as Book>::pending", "checkout::Cart::decide", "checkout::Cart::reject",
  ]);
  assert.match(method.callees["checkout::Cart::decide"], /ReifyFnPointer/);
  writeFileSync(caller, source.replace("fn reject(&self) -> bool {\n        false", "fn reject(&self) -> bool {\n        true"));
  await assert.rejects(proveExpanded(route), failed);
  writeFileSync(caller, source);
  console.log("Lean accepted the reconstructed method decisions and rejected the duplicate case.");
  const update = { ...checkout, function: "cart_update" };
  for (const [changed, write] of [
    ["0.stock.ready", "self.stock.ready = false;"],
    ["0.duplicate", "self.duplicate = true;"],
  ]) {
    const request = { ...update, changed };
    const result = await proveExpanded(request);
    assert.equal(result.changed, changed);
    assert.ok(result.equivalence.harness.includes(`(before != state.${changed.slice(2)})`));
    writeFileSync(caller, source.replace(write, ""));
    await proveExpanded(update);
    await assert.rejects(proveExpanded(request), failed);
    writeFileSync(caller, source);
  }
  for (const [name, changed] of [["cart_shared", "0.duplicate"], ["cart_update", "0.stock"],
    ["cart_update", "0.stock.missing"], ["cart_update", "1.duplicate"]]) {
    await assert.rejects(proveExpanded({ ...checkout, function: name, changed }),
      error => error.code === 2 && error.stderr.includes("--changed requires") && !error.stdout);
  }
  console.log("Lean rejected the reconstructed stock and duplicate updates even when the return rule passed.");
  const warehouse = join(dir, "checkout/src/warehouse.rs");
  const inventory = readFileSync(warehouse, "utf8");
  const entry = "warehouse::prelude::accept";
  const firstAttempt = `${entry}::<bool, { warehouse::prelude::is_retry(1) }>`;
  const selectedEntry = await proveExpanded({ ...checkout, function: firstAttempt });
  assert.ok(selectedEntry.selected_item.endsWith("::decide::<bool, false>"));
  assert.equal(selectedEntry.definition, "warehouse::inventory::decide");
  assert.deepEqual(selectedEntry.receipt.scope.roots, ["accept"]);
  assert.ok(selectedEntry.mir.includes("matches::<bool, EXPECT_DUPLICATE>"));
  assert.ok(selectedEntry.specialized_mir.includes("matches::<bool, false>"));
  assert.ok(selectedEntry.equivalence.harness.includes(`same_item(::original::${firstAttempt},`));
  assert.ok(selectedEntry.equivalence.harness.includes("selected(arg0, arg1)"));
  await assert.rejects(proveExpanded({ ...checkout, function: `${entry}::<bool, { warehouse::prelude::is_retry(1 + 1) }>` }), error => {
    const result = JSON.parse(error.stdout);
    return failed(error) && result.equivalence.status === "verified"
      && result.selected_item.endsWith("::decide::<bool, true>")
      && result.specialized_mir.includes("matches::<bool, true>") && !result.specialized_mir.includes("EXPECT_DUPLICATE");
  });
  await assert.rejects(proveExpanded({ ...checkout, function: `${entry}::<u8, false>` }),
    error => error.code === 2 && error.stderr.includes("E0277") && !error.stdout);
  await assert.rejects(proveExpanded({ ...checkout, function: `${entry}::<bool, { 1 / 0 == 0 }>` }),
    error => error.code === 2 && error.stderr.includes("E0080") && !error.stdout);
  await assert.rejects(proveExpanded({ ...checkout, function: `${entry}::<bool, { cfg!(kani) }>` }),
    error => error.code === 2 && error.stderr.includes("E0308") && !error.stdout);
  console.log("Rust evaluated both retry expressions and rejected a missing bound, division by zero and a changed Kani instantiation.");
  console.log("Kani matched both generic entry points. Lean accepted the decision for accept::<bool, false> and rejected the one for accept::<bool, true>.");
  const claim = { ...checkout, function: "warehouse::prelude::reserve", changed: "0.allocation.available" };
  const preview = { ...checkout, function: "warehouse::orders::preview" };
  const claimed = await proveExpanded(claim);
  assert.equal(claimed.definition, "warehouse::orders::claim");
  assert.ok(claimed.mir.startsWith("fn warehouse::orders::claim("));
  assert.ok(claimed.equivalence.harness.includes("original::warehouse::prelude::reserve(&mut state)"));
  assert.deepEqual(claimed.receipt.scope.roots, ["reserve"]);
  assert.deepEqual(Object.keys(claimed.callees), [
    "checkout::<bool as warehouse::inventory::FlagValue>::enabled",
    "checkout::<warehouse::orders::Cart as warehouse::orders::Book>::eligible",
    "checkout::warehouse::inventory::Stock::<bool>::can_take::<bool>",
    "checkout::warehouse::inventory::matches::<bool, false>",
    "checkout::warehouse::inventory::matches::<bool, true>",
    "checkout::warehouse::rules::<impl warehouse::orders::Cart>::take",
  ]);
  for (const expected of [true, false]) {
    const key = `checkout::warehouse::inventory::matches::<bool, ${expected}>`;
    assert.ok(claimed.callees[key].includes("const EXPECTED"));
    const helper = claimed.specializations[key];
    assert.ok(helper.includes(`const ${expected})`));
    assert.ok(helper.includes("<bool as warehouse::inventory::FlagValue>::enabled"));
  }
  assert.ok(claimed.equivalence.harness.includes("original::warehouse::prelude::Allocation { available: arg0 }"));
  const take = claimed.callees["checkout::warehouse::rules::<impl warehouse::orders::Cart>::take"];
  assert.ok(take.includes("warehouse::inventory::Stock<bool>"));
  const previewed = await proveExpanded(preview);
  assert.deepEqual(previewed.receipt.scope.roots, ["preview"]);
  assert.ok(previewed.mir.includes("warehouse::inventory::Stock::<bool>"));
  writeFileSync(warehouse, inventory.replace("self.allocation.available = false;", ""));
  await assert.rejects(proveExpanded(claim), failed);
  writeFileSync(warehouse, inventory.replace("matches::<D, false>", "matches::<D, true>"));
  await assert.rejects(proveExpanded(preview), failed);
  writeFileSync(warehouse, inventory);
  console.log("Lean verified the reconstructed warehouse rule and rejected a missing write and an inverted duplicate check.");
  const transfer = { ...checkout, function: "transfer" };
  for (const [changed, write] of [
    ["0.ready", "source.ready = false;"],
    ["1.ready", "destination.ready = true;"],
  ]) {
    const request = { ...transfer, changed };
    const result = await proveExpanded(request);
    assert.deepEqual(result.receipt.scope.roots, ["transfer"]);
    assert.deepEqual(Object.keys(result.callees), [
      "checkout::<Stock as Relocate>::relocate", "checkout::can_transfer", "checkout::move_stock",
    ]);
    writeFileSync(caller, source.replace(write, ""));
    await assert.rejects(proveExpanded(request), failed);
    writeFileSync(caller, source);
  }
  console.log("Lean checked two reconstructed transfer rules and rejected each missing write.");
  const shipment = { ...checkout, function: "ship", delta: "0.units=-1", nonzero: true };
  const shipped = await proveExpanded(shipment);
  assert.equal(shipped.delta, shipment.delta);
  assert.equal(shipped.nonzero, true);
  assert.match(shipped.equivalence.harness, /let arg0: u8 = kani::any/);
  assert.match(shipped.equivalence.harness, /subject::ship\(arg0 != 0, arg1\)/);
  const rejectedUpdate = error => {
    const result = JSON.parse(error.stdout);
    return error.code === 1 && result.equivalence.status === "failed"
      && result.equivalence.scope === "bounded_comparison" && !result.receipt
      && error.stderr.includes("assertion failed: delta ==");
  };
  for (const modified of [
    source.replace("batch.units -= 1;", "if batch.units == 1 { batch.units = 0; } else { batch.units -= 2; }"),
    source.replace("batch.units == 0 {", "batch.units == 0 { batch.units = 0;"),
    source.replace("if batch.duplicate || batch.units == 0 {", "if batch.duplicate {")
      .replace("batch.units -= 1;", "batch.units = batch.units.wrapping_sub(1);"),
  ]) {
    writeFileSync(caller, modified);
    await assert.rejects(proveExpanded(shipment), rejectedUpdate);
  }
  writeFileSync(caller, source.replace("batch.duplicate || batch.units == 0", "batch.units == 0"));
  await assert.rejects(proveExpanded(shipment), failed);
  writeFileSync(caller, source);
  for (const delta of ["0.units=-256", "0.duplicate=-1", "0.units=1.5"]) {
    await assert.rejects(proveExpanded({ ...shipment, delta }), error => error.code === 2 && !error.stdout);
  }
  console.log("Kani rejected excess shipment, writes on rejection and wraparound. Lean rejected the duplicate shipment rule.");
  writeFileSync(caller, source.replace("pub stock: Stock", "stock: Stock"));
  await assert.rejects(proveExpanded({ ...checkout, function: "cart_owned" }),
    error => error.code === 2 && error.stderr.includes("unsupported scalar MIR") && !error.stdout);
  writeFileSync(caller, source);
  for (const [name, input] of [
    ["stock_option", "if arg1 { None } else { Some(arg0) }"],
    ["stock_result", "if arg1 { Err(arg0) } else { Ok(arg0) }"],
  ]) {
    const request = { ...checkout, function: name };
    const result = await proveExpanded(request);
    assert.deepEqual(result.receipt.scope.roots, [name]);
    assert.ok(result.equivalence.harness.includes(`original::${name}(${input})`));
    writeFileSync(caller, source.replaceAll("stock.unwrap_or(false)", "stock.unwrap_or(true)"));
    await assert.rejects(proveExpanded(request), failed);
    writeFileSync(caller, source);
  }
  console.log("Lean accepted five reconstructed rules and rejected their mutations. Tenkei refused private fields before proof.");
  for (const [name, method, before, fault] of [
    ["optional", "permit", "None => false", "None => true"],
    ["checked", "check", "previous_reservations == 0", "previous_reservations != 0"],
  ]) {
    const request = { ...checkout, function: name };
    const result = await proveExpanded(request);
    assert.deepEqual(result.receipt.scope.roots, [name]);
    assert.match(result.callees[`checkout::<Warehouse as StockCheck>::${method}`], /discriminant\(_2\)/);
    writeFileSync(caller, source.replace(before, fault));
    await assert.rejects(proveExpanded(request), failed);
    writeFileSync(caller, source);
  }
  console.log("Lean checked the reconstructed Option and Result decisions and rejected changed None and Err branches.");
  for (const [name, callees, before, fault] of [
    ["via_option", ["available", "lookup"], "available(ready, duplicate).unwrap_or(false)", "available(ready, duplicate).unwrap_or(true)"],
    ["via_result", ["approve", "lookup"], "approve(ready, duplicate).unwrap_or(false)", "approve(ready, duplicate).unwrap_or(true)"],
    ["via_record", ["accept_stock", "load_stock"], "accept_stock(load_stock(ready)", "accept_stock(load_stock(!ready)"],
    ["via_count", ["reservation_count"], "reservation_count(duplicate) == 0", "reservation_count(duplicate) != 0"],
  ]) {
    const request = { ...checkout, function: name };
    const result = await proveExpanded(request);
    assert.deepEqual(result.receipt.scope.roots, [name]);
    assert.deepEqual(Object.keys(result.callees), callees.map(item => "checkout::" + item));
    writeFileSync(caller, source.replace(before, fault));
    await assert.rejects(proveExpanded(request), failed);
    writeFileSync(caller, source);
  }
  console.log("Lean checked the four reconstructed helper results and rejected both unsafe fallbacks, inverted stock and the wrong count.");
  for (const [name, counter, callees] of [
    ["all_rules", "stage < 2", ["checkout::passes"]],
    ["recursive", "visit(2,", ["checkout::passes", "checkout::visit"]],
  ]) {
    const request = { ...checkout, function: name };
    const complete = await proveExpanded(request);
    assert.deepEqual(complete.receipt.scope.roots, [name]);
    assert.deepEqual(Object.keys(complete.callees), callees);
    writeFileSync(caller, source.replace(counter, counter.replace("2", "1")));
    await assert.rejects(proveExpanded(request), failed);
    writeFileSync(caller, source.replace(counter, counter.replace("2", "64")));
    await assert.rejects(proveExpanded(request),
      error => error.code === 2 && error.stderr.includes("scalar reconstruction exceeded") && !error.stdout);
    writeFileSync(caller, source);
  }
  writeFileSync(caller, source + `
    #[inline(never)]
    fn toggle(n: u8, value: bool) -> bool {
      if n == 0 { value } else { toggle(n - 1, !value) }
    }
    pub fn deep(x: bool, y: bool) -> bool { toggle(25, x && !y) }
  `);
  await assert.rejects(proveExpanded({ ...checkout, function: "deep" }),
    error => error.code === 2 && error.stderr.includes("exceeded 24 nested calls") && !error.stdout);
  writeFileSync(caller, source);
  console.log("Lean accepted both reconstructed traversals and rejected a skipped check. Tenkei refused incomplete reconstructions.");
  const original = readFileSync(lib, "utf8");
  const externalRule = expression => original.replace("policy::reservation_rule!();",
    `#[inline(never)] pub fn can_reserve(x: bool, y: bool) -> bool { ${expression} }`);
  writeFileSync(lib, externalRule("x && !y"));
  const direct = await proveExpanded(checkout);
  assert.match(direct.mir, / = generated::can_reserve\(/);
  assert.deepEqual(Object.keys(direct.callees), ["generated::orders::can_reserve"]);
  assert.match(direct.callees["generated::orders::can_reserve"], /^fn orders::can_reserve\(/);
  assert.equal(direct.source, linked.source);
  writeFileSync(lib, externalRule("y && !x"));
  await assert.rejects(proveExpanded(checkout), failed);
  writeFileSync(lib, externalRule("std::hint::black_box(x) && !y"));
  await assert.rejects(proveExpanded(checkout),
    error => error.code === 2 && error.stderr.includes("unsupported scalar MIR") && !error.stdout);
  console.log("Lean accepted the decision reconstructed across a dependency and rejected reversed arguments. Tenkei refused an opaque operation.");
  writeFileSync(lib, original);
  const policy = join(dir, "policy/src/lib.rs");
  writeFileSync(policy, readFileSync(policy, "utf8").replace("!already_reserved", "already_reserved"));
  await assert.rejects(proveExpanded(request),
    error => error.code === 1 && JSON.parse(error.stdout).receipt.status === "proof_failed");
  await assert.rejects(proveExpanded(checkout), failed);
  console.log("Lean accepted the reconstructed checkout rule and rejected both dependency mutations.");
  console.log("Anneal proved the isolated macro output and rejected a disabled guard and a changed proc macro.");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
