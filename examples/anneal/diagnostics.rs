macro_rules! reservation_rule {
    ($name:ident, $prevent_duplicates:expr) => {
        pub fn $name(in_stock: bool, already_reserved: bool) -> bool {
            in_stock && (!$prevent_duplicates || !already_reserved)
        }
    };
}

reservation_rule!(can_reserve, true);

#[derive(Debug)]
pub struct SoldOut {
    pub requested: u32,
}

impl core::fmt::Display for SoldOut {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Cannot reserve {} items", self.requested)
    }
}

impl core::error::Error for SoldOut {}
