#[derive(Clone, Copy, Debug, PartialEq, Eq, kani::Arbitrary)]
struct Quota {
    used: i32,
    capacity: i32,
    generation: i64,
    version: i64,
}

#[derive(Clone, Copy, kani::Arbitrary)]
enum Patch {
    SetUsed(i32),
    SetCapacity(i32),
}

#[derive(Debug, PartialEq, Eq)]
enum Error {
    Conflict,
    Invalid,
    Overflow,
}

fn valid(row: Quota) -> bool {
    0 <= row.used && row.used <= row.capacity
}

fn update(row: &mut Quota, snapshot: Quota, patch: Patch) -> Result<(), Error> {
    if row.generation != snapshot.generation || row.version != snapshot.version {
        return Err(Error::Conflict);
    }
    let mut next = *row;
    match patch {
        Patch::SetUsed(value) => next.used = value,
        Patch::SetCapacity(value) => next.capacity = value,
    }
    if !valid(next) {
        return Err(Error::Invalid);
    }
    next.version = row.version.checked_add(1).ok_or(Error::Overflow)?;
    *row = next;
    Ok(())
}

#[kani::proof]
fn partial_update() {
    let before: Quota = kani::any();
    kani::assume(valid(before));
    let mut row = before;
    let patch = kani::any();
    let result = update(&mut row, before, patch);
    let (used, capacity) = match patch {
        Patch::SetUsed(value) => (value, before.capacity),
        Patch::SetCapacity(value) => (before.used, value),
    };
    if used < 0 || used > capacity {
        assert_eq!(result, Err(Error::Invalid));
    } else if before.version == i64::MAX {
        assert_eq!(result, Err(Error::Overflow));
    } else {
        assert_eq!(result, Ok(()));
        assert_eq!((row.used, row.capacity), (used, capacity));
        assert_eq!(row.version, before.version + 1);
        assert_eq!(row.generation, before.generation);
    }
    if result.is_err() {
        assert_eq!(row, before);
    }
    assert!(valid(row));
    kani::cover!(result.is_ok() && row.used == row.capacity, "exact limit");
    kani::cover!(result == Err(Error::Invalid), "invalid patch");
    kani::cover!(result == Err(Error::Overflow), "exhausted version");
}

#[kani::proof]
fn stale_write_and_retry() {
    let snapshot: Quota = kani::any();
    kani::assume(valid(snapshot));
    let mut row = snapshot;
    let first = kani::any();
    let second = kani::any();
    let mut candidate = snapshot;
    kani::assume(update(&mut candidate, snapshot, second).is_ok());
    kani::assume(update(&mut row, snapshot, first).is_ok());
    let committed = row;
    assert_eq!(update(&mut row, snapshot, second), Err(Error::Conflict));
    assert_eq!(row, committed);
    let retry = update(&mut row, committed, second);
    assert!(valid(row));
    if retry.is_err() {
        assert_eq!(row, committed);
    }
    kani::cover!(
        retry == Err(Error::Invalid),
        "formerly valid request rejected"
    );
    kani::cover!(retry.is_ok(), "compatible retry succeeds");
}

#[kani::proof]
fn recreated_row() {
    let mut row: Quota = kani::any();
    let mut old = row;
    old.generation = kani::any();
    kani::assume(valid(row) && old.generation != row.generation);
    let before = row;
    assert_eq!(update(&mut row, old, kani::any()), Err(Error::Conflict));
    assert_eq!(row, before);
    kani::cover!(true, "different generation with identical version");
}
