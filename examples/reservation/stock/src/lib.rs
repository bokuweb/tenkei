#[cfg(feature = "online")]
pub fn reserve_online(total: u32, reserved: u32, already_reserved: bool) -> bool {
    can_reserve(adapter::available(total, reserved), already_reserved)
}

pub fn can_reserve(in_stock: bool, already_reserved: bool) -> bool {
    in_stock && (!cfg!(feature = "prevent-duplicates") || !already_reserved)
}

#[cfg(all(kani, feature = "online"))]
#[kani::proof]
fn online_orders() {
    let total: u32 = kani::any();
    let reserved: u32 = kani::any();
    let duplicate: bool = kani::any();
    let expected = u64::from(reserved) + 1 <= u64::from(total) && !duplicate;
    assert!(
        reserve_online(total, reserved, duplicate) == expected,
        "online order violates capacity or uniqueness"
    );
}
