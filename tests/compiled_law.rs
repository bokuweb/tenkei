#[path = "../examples/stock/remaining.rs"]
mod stock;

trait Inventory {
    fn remaining(&self) -> u64;
}

struct SoldOut;
impl Inventory for SoldOut {
    fn remaining(&self) -> u64 {
        stock::sold_out_remaining()
    }
}

fn read_stock(stock: &dyn Inventory) -> u64 {
    stock.remaining()
}

macro_rules! register {
    ($name:ident) => {
        tenkei::oracle_test! {
            id: "stock.empty",
            statement: "Sold-out stock reports the remaining inventory from the Quint trace.",
            authority: "npm/template/stock.qnt",
            limits: "After the last reservation.",
            owns: ["src/lib.rs#compare"],
            fn $name() {
                let trace = std::fs::read_to_string("npm/template/stock.itf.json").unwrap();
                let steps = tenkei::read_trace(&trace).unwrap();
                let remaining = &steps.last().unwrap().expected["remaining"];
                let actual = serde_json::json!({"stock": [read_stock(&SoldOut)]});
                let expected = &[serde_json::json!({"stock": [remaining]})];
                tenkei::compare("stock.empty", expected, &[actual]).unwrap();
                let diff = tenkei::compare("stock.empty", expected, &[serde_json::json!({"stock": [1]})]).unwrap_err();
                assert_eq!(diff.step, 0);
                assert_eq!(diff.path, "/stock/0");
                assert_eq!(diff.expected, Some(0.into()));
            }
        }
    };
}

register!(empty);
