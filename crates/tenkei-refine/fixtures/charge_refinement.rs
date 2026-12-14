use crate::charge::{Account, ChargeError, ChargeRequest, Payment, Processed, charge};
use kani::collections::HashSet;
use tenkei_refine_core::{exact_set, refinement};

type State = Account<HashSet<u64, 2>>;
type Model = (u64, [Option<u64>; 2]);
type Input = (u64, u64);
type Receipt = Result<Payment, ChargeError>;

impl Processed for HashSet<u64, 2> {
    fn contains(&self, id: u64) -> bool {
        HashSet::contains(self, &id)
    }

    fn insert(&mut self, id: u64) {
        HashSet::insert(self, id);
    }
}

impl kani::Arbitrary for State {
    fn any() -> Self {
        Account {
            balance: kani::any(),
            processed: kani::any(),
        }
    }
}

fn init() -> (State, Model) {
    let balance = kani::any();
    (
        Account {
            balance,
            processed: HashSet::new(),
        },
        (balance, [None; 2]),
    )
}

fn agrees(state: &State, (balance, paid): &Model) -> bool {
    state.balance == *balance && exact_set!(state.processed, *paid)
}

fn within_capacity((balance, paid): &Model, &(id, amount): &Input) -> bool {
    paid.contains(&None) || paid.contains(&Some(id)) || amount > *balance
}

fn apply(state: &mut State, &(id, amount): &Input) -> Receipt {
    charge(state, ChargeRequest { id, amount })
}

fn predict((balance, paid): &mut Model, &(id, amount): &Input) -> Receipt {
    if paid.contains(&Some(id)) {
        kani::cover!(!paid.contains(&None), "duplicate at capacity");
        kani::cover!(amount > *balance, "duplicate before insufficient");
        return Err(ChargeError::Duplicate);
    }
    let Some(remaining) = balance.checked_sub(amount) else {
        kani::cover!(!paid.contains(&None), "insufficient at capacity");
        return Err(ChargeError::Insufficient);
    };
    kani::cover!(remaining == 0 && amount > 0, "drain balance");
    kani::cover!(amount == 0, "zero charge");
    *balance = remaining;
    let index = usize::from(paid[0].is_some());
    assert!(paid[index].is_none());
    paid[index] = Some(id);
    Ok(Payment { id, amount })
}

refinement! {
    state: State,
    model: Model,
    input: Input,
    init: init,
    agrees: agrees,
    within: within_capacity,
    apply: apply,
    predict: predict,
    unwind: 4,
}

#[kani::proof]
#[kani::unwind(4)]
fn two_ids_and_retry() {
    let mut account = Account {
        balance: kani::any::<u64>(),
        processed: HashSet::<u64, 2>::new(),
    };
    let initial = account.balance;
    let [id, other]: [u64; 2] = kani::any();
    let [amount, retry]: [u64; 2] = kani::any();
    let first = charge(&mut account, ChargeRequest { id, amount });
    if amount > initial {
        assert_eq!(first, Err(ChargeError::Insufficient));
        assert!(account.processed.is_empty());
        assert_eq!(account.balance, initial);
        assert_eq!(
            charge(
                &mut account,
                ChargeRequest {
                    id,
                    amount: initial
                }
            ),
            Ok(Payment {
                id,
                amount: initial
            })
        );
        assert_eq!(account.balance, 0);
        assert!(account.processed.contains(&id));
        kani::cover!(true, "rejected ID can be retried");
        return;
    }
    assert_eq!(first, Ok(Payment { id, amount }));
    let remaining = initial - amount;
    assert_eq!(account.balance, remaining);
    assert_eq!(
        charge(&mut account, ChargeRequest { id, amount: retry }),
        Err(ChargeError::Duplicate)
    );
    assert_eq!(account.balance, remaining);
    assert_eq!(account.processed.len(), 1);
    assert!(account.processed.contains(&id));
    kani::cover!(retry > remaining, "duplicate takes precedence");
    kani::cover!(retry == amount, "identical retry");
    kani::cover!(
        retry != amount && retry > 0 && retry <= remaining,
        "changed affordable retry"
    );

    let last = charge(
        &mut account,
        ChargeRequest {
            id: other,
            amount: remaining,
        },
    );
    if other == id {
        assert_eq!(last, Err(ChargeError::Duplicate));
        assert_eq!(account.balance, remaining);
        assert_eq!(account.processed.len(), 1);
    } else {
        assert_eq!(
            last,
            Ok(Payment {
                id: other,
                amount: remaining
            })
        );
        assert_eq!(account.balance, 0);
        assert_eq!(account.processed.len(), 2);
        kani::cover!(remaining > 0, "second ID drains balance");
    }
    assert!(account.processed.contains(&id));
    assert!(account.processed.contains(&other));
}
