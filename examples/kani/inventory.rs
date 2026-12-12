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
