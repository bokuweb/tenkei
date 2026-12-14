/// Match every map entry against a unique expected key and value, in any order.
#[macro_export]
macro_rules! exact_map {
    ($map:expr, $entries:expr $(,)?) => {{
        let map = &$map;
        let entries = &$entries;
        'check: {
            if map.len() != entries.len() {
                break 'check false;
            }
            for i in 0..entries.len() {
                let (key, value) = &entries[i];
                if map.get(key) != Some(value) {
                    break 'check false;
                }
                for j in 0..i {
                    if &entries[j].0 == key {
                        break 'check false;
                    }
                }
            }
            true
        }
    }};
}

/// Match exactly the present IDs in optional slots. Repeated IDs invalidate the model.
#[macro_export]
macro_rules! exact_set {
    ($set:expr, $slots:expr $(,)?) => {{
        let set = &$set;
        let slots = &$slots;
        'check: {
            let mut count = 0;
            for i in 0..slots.len() {
                if let Some(id) = &slots[i] {
                    if !set.contains(id) || slots[..i].contains(&slots[i]) {
                        break 'check false;
                    }
                    count += 1;
                }
            }
            set.len() == count
        }
    }};
}
