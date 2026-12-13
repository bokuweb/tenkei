#[path = "proof/lib.rs"]
mod policy;

fn main() {
    let mut args = std::env::args().skip(1);
    let command = args.next().unwrap();
    let stock: u32 = args.next().unwrap().parse().unwrap();
    let (remaining, accepted) = match command.as_str() {
        "start" => (1, true),
        "reserve" => {
            let accepted = policy::can_reserve(stock > 0, stock == 0);
            (stock - u32::from(accepted), accepted)
        }
        _ => panic!("unknown stock command"),
    };
    println!(r#"{{"remaining":{remaining},"accepted":{accepted}}}"#);
}
