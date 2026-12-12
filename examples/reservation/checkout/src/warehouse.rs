pub struct Stock {
    pub available: bool,
}

pub mod orders {
    use super::Stock as Allocation;

    pub struct Cart {
        pub allocation: Allocation,
        pub duplicate: bool,
    }

    pub trait Book {
        fn eligible(&self) -> bool;
    }

    pub fn claim(cart: &mut Cart) -> bool {
        cart.take()
    }

    pub fn preview(available: bool, duplicate: bool) -> bool {
        let cart = Cart {
            allocation: Allocation { available },
            duplicate,
        };
        let policy: &dyn Book = &cart;
        policy.eligible()
    }
}

mod rules {
    use crate::warehouse::orders::{Book, Cart as Order};

    impl Book for Order {
        #[inline(never)]
        fn eligible(&self) -> bool {
            self.allocation.available && !self.duplicate
        }
    }

    impl Order {
        #[inline(never)]
        pub fn take(&mut self) -> bool {
            if !self.eligible() {
                return false;
            }
            self.allocation.available = false;
            true
        }
    }
}
