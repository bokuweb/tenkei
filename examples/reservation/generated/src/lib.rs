pub mod orders {
    policy::reservation_rule!();
}

pub use orders::can_reserve as confirm;

pub fn reserve_online(total: u32, reserved: u32, duplicate: bool) -> bool {
    orders::can_reserve(adapter::available(total, reserved), duplicate)
}

pub trait Reserve {
    fn reserve(&mut self, duplicate: bool) -> bool;
}

struct Commit<'a>(&'a mut bool);

impl Drop for Commit<'_> {
    #[inline(never)]
    fn drop(&mut self) {
        *self.0 = false;
    }
}

impl Reserve for bool {
    #[inline(never)]
    fn reserve(&mut self, duplicate: bool) -> bool {
        if !*self || duplicate {
            return false;
        }
        let _commit = Commit(self);
        true
    }
}
