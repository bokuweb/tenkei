include!("reserve.rs");
include!("refinement.rs");

type State = (Stock, Orders);
type Model = [Option<u64>; 2];
type Input = (bool, u64);

fn init() -> (State, Model) {
    let mut stock = Stock::new();
    stock.insert(false, 1);
    stock.insert(true, 1);
    ((stock, Orders::new()), [None, None])
}

fn agrees((stock, orders): &State, &[a, b]: &Model) -> bool {
    (a.is_none() || a != b)
        && stock.len() == 2
        && stock.get(&false) == Some(&u8::from(a.is_none()))
        && stock.get(&true) == Some(&u8::from(b.is_none()))
        && orders.len() == usize::from(a.is_some()) + usize::from(b.is_some())
        && a.is_none_or(|id| orders.contains(&id))
        && b.is_none_or(|id| orders.contains(&id))
}

fn apply((stock, orders): &mut State, &(sku, id): &Input) -> Outcome {
    reserve(stock, orders, sku, id)
}

fn predict(owners: &mut Model, &(sku, id): &Input) -> Outcome {
    let duplicate = owners.contains(&Some(id));
    let sold_out = owners[sku as usize].is_some();
    kani::cover!(duplicate && !sold_out, "retry on available product");
    kani::cover!(duplicate && sold_out, "duplicate takes priority");
    kani::cover!(!duplicate && sold_out, "sold out");
    if duplicate {
        return Outcome::Duplicate;
    }
    if sold_out {
        return Outcome::SoldOut;
    }
    owners[sku as usize] = Some(id);
    kani::cover!(owners.contains(&None), "first sale");
    kani::cover!(!owners.contains(&None), "last sale");
    Outcome::Accepted
}

refinement! {
    state: State,
    model: Model,
    input: Input,
    init: init,
    agrees: agrees,
    apply: apply,
    predict: predict,
    unwind: 4,
}
