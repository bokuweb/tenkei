include!("reservation_refinement.rs");

#[kani::proof]
#[kani::unwind(4)]
fn relation_equivalence() {
    let state: State = kani::any();
    let owners: Model = kani::any();
    let (stock, orders) = &state;
    let [a, b] = owners;
    let reference = (a.is_none() || a != b)
        && stock.len() == 2
        && stock.get(&false) == Some(&u8::from(a.is_none()))
        && stock.get(&true) == Some(&u8::from(b.is_none()))
        && orders.len() == usize::from(a.is_some()) + usize::from(b.is_some())
        && a.is_none_or(|id| orders.contains(&id))
        && b.is_none_or(|id| orders.contains(&id));
    assert_eq!(agrees(&state, &owners), reference);
    kani::cover!(reference, "matching states");
    kani::cover!(!reference, "mismatched states");
}
