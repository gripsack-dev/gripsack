//! Spec: docs/spec/env.md
//!
//! The names of a descriptor table. Pure (component `host_pure`, D-0122), and
//! without an allocation: it runs between `fork` and `exec`.

/// The number a name of the table spells.
pub(super) fn descriptor_number(name: &[u8]) -> Option<i32> {
    if name.is_empty() {
        return None;
    }
    let mut descriptor = 0_i32;
    for &byte in name {
        if !byte.is_ascii_digit() {
            return None;
        }
        descriptor = descriptor
            .checked_mul(10)
            .and_then(|value| value.checked_add(i32::from(byte - b'0')))?;
    }
    Some(descriptor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_a_whole_decimal_number_that_fits_or_nothing() {
        assert_eq!(descriptor_number(b"0"), Some(0));
        assert_eq!(descriptor_number(b"2147483647"), Some(i32::MAX));
        for name in [b"".as_slice(), b"-1", b"3a", b" 3", b"2147483648"] {
            assert_eq!(descriptor_number(name), None);
        }
    }
}
