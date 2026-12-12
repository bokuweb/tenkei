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

fn main() {
    let address = fs::read_to_string("/server").unwrap();
    let mut stream = TcpStream::connect(address.trim()).unwrap();
    stream.write_all(b"order\n").unwrap();
    let mut bytes = [0; 32];
    stream.read_exact(&mut bytes).unwrap();
    let mut store = Inventory::default();
    for id in [OrderId::A, OrderId::B, OrderId::A, OrderId::C] {
        let reply = match store.order(id) {
            Status::Accepted => "accepted",
            Status::Replayed => "replayed",
            Status::SoldOut => "soldOut",
        };
        writeln!(stream, "{} {reply}", store.remaining()).unwrap();
    }
    drop(stream);
    let mut file = OpenOptions::new().read(true).write(true).open("/dev/vda").unwrap();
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
    println!("observed {:?} {}", SystemTime::now(), String::from_utf8(child.stdout).unwrap());
}
