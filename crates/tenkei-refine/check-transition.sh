#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
fork=$(cd "${KANI_FORK:-../../../kani}" && pwd)
work=$(mktemp -d)
echo "Results in $work"
mkdir "$work"/{core,checks}
cp -R core/{Cargo.toml,Cargo.lock,src,tests} "$work/core/"
cp -R checks/{Cargo.toml,Cargo.lock,src} "$work/checks/"
cp -R fixtures "$work/"
reserve="$fork/scripts/collection-scale/reserve.rs"
export TENKEI_RESERVE_RS="$work/reserve.rs"
cp "$reserve" "$TENKEI_RESERVE_RS"
cargo test --locked --manifest-path "$work/core/Cargo.toml"
cargo test --lib --locked --manifest-path "$work/checks/Cargo.toml"

verify() {
    "$fork/scripts/cargo-kani" kani --manifest-path "$work/checks/Cargo.toml" --lib --output-format terse "$@"
}

verify --harness initial_state --harness one_step --harness relation_equivalence \
    --harness two_ids_and_retry 2>&1 | tee "$work/pass.log"
grep -qF '6 successfully verified harnesses, 0 failures' "$work/pass.log"
test "$(grep -cF '6 of 6 cover properties satisfied' "$work/pass.log")" -eq 2
grep -qF '2 of 2 cover properties satisfied' "$work/pass.log"
grep -qF '5 of 5 cover properties satisfied' "$work/pass.log"

for case_name in initial duplicate stock wrong_id weak_relation double_debit paid_id capacity; do
    cp "$reserve" "$TENKEI_RESERVE_RS"
    cp fixtures/*.rs "$work/fixtures/"
    cp core/src/projection.rs "$work/core/src/"
    harness=reservation::one_step
    expected='post-states disagree'
    case "$case_name" in
        initial)
            harness=reservation::initial_state
            sed 's/stock.insert(false, 1)/stock.insert(false, 0)/' fixtures/reservation_refinement.rs > "$work/fixtures/reservation_refinement.rs"
            expected='initial states disagree' ;;
        duplicate)
            sed 's/if orders.contains(\&id) {/if false {/' "$reserve" > "$TENKEI_RESERVE_RS"
            expected='transition outputs disagree' ;;
        weak_relation)
            harness=reservation::relation_equivalence
            sed 's/ || slots\[\.\.i\].contains(\&slots\[i\])//' core/src/projection.rs > "$work/core/src/projection.rs"
            expected='agrees(&state, &owners) == reference' ;;
        wrong_id)
            sed 's/orders.insert(id);/orders.insert(id ^ 1);/' "$reserve" > "$TENKEI_RESERVE_RS" ;;
        stock)
            sed 's/\*units -= 1;/\*units -= 0;/' "$reserve" > "$TENKEI_RESERVE_RS" ;;
        double_debit)
            harness=billing::one_step
            sed 's/return Err(ChargeError::Duplicate);/account.balance = account.balance.saturating_sub(request.amount); return Err(ChargeError::Duplicate);/' fixtures/charge.rs > "$work/fixtures/charge.rs" ;;
        paid_id)
            harness=billing::one_step
            sed 's/processed.insert(request.id)/processed.insert(request.id ^ 1)/' fixtures/charge.rs > "$work/fixtures/charge.rs" ;;
        capacity)
            harness=billing::one_step
            sed '/within: within_capacity,/d' fixtures/charge_refinement.rs > "$work/fixtures/charge_refinement.rs"
            expected='collection model capacity exceeded' ;;
    esac
    log="$work/$case_name.log"
    if verify --exact --harness "$harness" > "$log" 2>&1; then
        echo "Missed $case_name mutation" >&2
        exit 1
    fi
    echo "$case_name"
    grep -F "Failed Checks: " "$log" | grep -F "$expected"
done
