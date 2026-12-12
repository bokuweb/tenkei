mod inventory {
    pub type Available = bool;

    pub struct Stock {
        pub available: Available,
    }
}

mod catalog {
    type OnHand = super::inventory::Stock;
    pub type Allocation = OnHand;
    pub use super::orders::claim as reserve;
}

pub mod prelude {
    pub use super::catalog::*;
    pub use super::orders::{Book, Cart as Order};
}

pub mod orders {
    use super::prelude::*;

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
    use crate::warehouse::prelude::*;

    type Reservation = Order;

    impl Book for Reservation {
        #[inline(never)]
        fn eligible(&self) -> bool {
            self.allocation.available && !self.duplicate
        }
    }

    impl Reservation {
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
