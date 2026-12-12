use proc_macro::TokenStream;

#[proc_macro]
pub fn reservation_rule(_: TokenStream) -> TokenStream {
    r#"
        pub fn can_reserve(in_stock: bool, already_reserved: bool) -> bool {
            in_stock && (!cfg!(feature = "prevent-duplicates") || !already_reserved)
        }
    "#
    .parse()
    .unwrap()
}
