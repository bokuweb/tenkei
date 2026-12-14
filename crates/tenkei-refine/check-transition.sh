#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
fork=${KANI_FORK:-../../../kani}
work=$(mktemp -d)
echo "Results in $work"
cp fixtures/{refinement,reservation_refinement,projection,relation}.rs "$fork/scripts/collection-scale/reserve.rs" "$work/"
subject="$work/relation.rs"
kani="$fork/scripts/kani"
rustc --edition 2024 --test fixtures/projection_tests.rs -o "$work/projections"
"$work/projections"
rustc --edition 2024 --test "$work/reserve.rs" -o "$work/native"
"$work/native"
"$kani" --output-format terse --harness initial_state --harness one_step --harness relation_equivalence "$subject" 2>&1 | tee "$work/pass.log"
grep -qF '6 of 6 cover properties satisfied' "$work/pass.log"
grep -qF '2 of 2 cover properties satisfied' "$work/pass.log"
grep -qF '3 successfully verified harnesses, 0 failures' "$work/pass.log"

for case_name in initial duplicate stock wrong_id weak_relation; do
    subject="$work/reservation_refinement.rs"
    cp fixtures/projection.rs "$work/"
    cp "$fork/scripts/collection-scale/reserve.rs" "$work/reserve.rs"
    cp fixtures/reservation_refinement.rs "$subject"
    harness=one_step
    case "$case_name" in
        initial)
            harness=initial_state
            sed 's/stock.insert(false, 1)/stock.insert(false, 0)/' fixtures/reservation_refinement.rs > "$subject"
            expected='initial states disagree' ;;
        duplicate)
            sed 's/if orders.contains(\&id) {/if false {/' "$fork/scripts/collection-scale/reserve.rs" > "$work/reserve.rs"
            expected='transition outputs disagree' ;;
        weak_relation)
            harness=relation_equivalence
            subject="$work/relation.rs"
            sed 's/ || slots\[\.\.i\].contains(\&slots\[i\])//' fixtures/projection.rs > "$work/projection.rs"
            expected='agrees(&state, &owners) == reference' ;;
        wrong_id)
            sed 's/orders.insert(id);/orders.insert(id ^ 1);/' "$fork/scripts/collection-scale/reserve.rs" > "$work/reserve.rs"
            expected='post-states disagree' ;;
        stock)
            sed 's/\*units -= 1;/\*units -= 0;/' "$fork/scripts/collection-scale/reserve.rs" > "$work/reserve.rs"
            expected='post-states disagree' ;;
    esac
    log="$work/$case_name.log"
    if "$kani" --output-format terse --harness "$harness" "$subject" > "$log" 2>&1; then
        echo "Missed $case_name mutation" >&2
        exit 1
    fi
    grep -F "Failed Checks: " "$log" | grep -F "$expected"
done
