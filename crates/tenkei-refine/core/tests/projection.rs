use tenkei_refine_core::{exact_map, exact_set};

use std::collections::{HashMap, HashSet};

#[test]
fn exact_keys_and_values() {
    let stock = HashMap::from([(1, 10), (2, 20)]);
    assert!(exact_map!(stock, [(2, 20), (1, 10)]));
    assert!(!exact_map!(stock, [(1, 10), (1, 10)]));
    assert!(!exact_map!(stock, [(1, 10), (2, 10)]));
    assert!(!exact_map!(stock, [(1, 10)]));
    assert!(!exact_map!(stock, [(1, 10), (3, 20)]));
}

#[test]
fn optional_ids_must_be_unique() {
    let orders = HashSet::from([1, 2]);
    assert!(exact_set!(orders, [Some(2), None, Some(1)]));
    assert!(!exact_set!(orders, [Some(1), Some(1)]));
    assert!(!exact_set!(orders, [Some(1), None]));
    assert!(!exact_set!(orders, [Some(1), Some(3)]));
    assert!(exact_set!(HashSet::<u64>::new(), [None::<u64>, None]));
}
