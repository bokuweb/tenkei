use std::collections::HashSet;

pub trait Processed {
    fn contains(&self, id: u64) -> bool;
    fn insert(&mut self, id: u64);
}

impl<S: std::hash::BuildHasher> Processed for HashSet<u64, S> {
    fn contains(&self, id: u64) -> bool {
        HashSet::contains(self, &id)
    }

    fn insert(&mut self, id: u64) {
        HashSet::insert(self, id);
    }
}

pub struct Account<S = HashSet<u64>> {
    pub balance: u64,
    pub processed: S,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChargeRequest {
    pub id: u64,
    pub amount: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Payment {
    pub id: u64,
    pub amount: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChargeError {
    Duplicate,
    Insufficient,
}

pub fn charge<S: Processed>(
    account: &mut Account<S>,
    request: ChargeRequest,
) -> Result<Payment, ChargeError> {
    if account.processed.contains(request.id) {
        return Err(ChargeError::Duplicate);
    }
    if request.amount > account.balance {
        return Err(ChargeError::Insufficient);
    }
    account.balance -= request.amount;
    account.processed.insert(request.id);
    Ok(Payment {
        id: request.id,
        amount: request.amount,
    })
}
