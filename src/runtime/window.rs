use std::num::NonZeroU64;

/// Append one arrival near the end of the window anchored by the first
/// arrival. Negative offsets probe just before the reset. The prefix must
/// already be in chronological order and fit in that first window.
pub fn window_boundary_schedule(
    interval: NonZeroU64,
    arrivals: &[u64],
    offset: i64,
) -> Result<Vec<u64>, &'static str> {
    let first = arrivals.first().ok_or("A window requires an arrival")?;
    let reset = first
        .checked_add(interval.get())
        .ok_or("Window reset overflow")?;
    if !arrivals.is_sorted() || arrivals.last().is_some_and(|&at| at >= reset) {
        return Err("Expected ordered arrivals in the first window");
    }
    let probe = reset
        .checked_add_signed(offset)
        .ok_or("Window probe overflow")?;
    if arrivals.last().is_some_and(|&at| at > probe) {
        return Err("Window probe precedes the last arrival");
    }
    let mut history = arrivals.to_vec();
    history.push(probe);
    Ok(history)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probes_straddle_the_reset_without_reordering_equal_arrivals() {
        for width in 1..=16 {
            for last in 0..width {
                let prefix = [100, 100, 100 + last];
                for delta in [-1, 0, 1] {
                    let history =
                        window_boundary_schedule(NonZeroU64::new(width).unwrap(), &prefix, delta)
                            .unwrap();
                    assert_eq!(&history[..3], &prefix);
                    assert_eq!(history[3] as i64, 100 + width as i64 + delta);
                }
            }
        }
    }

    #[test]
    fn invalid_probes_do_not_wrap_or_sort_the_history() {
        let schedule =
            |xs: &[u64], offset| window_boundary_schedule(NonZeroU64::new(10).unwrap(), xs, offset);
        for xs in [&[][..], &[1, 11], &[1, 5, 4], &[u64::MAX]] {
            assert!(schedule(xs, 0).is_err());
        }
        assert!(schedule(&[0, 9], -2).is_err());
        assert!(schedule(&[0], -11).is_err());
        assert!(schedule(&[u64::MAX - 10], 1).is_err());
    }
}
