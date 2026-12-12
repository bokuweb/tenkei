pub fn accept(in_stock: bool, duplicate: bool) -> bool {
    generated::orders::can_reserve(in_stock, duplicate)
}

pub fn reserve_online(total: u32, reserved: u32, duplicate: bool) -> bool {
    generated::reserve_online(total, reserved, duplicate)
}

#[inline(never)]
fn deny(_: bool) -> bool {
    false
}

#[inline(never)]
fn check_stock(in_stock: bool) -> bool {
    in_stock
}

pub fn dispatch(in_stock: bool, duplicate: bool) -> bool {
    let rule: fn(bool) -> bool = if duplicate { deny } else { check_stock };
    rule(in_stock)
}

trait Policy {
    fn accept(&self, in_stock: bool) -> bool;
}

struct Reject;
struct Available;

impl Policy for Reject {
    fn accept(&self, _: bool) -> bool {
        false
    }
}

impl Policy for Available {
    fn accept(&self, in_stock: bool) -> bool {
        in_stock
    }
}

pub fn policy(in_stock: bool, duplicate: bool) -> bool {
    let rule: &dyn Policy = if duplicate { &Reject } else { &Available };
    rule.accept(in_stock)
}
