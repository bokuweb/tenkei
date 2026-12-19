#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
if (( $# > 1 )) || [[ ${1:-} != "" && $1 != --quick && $1 != --full ]]; then
    echo "usage: $0 [--quick|--full]" >&2
    exit 2
fi
fork=$(cd "${KANI_FORK:-../../../kani}" && pwd)
TENKEI_COMMIT=$(git rev-parse HEAD)
KANI_COMMIT=$(git -C "$fork" rev-parse HEAD)
export TENKEI_COMMIT KANI_COMMIT
work=$(mktemp -d)
echo "Results in $work"
if [[ -n ${GITHUB_OUTPUT:-} ]]; then
    echo "results=$work" >> "$GITHUB_OUTPUT"
fi
mkdir "$work"/{core,checks}
cp -R core/{Cargo.toml,Cargo.lock,src,tests} "$work/core/"
cp -R checks/{Cargo.toml,Cargo.lock,src} "$work/checks/"
cp -R fixtures "$work/"
reserve="$fork/scripts/collection-scale/reserve.rs"
export TENKEI_RESERVE_RS="$work/reserve.rs"
cp "$reserve" "$TENKEI_RESERVE_RS"
python3 evidence.py "$work" "$fork" native "" ""
if [[ ${1:-} == --quick ]]; then
    exit 0
fi

python3 evidence.py "$work" "$fork" pass "" ""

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
    python3 evidence.py "$work" "$fork" "$case_name" "$harness" "$expected"
done

if [[ ${1:-} == --full ]]; then
    sed 's/const REQUESTS: usize = 2;/const REQUESTS: usize = 8;/' "$reserve" > "$work/history.rs"
    python3 evidence.py "$work" "$fork" history "" ""
fi
