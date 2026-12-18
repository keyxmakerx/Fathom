//! Reading the fixed fields of a request the page sent. One place, so every op that takes a frame
//! of its own (the vault's key derivation, the barcode reader) bounds-checks it the same way.

/// The little-endian `u32` at `at`, or `None` when the request is too short to hold one there.
pub(crate) fn u32_at(req: &[u8], at: usize) -> Option<u32> {
    req.get(at..at.checked_add(4)?)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_u32_is_read_only_where_four_bytes_are() {
        assert_eq!(u32_at(&[1, 0, 0, 0, 9], 0), Some(1));
        assert_eq!(u32_at(&[9, 2, 1, 0, 0], 1), Some(258));
        assert_eq!(u32_at(&[1, 0, 0], 0), None);
        assert_eq!(u32_at(&[1, 0, 0, 0], 1), None);
        assert_eq!(u32_at(&[1, 0, 0, 0], usize::MAX), None);
    }
}
