mod inventory {
    pub trait Supply<const ZONE: usize> {
        type Item<DefaultStock>;
        type Flag;
    }

    pub trait Registered {}
    pub trait Tracking<const ZONE: usize> {
        type State;
    }

    pub struct Warehouse;
    impl Registered for Warehouse {}
    impl Tracking<0> for Warehouse {
        type State = bool;
    }

    pub type Available = <Warehouse as Supply<0>>::Flag;

    pub trait FlagValue {
        fn enabled(self) -> bool;
    }

    impl FlagValue for bool {
        #[inline(never)]
        fn enabled(self) -> bool {
            self
        }
    }

    #[inline(never)]
    fn matches<T: Copy + FlagValue, const EXPECTED: bool>(value: T) -> bool {
        value.enabled() == EXPECTED
    }

    pub fn decide<T: Copy + FlagValue, const EXPECT_DUPLICATE: bool>(
        available: T,
        duplicate: bool,
    ) -> bool {
        matches::<T, true>(available) && matches::<bool, EXPECT_DUPLICATE>(duplicate)
    }

    pub struct Stock<Flag> {
        pub available: Flag,
    }

    impl<Flag: Copy + FlagValue> Stock<Flag> {
        #[inline(never)]
        pub fn can_take<D: Copy + FlagValue>(&self, duplicate: D) -> bool {
            matches::<Flag, true>(self.available) && matches::<D, false>(duplicate)
        }
    }
}

mod catalog {
    use super::inventory::{Available, Stock, Supply, Warehouse};

    type OnHand<T, const ZONE: usize> = <T as Supply<ZONE>>::Item<Stock<Available>>;
    pub type Allocation = OnHand<Warehouse, 0>;
    pub use super::orders::claim as reserve;
}

pub mod prelude {
    pub use super::catalog::*;
    pub use super::inventory::decide as accept;
    pub use super::orders::{Book, Cart as Order};

    pub const fn is_retry(attempt: u8) -> bool {
        attempt > 1
    }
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
    use super::inventory::{Registered, Supply, Tracking, Warehouse};
    use crate::warehouse::prelude::*;

    impl<W: Registered> Supply<0> for W
    where
        W: Tracking<0, State = bool>,
    {
        type Item<DefaultStock> = DefaultStock;
        type Flag = <W as Tracking<0>>::State;
    }

    impl Supply<1> for Warehouse {
        type Item<DefaultStock> = u32;
        type Flag = u8;
    }

    type Reservation = Order;

    impl Book for Reservation {
        #[inline(never)]
        fn eligible(&self) -> bool {
            self.allocation.can_take(self.duplicate)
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
