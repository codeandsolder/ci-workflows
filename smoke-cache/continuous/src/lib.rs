//! Small independent workspace exercising continuous coverage and shard reporting.

/// Returns the length of the inclusive range, or zero for reversed bounds.
pub fn range_len(start: u32, end: u32) -> u64 {
    if start <= end {
        u64::from(end - start) + 1
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inclusive_range_handles_full_width() {
        assert_eq!(range_len(0, u32::MAX), 1_u64 << 32);
        assert_eq!(range_len(7, 7), 1);
    }

    #[test]
    fn reversed_range_is_empty() {
        assert_eq!(range_len(7, 6), 0);
    }
}
