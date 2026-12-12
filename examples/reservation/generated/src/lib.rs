pub mod orders {
    policy::reservation_rule!();
}

pub fn reserve_online(total: u32, reserved: u32, duplicate: bool) -> bool {
    orders::can_reserve(adapter::available(total, reserved), duplicate)
}
