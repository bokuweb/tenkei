#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

# cargo install --locked kani-verifier --version '=0.68.0' && cargo kani setup
version=$(kani --version)
case "$version" in
    "Kani Rust Verifier 0.68.0 (standalone)"*) ;;
    *) echo "Expected standalone Kani 0.68.0, found $version" >&2; exit 1 ;;
esac

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
cp examples/kani/inventory.rs "$scratch/"
cd "$scratch"
kani inventory.rs --harness orders_match_model --output-format terse

# Simulate a store that stops recognizing duplicate orders once stock runs out.
sed 's/if \*existing == id {/if *existing == id \&\& self.remaining() > 0 {/' inventory.rs > mutant.rs
code=0
kani mutant.rs --harness orders_match_model --output-format terse \
    -Z concrete-playback --concrete-playback print > mutant.log 2>&1 || code=$?
cat mutant.log
test "$code" = 1
grep -Fq 'Failed Checks: "order status differs"' mutant.log
grep -Fq 'kani::concrete_playback_run(concrete_vals, orders_match_model)' mutant.log
echo 'Kani verified four orders over A, B, C and found a counterexample for the duplicate-order mutation.'
