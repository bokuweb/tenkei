mod inventory {
    pub trait Supply {
        type Item;
        type Flag;
    }

    pub struct Warehouse;
    pub type Available = <Warehouse as Supply>::Flag;

    pub struct Stock {
        pub available: Available,
    }
}

mod catalog {
    use super::inventory::{Supply, Warehouse};

    type OnHand<T> = <T as Supply>::Item;
    pub type Allocation = OnHand<Warehouse>;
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

    use super::inventory::{Stock, Supply, Warehouse};

    impl Supply for Warehouse {
        type Item = Stock;
        type Flag = bool;
    }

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
