pub mod orders {
    policy::reservation_rule!();
}

pub use orders::can_reserve as confirm;

pub fn reserve_online(total: u32, reserved: u32, duplicate: bool) -> bool {
    orders::can_reserve(adapter::available(total, reserved), duplicate)
}
