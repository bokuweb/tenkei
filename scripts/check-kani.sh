#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

cargo build --locked --bin tenkei
cli=$(realpath "${CARGO_TARGET_DIR:-target}/debug/tenkei")
version=$(kani --version)
case "$version" in
    "Kani Rust Verifier 0.68.0 (standalone)"*) ;;
    *) echo "Expected standalone Kani 0.68.0, found $version" >&2; exit 1 ;;
esac

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
mkdir "$scratch/kani" "$scratch/anneal"
cp examples/anneal/lib.rs "$scratch/anneal/"
cp examples/kani/inventory.rs "$scratch/kani/"
cd "$scratch/kani"
"$cli" kani inventory.rs --harness orders_match_model
"$cli" kani inventory.rs --harness every_transition_preserves_inventory
"$cli" kani inventory.rs --harness dynamic_order_handlers
sed 's/assert!(retry.0.order(id)/assert!(retry.0.order(OrderId::B)/' inventory.rs > retry.rs
code=0
"$cli" kani retry.rs --harness dynamic_order_handlers > retry.json 2> retry.log || code=$?
cat retry.log
test "$code" = 1
grep -Fq 'Failed Checks: "retry charged twice"' retry.log
echo 'Kani rejected a retry handler that submitted the wrong order through dynamic dispatch.'
code=0
"$cli" kani inventory.rs --harness missing || code=$?
test "$code" = 2

sed 's/else if duplicate {/else if duplicate \&\& self.remaining() > 0 {/' inventory.rs > mutant.rs
code=0
"$cli" kani mutant.rs --harness every_transition_preserves_inventory || code=$?
test "$code" = 1
code=0
kani mutant.rs --harness orders_match_model --output-format terse \
    -Z concrete-playback --concrete-playback print > mutant.log 2>&1 || code=$?
cat mutant.log
test "$code" = 1
grep -Fq 'Failed Checks: "order status differs"' mutant.log
grep -Fq 'kani::concrete_playback_run(concrete_vals, orders_match_model)' mutant.log
echo 'Kani verified four orders over A, B, C and found a counterexample for the duplicate-order mutation.'
