//! Manual ordering within a list uses sparse integers, so moving a task
//! usually rewrites only that task.

/// The gap left between consecutive order values.
pub const STEP: i64 = 1000;

/// Picks an order value strictly between two neighbors. None means there is
/// no integer left between them and the list needs renumbering.
pub fn between(prev: Option<i64>, next: Option<i64>) -> Option<i64> {
    match (prev, next) {
        (None, None) => Some(STEP),
        (None, Some(next)) => next.checked_sub(STEP),
        (Some(prev), None) => prev.checked_add(STEP),
        (Some(prev), Some(next)) => {
            let gap = next.checked_sub(prev)?;
            (gap >= 2).then(|| prev + gap / 2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn between_cases() {
        assert_eq!(between(None, None), Some(STEP));
        assert_eq!(between(None, Some(3000)), Some(2000));
        assert_eq!(between(Some(3000), None), Some(4000));
        assert_eq!(between(Some(1000), Some(2000)), Some(1500));
        assert_eq!(between(Some(1000), Some(1002)), Some(1001));
        assert_eq!(between(Some(1000), Some(1001)), None);
        assert_eq!(between(Some(1000), Some(1000)), None);
        assert_eq!(between(Some(i64::MAX), None), None);
    }
}
