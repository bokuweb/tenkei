#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
pub enum OrderId {
    A,
    B,
    C,
}

#[derive(PartialEq, Eq)]
pub enum Status {
    Accepted,
    Replayed,
    SoldOut,
}

#[derive(Default)]
pub struct Inventory {
    orders: Vec<OrderId>,
}

impl Inventory {
    pub fn order(&mut self, id: OrderId) -> Status {
        for existing in &self.orders {
            if *existing == id {
                return Status::Replayed;
            }
        }
        if self.orders.len() == 2 {
            return Status::SoldOut;
        }
        self.orders.push(id);
        Status::Accepted
    }

    pub fn remaining(&self) -> usize {
        2 - self.orders.len()
    }
}

// The order transition of examples/apps/inventory.qnt, with IDs A, B and C.
#[cfg(kani)]
#[kani::proof]
#[kani::unwind(6)]
fn orders_match_model() {
    let mut inventory = Inventory::default();
    let mut accepted = 0u8;
    let requests: [OrderId; 4] = kani::any();
    for id in requests {
        let next = accepted | (1 << id as u8);
        let expected = if next == accepted {
            Status::Replayed
        } else if next.count_ones() > 2 {
            Status::SoldOut
        } else {
            accepted = next;
            Status::Accepted
        };
        assert!(inventory.order(id) == expected, "order status differs");
        assert!(
            inventory.remaining() + accepted.count_ones() as usize == 2,
            "stock differs"
        );
    }
}

#[cfg(kani)]
#[kani::proof]
#[kani::unwind(4)]
fn every_transition_preserves_inventory() {
    let mut stock = Inventory::default();
    assert!(stock.remaining() == 2 && stock.orders.is_empty());
    let initial: [OrderId; 2] = kani::any();
    let size: usize = kani::any();
    kani::assume(size <= 2);
    kani::assume(size < 2 || initial[0] != initial[1]);
    let mut model = 0u8;
    for &existing in &initial[..size] {
        stock.orders.push(existing);
        model |= 1 << existing as u8;
    }

    let order: OrderId = kani::any();
    let next = model | (1 << order as u8);
    let expected = if model == next {
        Status::Replayed
    } else if next.count_ones() == 3 {
        Status::SoldOut
    } else {
        model = next;
        Status::Accepted
    };
    assert!(stock.order(order) == expected, "unexpected transition");
    let mut actual = 0u8;
    for &existing in &stock.orders {
        actual |= 1 << existing as u8;
    }
    assert!(actual == model, "membership changed");
    assert!(
        stock.orders.len() == model.count_ones() as usize,
        "duplicate ID"
    );
    assert!(
        stock.remaining() + model.count_ones() as usize == 2,
        "inventory mismatch"
    );
}
