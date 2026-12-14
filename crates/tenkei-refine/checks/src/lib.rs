#[cfg(any(kani, test))]
#[path = "../../fixtures/charge.rs"]
mod charge;

#[cfg(any(kani, test))]
mod reservation {
    include!(env!("TENKEI_RESERVE_RS"));
    #[cfg(kani)]
    include!("../../fixtures/relation.rs");
}

#[cfg(kani)]
#[path = "../../fixtures/charge_refinement.rs"]
mod billing;

#[cfg(test)]
mod tests {
    use super::charge::*;

    #[test]
    fn rejected_id_can_retry_and_paid_id_cannot_charge_twice() {
        let mut account: Account = Account {
            balance: 10,
            processed: Default::default(),
        };
        for (id, amount, result, balance, ids) in [
            (1, 11, Err(ChargeError::Insufficient), 10, [None, None]),
            (1, 4, Ok(Payment { id: 1, amount: 4 }), 6, [Some(1), None]),
            (1, 3, Err(ChargeError::Duplicate), 6, [Some(1), None]),
            (1, 7, Err(ChargeError::Duplicate), 6, [Some(1), None]),
            (
                2,
                6,
                Ok(Payment { id: 2, amount: 6 }),
                0,
                [Some(1), Some(2)],
            ),
        ] {
            assert_eq!(charge(&mut account, ChargeRequest { id, amount }), result);
            assert_eq!(account.balance, balance);
            assert!(tenkei_refine_core::exact_set!(account.processed, ids));
        }
    }
}
