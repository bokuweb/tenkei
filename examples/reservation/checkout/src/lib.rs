pub fn accept(in_stock: bool, duplicate: bool) -> bool {
    generated::orders::can_reserve(in_stock, duplicate)
}

pub fn reserve_online(total: u32, reserved: u32, duplicate: bool) -> bool {
    generated::reserve_online(total, reserved, duplicate)
}

#[inline(never)]
fn deny(_: bool) -> bool {
    false
}

#[inline(never)]
fn check_stock(in_stock: bool) -> bool {
    in_stock
}

pub fn dispatch(in_stock: bool, duplicate: bool) -> bool {
    let rule: fn(bool) -> bool = if duplicate { deny } else { check_stock };
    rule(in_stock)
}

trait Policy {
    fn accept(&self, in_stock: bool) -> bool;
}

struct Reject;
struct Available;

impl Policy for Reject {
    fn accept(&self, _: bool) -> bool {
        false
    }
}

impl Policy for Available {
    fn accept(&self, in_stock: bool) -> bool {
        in_stock
    }
}

pub fn policy(in_stock: bool, duplicate: bool) -> bool {
    let rule: &dyn Policy = if duplicate { &Reject } else { &Available };
    rule.accept(in_stock)
}

struct Order {
    duplicate: bool,
    in_stock: bool,
}

trait Decision {
    fn allowed(&self) -> bool;
}

impl Decision for Order {
    fn allowed(&self) -> bool {
        self.in_stock && !self.duplicate
    }
}

pub fn order(in_stock: bool, duplicate: bool) -> bool {
    let pending = Order {
        in_stock,
        duplicate,
    };
    let decision: &dyn Decision = &pending;
    decision.allowed()
}

struct Inventory {
    reserved: u32,
    total: u32,
}

impl Policy for Inventory {
    fn accept(&self, duplicate: bool) -> bool {
        self.total > self.reserved && !duplicate
    }
}

pub fn inventory(total: u32, reserved: u32, duplicate: bool) -> bool {
    let snapshot = Inventory { total, reserved };
    let policy: &dyn Policy = &snapshot;
    policy.accept(duplicate)
}

struct Gate {
    open: bool,
}

impl Policy for Gate {
    fn accept(&self, duplicate: bool) -> bool {
        self.open && !duplicate
    }
}

pub fn gate(in_stock: bool, duplicate: bool) -> bool {
    let current = Gate { open: in_stock };
    let policy: &dyn Policy = if duplicate {
        &Gate { open: false }
    } else {
        &current
    };
    policy.accept(duplicate)
}

#[inline(never)]
fn passes(stage: u8, in_stock: bool, duplicate: bool) -> bool {
    if stage == 0 {
        in_stock
    } else {
        !duplicate
    }
}

pub fn all_rules(in_stock: bool, duplicate: bool) -> bool {
    let mut stage = 0_u8;
    while stage < 2 {
        if !passes(stage, in_stock, duplicate) {
            return false;
        }
        stage += 1;
    }
    true
}

#[inline(never)]
fn visit(remaining: u8, in_stock: bool, duplicate: bool) -> bool {
    if remaining == 0 {
        return true;
    }
    let stage = remaining - 1;
    passes(stage, in_stock, duplicate) && visit(stage, in_stock, duplicate)
}

pub fn recursive(in_stock: bool, duplicate: bool) -> bool {
    visit(2, in_stock, duplicate)
}

pub struct Stock {
    pub ready: bool,
}

pub struct Cart {
    pub stock: Stock,
    pub duplicate: bool,
}

trait Book {
    fn take(&mut self) -> bool;
    fn pending(&self) -> bool;
}

impl Book for Cart {
    #[inline(never)]
    fn take(&mut self) -> bool {
        if self.duplicate || !self.stock.ready {
            return false;
        }
        self.duplicate = true;
        self.stock.ready = false;
        true
    }

    #[inline(never)]
    fn pending(&self) -> bool {
        self.stock.ready && !self.duplicate
    }
}

pub fn twice(ready: bool, duplicate: bool) -> bool {
    let mut cart = Cart {
        stock: Stock { ready },
        duplicate,
    };
    let gate: &mut dyn Book = &mut cart;
    gate.take() && !gate.take()
}

pub fn after(ready: bool, duplicate: bool) -> bool {
    let mut cart = Cart {
        stock: Stock { ready },
        duplicate,
    };
    let gate: &mut dyn Book = &mut cart;
    gate.take() && !gate.pending()
}

pub fn observe(ready: bool, duplicate: bool) -> bool {
    let mut cart = Cart {
        stock: Stock { ready },
        duplicate,
    };
    let gate: &mut dyn Book = &mut cart;
    let ok = gate.take();
    ok && cart.duplicate && !cart.stock.ready
}

trait StockCheck {
    fn permit(&self, stock: Option<bool>) -> bool;
    fn check(&self, stock: Result<bool, u8>) -> bool;
}

struct Warehouse;

impl StockCheck for Warehouse {
    fn permit(&self, stock: Option<bool>) -> bool {
        match stock {
            Some(ready) => ready,
            None => false,
        }
    }

    fn check(&self, stock: Result<bool, u8>) -> bool {
        match stock {
            Ok(ready) => ready,
            Err(previous_reservations) => previous_reservations == 0,
        }
    }
}

pub fn optional(ready: bool, duplicate: bool) -> bool {
    let rule: &dyn StockCheck = &Warehouse;
    let stock = if duplicate { None } else { Some(ready) };
    rule.permit(stock)
}

pub fn checked(ready: bool, duplicate: bool) -> bool {
    let rule: &dyn StockCheck = &Warehouse;
    let stock = if duplicate { Err(1) } else { Ok(ready) };
    rule.check(stock)
}

#[inline(never)]
fn lookup(ready: bool, duplicate: bool) -> Option<bool> {
    if ready {
        Some(duplicate)
    } else {
        None
    }
}

#[inline(never)]
fn available(ready: bool, duplicate: bool) -> Option<bool> {
    let previous = lookup(ready, duplicate)?;
    Some(!previous)
}

#[inline(never)]
fn approve(ready: bool, duplicate: bool) -> Result<bool, u8> {
    let previous = lookup(ready, duplicate).ok_or(1_u8)?;
    Ok(!previous)
}

pub fn via_option(ready: bool, duplicate: bool) -> bool {
    available(ready, duplicate).unwrap_or(false)
}

pub fn via_result(ready: bool, duplicate: bool) -> bool {
    approve(ready, duplicate).unwrap_or(false)
}

#[inline(never)]
fn load_stock(ready: bool) -> Stock {
    Stock { ready }
}

#[inline(never)]
fn accept_stock(stock: Stock, duplicate: bool) -> bool {
    stock.ready && !duplicate
}

pub fn via_record(ready: bool, duplicate: bool) -> bool {
    accept_stock(load_stock(ready), duplicate)
}

#[inline(never)]
fn reservation_count(duplicate: bool) -> u8 {
    if duplicate {
        1
    } else {
        0
    }
}

pub fn via_count(ready: bool, duplicate: bool) -> bool {
    ready && reservation_count(duplicate) == 0
}

impl Cart {
    #[inline(never)]
    fn reject(&self) -> bool {
        false
    }

    #[inline(never)]
    fn decide(self) -> bool {
        let rule: fn(&Cart) -> bool = if self.duplicate {
            Cart::reject
        } else {
            Cart::pending
        };
        rule(&self)
    }
}

pub fn cart_route(cart: Cart) -> bool {
    cart.decide()
}

pub fn cart_owned(cart: Cart) -> bool {
    cart.stock.ready && !cart.duplicate
}

pub fn cart_shared(cart: &Cart) -> bool {
    cart.pending()
}

pub fn cart_update(cart: &mut Cart) -> bool {
    cart.take()
}

pub fn stock_option(stock: Option<bool>) -> bool {
    stock.unwrap_or(false)
}

pub fn stock_result(stock: Result<bool, bool>) -> bool {
    stock.unwrap_or(false)
}

pub fn stock_code(stock: Result<bool, u8>) -> bool {
    match stock {
        Ok(ready) => ready,
        Err(code) => code == 0,
    }
}

pub struct Batch {
    pub units: u8,
    pub duplicate: bool,
}

pub fn ship(batch: &mut Batch) -> bool {
    if batch.duplicate || batch.units == 0 {
        return false;
    }
    batch.units -= 1;
    true
}

#[inline(never)]
fn can_transfer(source: &Stock, destination: &Stock) -> bool {
    source.ready && !destination.ready
}

#[inline(never)]
fn move_stock(destination: &mut Stock, source: &mut Stock) -> bool {
    if !can_transfer(source, destination) {
        return false;
    }
    source.ready = false;
    destination.ready = true;
    true
}

trait Relocate {
    fn relocate(&mut self, destination: &mut Stock) -> bool;
}

impl Relocate for Stock {
    fn relocate(&mut self, destination: &mut Stock) -> bool {
        move_stock(destination, self)
    }
}

pub fn transfer(source: &mut Stock, destination: &mut Stock) -> bool {
    let rule: &mut dyn Relocate = source;
    rule.relocate(destination)
}

pub mod warehouse;

pub fn finalize(stock: &mut Stock, duplicate: bool) -> bool {
    let policy: &mut dyn generated::Reserve = &mut stock.ready;
    policy.reserve(duplicate)
}
