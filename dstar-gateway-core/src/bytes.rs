//! Fields of fixed length, put together from their parts.

/// The `parts` one after the other; the rest of the field is zero.
///
/// # Panics
///
/// When the parts are longer than the field.
pub(crate) const fn joined<const N: usize>(mut parts: &[&[u8]]) -> [u8; N] {
    let mut field = [0; N];
    let mut free = field.as_mut_slice();
    while let Some((part, later)) = parts.split_first() {
        let (place, rest) = free.split_at_mut(part.len());
        place.copy_from_slice(part);
        free = rest;
        parts = later;
    }
    field
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_follow_each_other_and_zeros_follow_them() {
        assert_eq!(joined(&[b"AB", &[], &[1]]), *b"AB\x01", "a full field");
        assert_eq!(joined(&[b"AB"]), *b"AB\0\0", "two bytes are left");
        assert_eq!(joined(&[]), [0; 3], "no parts");
    }
}
