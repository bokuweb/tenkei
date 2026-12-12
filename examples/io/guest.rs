#[path = "../kani/inventory.rs"]
mod inventory;

use inventory::{Inventory, OrderId, Status};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Seek, Write},
    net::TcpStream,
    process::Command,
    time::SystemTime,
};

fn order_id(id: &str) -> OrderId {
    match id {
        "A" => OrderId::A,
        "B" => OrderId::B,
        "C" => OrderId::C,
        _ => panic!("unexpected order ID"),
    }
}

fn main() {
    let address = fs::read_to_string("/inputs/server").unwrap();
    let mut stream = TcpStream::connect(address.trim()).unwrap();
    stream.write_all(b"order\n").unwrap();
    let mut bytes = [0; 32];
    stream.read_exact(&mut bytes).unwrap();
    let mut store = Inventory::default();
    fs::write("/accepted", "").unwrap();
    for command in fs::read_to_string("/inputs/commands").unwrap().lines() {
        let reply = if command == "open" {
            store = Inventory::default();
            for id in fs::read_to_string("/accepted").unwrap().lines() {
                assert!(store.order(order_id(id)) == Status::Accepted);
            }
            "ready"
        } else {
            match store.order(order_id(command)) {
                Status::Accepted => {
                    let mut log = OpenOptions::new().append(true).open("/accepted").unwrap();
                    writeln!(log, "{command}").unwrap();
                    "accepted"
                }
                Status::Replayed => "replayed",
                Status::SoldOut => "soldOut",
            }
        };
        let observation = format!("{} {reply}", store.remaining());
        writeln!(stream, "{observation}").unwrap();
        println!("order {observation}");
    }
    drop(stream);
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/vda")
        .unwrap();
    file.write_all(&bytes).unwrap();
    file.sync_all().unwrap();
    file.rewind().unwrap();
    let mut persisted = [0; 32];
    file.read_exact(&mut persisted).unwrap();
    assert_eq!(bytes, persisted);
    fs::write("/order", persisted).unwrap();
    let child = Command::new("/bin/busybox")
        .args(["sha256sum", "/order"])
        .output()
        .unwrap();
    assert!(child.status.success());
    println!(
        "observed {:?} {}",
        SystemTime::now(),
        String::from_utf8(child.stdout).unwrap()
    );
}
