pub fn accept(in_stock: bool, duplicate: bool) -> bool {
    generated::orders::can_reserve(in_stock, duplicate)
}

pub fn reserve_online(total: u32, reserved: u32, duplicate: bool) -> bool {
    generated::reserve_online(total, reserved, duplicate)
}
