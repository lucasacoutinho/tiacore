use std::cmp::Ordering;

pub fn cmp_utf16(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

pub fn sort_utf16<S: AsRef<str>>(values: &mut [S]) {
    values.sort_by(|a, b| cmp_utf16(a.as_ref(), b.as_ref()));
}

/// Removes adjacent duplicate strings from a UTF-16-sorted vector.
pub fn dedup_sorted_utf16<S: AsRef<str>>(values: &mut Vec<S>) {
    values.dedup_by(|a, b| a.as_ref() == b.as_ref());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supplementary_plane_precedes_later_bmp_code_units() {
        let mut strings = vec!["\u{e000}", "😀", "a", "😀"];
        sort_utf16(&mut strings);
        dedup_sorted_utf16(&mut strings);
        assert_eq!(strings, ["a", "😀", "\u{e000}"]);
    }
}
