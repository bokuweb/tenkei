pub fn can_reserve(in_stock: bool, already_reserved: bool) -> bool {
    in_stock && !already_reserved
}
